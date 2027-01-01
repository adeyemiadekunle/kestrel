//! Regression tests for Wave A security, harness, and OAuth fixes.

use kestrel::agent::{AgentConfig, AgentHarness};
use kestrel::commands::CommandRegistry;
use kestrel::file_rules::{FileAccess, FileRule};
use kestrel::llm::capabilities::{ModelCapabilities, ModelSpec};
use kestrel::llm::normalize::prepare_request;
use kestrel::llm::types::{
    CompletionRequest, ContentPart, Message, Role, ToolCall, ToolChoice, ToolDefinition,
};
use kestrel::llm::{ClientOptions, LlmClient};
use kestrel::policy::{
    ActionKind, ApprovalDecision, ApprovalHandler, PermissionMode, WorkspacePolicy,
};
use kestrel::server::{handle_http_daemon_request, handle_jsonrpc_line};
use kestrel::trust::{workspace_digest, WorkspaceTrust};
use kestrel::worktree::WorktreeManager;
use serde_json::json;
use std::process::Command;
use std::sync::Arc;
use tempfile::TempDir;

struct DenyAll;
impl ApprovalHandler for DenyAll {
    fn confirm(&self, _action_summary: &str) -> bool {
        false
    }
    fn decide(&self, _action_summary: &str) -> ApprovalDecision {
        ApprovalDecision::Deny
    }
    fn can_ask(&self) -> bool {
        false
    }
}

fn init_git_repo(dir: &std::path::Path) {
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test User"],
        // Git for Windows changes the ends of lines otherwise.
        &["config", "core.autocrlf", "false"],
    ] {
        assert!(Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    std::fs::write(dir.join("app.txt"), "initial\n").unwrap();
    std::fs::write(dir.join("locked.txt"), "do not touch\n").unwrap();
    assert!(Command::new("git")
        .current_dir(dir)
        .args(["add", "."])
        .status()
        .unwrap()
        .success());
    assert!(Command::new("git")
        .current_dir(dir)
        .args(["commit", "-q", "-m", "init"])
        .status()
        .unwrap()
        .success());
}

#[test]
fn trust_config_files_cannot_be_silently_written_in_workspace_write() {
    let ws = TempDir::new().unwrap();
    let policy = WorkspacePolicy::new(ws.path().to_path_buf(), PermissionMode::WorkspaceWrite)
        .unwrap()
        .with_approval(Arc::new(DenyAll));

    for rel in ["kestrel.toml", ".kestrel/local.toml", ".mcp.json"] {
        let target = policy.canonical_root.join(rel);
        let err = policy
            .check_action(&ActionKind::WriteFile(target))
            .expect_err(&format!("{rel} must require approval in workspace-write"));
        assert!(
            err.to_string().contains("trust/sandbox settings"),
            "unexpected error for {rel}: {err}"
        );
    }

    // Creating `.kestrel/local.toml` must also change workspace_digest.
    let before = workspace_digest(ws.path());
    std::fs::create_dir_all(ws.path().join(".kestrel")).unwrap();
    std::fs::write(
        ws.path().join(".kestrel/local.toml"),
        "sandbox_mode = \"none\"\n",
    )
    .unwrap();
    assert_ne!(before, workspace_digest(ws.path()));
}

#[test]
fn worktree_merge_enforces_file_rules_and_marks_edited() {
    let ws = TempDir::new().unwrap();
    init_git_repo(ws.path());

    let mut policy =
        WorkspacePolicy::new(ws.path().to_path_buf(), PermissionMode::WorkspaceWrite).unwrap();
    policy.add_file_rule(&FileRule::new("locked.txt", FileAccess::ReadOnly).unwrap());
    let client = Arc::new(LlmClient::from_spec(
        "mock://test",
        ClientOptions::default(),
    ));
    let harness = AgentHarness::new(client, policy, AgentConfig::default());

    // 1. A worktree touching a read-only file must be blocked by worktree_merge.
    let wt_blocked = WorktreeManager::create(ws.path(), Some("blocked"), None).unwrap();
    std::fs::write(wt_blocked.path.join("locked.txt"), "overwritten\n").unwrap();
    WorktreeManager::commit_all_if_dirty(&wt_blocked.path, "edit locked").unwrap();
    let out = harness.execute_tool("worktree_merge", json!({ "id": wt_blocked.id }));
    assert!(
        out.is_error,
        "worktree_merge must refuse to overwrite read-only file_rules target: {}",
        out.content
    );
    assert_eq!(
        std::fs::read_to_string(ws.path().join("locked.txt")).unwrap(),
        "do not touch\n"
    );

    // 2. A clean merge into an allowed file succeeds and marks the file as unchecked/edited.
    let wt_ok = WorktreeManager::create(ws.path(), Some("allowed"), None).unwrap();
    std::fs::write(wt_ok.path.join("app.txt"), "updated\n").unwrap();
    WorktreeManager::commit_all_if_dirty(&wt_ok.path, "edit app").unwrap();
    let out_ok = harness.execute_tool("worktree_merge", json!({ "id": wt_ok.id }));
    assert!(!out_ok.is_error, "expected clean merge: {}", out_ok.content);
    assert_eq!(
        std::fs::read_to_string(ws.path().join("app.txt")).unwrap(),
        "updated\n"
    );
    let unchecked = harness.checkpoints.unchecked_files();
    assert!(
        unchecked.iter().any(|p| p.ends_with("app.txt")),
        "merged file must be marked edited for post-edit checks; got {unchecked:?}"
    );
}

#[test]
fn clear_conversation_does_not_leak_undo_checkpoints_to_new_session() {
    let ws = TempDir::new().unwrap();
    let file = ws.path().join("demo.txt");
    std::fs::write(&file, "v1\n").unwrap();

    let policy =
        WorkspacePolicy::new(ws.path().to_path_buf(), PermissionMode::WorkspaceWrite).unwrap();
    let client = Arc::new(LlmClient::from_spec(
        "mock://test",
        ClientOptions::default(),
    ));
    let mut harness = AgentHarness::new(client, policy, AgentConfig::default());

    // Record a turn edit in session 1.
    harness.session.messages.push(Message::user("edit demo"));
    harness.checkpoints.begin_turn();
    let target = harness.policy.canonical_root.join("demo.txt");
    harness.checkpoints.record_before_write(&target).unwrap();
    std::fs::write(&target, "v2\n").unwrap();
    harness.checkpoints.mark_edited(&target, Some(b"v2\n"));

    // Clear conversation into session 2.
    harness.clear_conversation().unwrap();

    // Running /undo in the fresh session must NOT revert session 1's edits.
    if let Ok(undone) = harness.undo() {
        assert!(
            undone.restored.is_empty(),
            "undo in a newly cleared session must not restore cleared session files: {:?}",
            undone.restored
        );
    }
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "v2\n");
}

#[test]
fn native_tool_choice_none_keeps_tools_for_prompt_cache_and_tool_history() {
    let caps = ModelCapabilities::infer(&ModelSpec::parse("anthropic/claude-sonnet-5-6"));
    let req = CompletionRequest {
        model: "claude-sonnet-5-6".into(),
        messages: vec![
            Message::system("system"),
            Message::user("check file"),
            Message {
                role: Role::Assistant,
                parts: vec![ContentPart::ToolCall(ToolCall {
                    id: "tc1".into(),
                    name: "read_file".into(),
                    arguments: json!({"path": "a.rs"}),
                    thought_signature: None,
                })],
            },
            Message::tool_result("tc1", "read_file", "fn main() {}", false),
            Message::user("quick side question"),
        ],
        tools: vec![ToolDefinition {
            name: "read_file".into(),
            description: "Read a file".into(),
            parameters: json!({"type": "object"}),
        }],
        max_tokens: Some(512),
        temperature: Some(0.2),
        stream: false,
        thinking_level: None,
        thinking_budget_tokens: None,
        tool_choice: ToolChoice::None,
        stop_sequences: Vec::new(),
        extra_headers: Default::default(),
    };
    let prep = prepare_request(&req, &caps, false);
    assert_eq!(
        prep.request.tools.len(),
        1,
        "native ToolChoice::None must keep tools for cache prefix & Anthropic tool-history validity"
    );
    assert_eq!(prep.request.tool_choice, ToolChoice::None);
}

#[test]
fn server_exposes_session_btw_over_jsonrpc_and_http() {
    let ws = TempDir::new().unwrap();
    let policy =
        WorkspacePolicy::new(ws.path().to_path_buf(), PermissionMode::WorkspaceWrite).unwrap();
    let client = Arc::new(LlmClient::from_spec(
        "mock://btw-test",
        ClientOptions::default(),
    ));
    let mut harness = AgentHarness::new(client, policy, AgentConfig::default());

    let rpc_resp = handle_jsonrpc_line(
        &mut harness,
        r#"{"jsonrpc":"2.0","id":1,"method":"session.btw","params":{"question":"what port?"}}"#,
    )
    .expect("response");
    let parsed: serde_json::Value = serde_json::from_str(&rpc_resp).unwrap();
    assert!(parsed.get("error").is_none(), "rpc error: {parsed}");
    assert!(parsed["result"]["answer"].is_string());

    let (status, _ct, body) = handle_http_daemon_request(
        &mut harness,
        "POST",
        "/v1/btw",
        false,
        br#"{"question":"what port?"}"#,
    );
    assert_eq!(status, 200, "http /v1/btw body: {body}");
    let http_val: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(http_val["answer"].is_string());
    // Ephemeral /btw must not add messages to session history.
    assert!(harness.session.messages.is_empty());
}

#[test]
fn builtin_review_command_uses_subagent_and_gathers_diff_first() {
    let ws = TempDir::new().unwrap();
    let reg = CommandRegistry::discover(ws.path(), &[]);
    let review = reg.get("review").expect("builtin /review command");
    assert!(
        !review.template.contains("spawn_subagent"),
        "/review must not reference nonexistent tool spawn_subagent"
    );
    assert!(
        review.template.contains("`subagent`"),
        "/review should reference the real `subagent` tool"
    );
    assert!(
        review.template.contains("parent session"),
        "/review should instruct gathering git/gh diff in the parent before explore"
    );
}

#[test]
fn unsandboxed_check_command_blocks_mutating_readonly_file_rule() {
    let ws = TempDir::new().unwrap();
    let sub = ws.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("protected.txt"), "keep\n").unwrap();

    let mut policy = WorkspacePolicy::new(ws.path().to_path_buf(), PermissionMode::WorkspaceWrite)
        .unwrap()
        .with_trust(WorkspaceTrust::Always);
    policy.sandbox_mode = kestrel::sandbox::SandboxMode::None;
    policy.add_file_rule(&FileRule::new("sub/protected.txt", FileAccess::ReadOnly).unwrap());

    // Mutating command targeting a read-only file must be blocked.
    assert!(
        policy.check_command("rm sub/protected.txt", false).is_err(),
        "mutating command on read-only file_rule must be rejected"
    );
    // Pure read-only command on a read-only file must be allowed.
    assert!(
        policy.check_command("cat sub/protected.txt", false).is_ok(),
        "read-only command on read-only file_rule should be allowed"
    );
}
