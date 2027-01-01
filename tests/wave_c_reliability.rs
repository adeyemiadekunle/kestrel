use kestrel::agent::{AgentConfig, AgentHarness};
use kestrel::config::HarnessConfig;
use kestrel::hooks::{HookConfig, HookEvent};
use kestrel::llm::{ClientOptions, LlmClient};
use kestrel::paths::PathExt;
use kestrel::policy::{ApprovalDecision, ApprovalHandler, PermissionMode, WorkspacePolicy};
use kestrel::tools::{ToolContext, ToolRegistry};
use kestrel_core::types::{CompletionRequest, ContentPart, Message, Role};
use serde_json::json;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[test]
fn apply_settings_clears_hooks_restores_skills_and_prunes_removed_config_folders() {
    let dir = tempfile::tempdir().unwrap();
    let cfg_folder = tempfile::tempdir().unwrap();
    let manual_folder = tempfile::tempdir().unwrap();

    // Put a workspace skill so we can disable and then re-enable it via apply_settings.
    let skill_dir = dir
        .path()
        .join(".kestrel")
        .join("skills")
        .join("demo-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: demo-skill\ndescription: Demo skill for reload test\n---\nBody.\n",
    )
    .unwrap();

    let mut policy =
        WorkspacePolicy::new(dir.path().to_path_buf(), PermissionMode::WorkspaceWrite).unwrap();
    let manual_canon = policy.add_folder(manual_folder.path()).unwrap();
    let client = Arc::new(LlmClient::from_spec(
        "mock://settings-test",
        ClientOptions::default(),
    ));
    let mut harness = AgentHarness::new(client, policy, AgentConfig::default());

    // First settings load: enables a hook, disables `demo-skill`, adds `cfg_folder`.
    let cfg1 = HarnessConfig {
        hooks: vec![HookConfig {
            event: HookEvent::PreToolUse,
            matcher: Some("bash".into()),
            command: "true".into(),
            timeout_secs: Some(5),
            required: false,
        }],
        disabled_skills: vec!["demo-skill".into()],
        folders: vec![cfg_folder.path().display().to_string()],
        ..Default::default()
    };
    harness.apply_settings(&cfg1);

    assert!(
        !harness.hooks.is_empty(),
        "expected hook to be active after cfg1"
    );
    assert!(
        harness.skills.get("demo-skill").is_none(),
        "demo-skill should be filtered out when disabled"
    );
    assert!(
        harness
            .policy
            .folders
            .contains(&cfg_folder.path().canonical().unwrap()),
        "cfg_folder should be added"
    );
    assert!(
        harness.policy.folders.contains(&manual_canon),
        "manual folder should remain present"
    );

    // Second settings load: clears hooks, clears disabled_skills, removes cfg_folder.
    let cfg2 = HarnessConfig::default();
    harness.apply_settings(&cfg2);

    assert!(
        harness.hooks.is_empty(),
        "hooks should be cleared when removed from settings"
    );
    assert!(
        harness.skills.get("demo-skill").is_some(),
        "previously disabled skill should be restored when re-enabled in settings"
    );
    assert!(
        !harness
            .policy
            .folders
            .contains(&cfg_folder.path().canonical().unwrap()),
        "removed config folder should be pruned on reload"
    );
    assert!(
        harness.policy.folders.contains(&manual_canon),
        "runtime manual folder must not be pruned by config reload"
    );
}

#[test]
fn apply_patch_rejects_file_modified_during_interactive_approval() {
    struct MutatingApprover {
        target: PathBuf,
        mutated: Mutex<bool>,
    }
    impl ApprovalHandler for MutatingApprover {
        fn can_ask(&self) -> bool {
            true
        }
        fn confirm(&self, _: &str) -> bool {
            true
        }
        fn decide(&self, _: &str) -> ApprovalDecision {
            let mut done = self.mutated.lock().unwrap();
            if !*done {
                std::fs::write(&self.target, "concurrent external edit\n").unwrap();
                *done = true;
            }
            ApprovalDecision::AllowOnce
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("note.txt");
    std::fs::write(&target, "line 1\nline 2\n").unwrap();

    let mut policy =
        WorkspacePolicy::new(dir.path().to_path_buf(), PermissionMode::Interactive).unwrap();
    policy.approval = Arc::new(MutatingApprover {
        target: target.clone(),
        mutated: Mutex::new(false),
    });

    let ctx = ToolContext::new(policy);
    let registry = ToolRegistry::default_coding_tools(false);
    let apply_patch = registry.get("apply_patch").expect("apply_patch builtin");
    let patch = "*** Begin Patch\n*** Update File: note.txt\n@@\n-line 1\n+line one\n line 2\n*** End Patch\n";
    let out = apply_patch.execute(json!({ "patch": patch }), &ctx);
    assert!(
        out.is_error,
        "patch should fail when target changed during approval: {}",
        out.content
    );
    assert!(
        out.content
            .contains("changed on disk while waiting for approval"),
        "unexpected error: {}",
        out.content
    );
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        "concurrent external edit\n",
        "external edit must not be clobbered"
    );
}

#[test]
fn deepseek_only_sends_reasoning_content_for_current_turn_assistant_messages() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(String::new()));
    let captured_srv = captured.clone();

    let srv = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut req_bytes = Vec::new();
        let mut buf = [0u8; 4096];
        let mut expected_total: Option<usize> = None;
        while let Ok(n) = stream.read(&mut buf) {
            if n == 0 {
                break;
            }
            req_bytes.extend_from_slice(&buf[..n]);
            if expected_total.is_none() {
                if let Some(pos) = req_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&req_bytes[..pos]);
                    let cl = headers
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    expected_total = Some(pos + 4 + cl);
                }
            }
            if let Some(total) = expected_total {
                if req_bytes.len() >= total {
                    break;
                }
            }
        }
        let body_start = req_bytes
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|p| p + 4)
            .unwrap_or(0);
        *captured_srv.lock().unwrap() =
            String::from_utf8_lossy(&req_bytes[body_start..]).to_string();

        let resp_body = r#"{"choices":[{"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":2}}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            resp_body.len(),
            resp_body
        );
        let _ = stream.write_all(resp.as_bytes());
    });

    let opts = ClientOptions {
        base_url: Some(format!("http://{addr}/v1")),
        api_key: Some("test-key".into()),
        ..Default::default()
    };
    let client = LlmClient::from_spec("deepseek/deepseek-reasoner", opts);

    let old_assistant = Message {
        role: Role::Assistant,
        parts: vec![
            ContentPart::Thinking {
                text: "old turn secret reasoning".into(),
                signature: None,
            },
            ContentPart::text("old answer"),
        ],
    };

    let current_assistant = Message {
        role: Role::Assistant,
        parts: vec![
            ContentPart::Thinking {
                text: "current turn reasoning".into(),
                signature: None,
            },
            ContentPart::text("working..."),
        ],
    };

    let mut req = CompletionRequest::new(
        "deepseek-reasoner",
        vec![
            Message::user("first question"),
            old_assistant,
            Message::user("second question"),
            current_assistant,
        ],
    );
    req.stream = false;
    req.max_tokens = Some(64);

    client.complete(&req, None).unwrap();
    srv.join().unwrap();

    let payload: serde_json::Value = serde_json::from_str(&captured.lock().unwrap()).unwrap();
    let msgs = payload["messages"].as_array().unwrap();
    assert!(
        msgs[1].get("reasoning_content").is_none(),
        "historical assistant message before latest user turn must NOT include reasoning_content: {msgs:?}"
    );
    assert_eq!(
        msgs[3].get("reasoning_content").and_then(|v| v.as_str()),
        Some("current turn reasoning"),
        "current-turn assistant message after latest user turn MUST preserve reasoning_content"
    );
}
