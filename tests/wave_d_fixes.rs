use kestrel::agent::{AgentConfig, AgentHarness};
use kestrel::commands::CommandRegistry;
use kestrel::llm::{ClientOptions, LlmClient};
use kestrel::policy::{PermissionMode, WorkspacePolicy};
use kestrel::server::{
    authorize_http_request, handle_http_daemon_request, handle_jsonrpc_line, HttpRequestHead,
};
use kestrel::tools::{ToolContext, ToolRegistry};
use serde_json::json;
use std::sync::Arc;

#[test]
fn http_daemon_rejects_malformed_json_and_loopback_smuggling() {
    let dir = tempfile::tempdir().unwrap();
    let policy =
        WorkspacePolicy::new(dir.path().to_path_buf(), PermissionMode::WorkspaceWrite).unwrap();
    let client = Arc::new(LlmClient::from_spec(
        "mock://http-test",
        ClientOptions::default(),
    ));
    let mut harness = AgentHarness::new(client, policy, AgentConfig::default());

    let (status, _, body) = handle_http_daemon_request(
        &mut harness,
        "POST",
        "/v1/prompt",
        false,
        b"{not valid json",
    );
    assert_eq!(status, 400, "malformed JSON must return 400: {body}");
    assert!(body.contains("invalid JSON body"), "body: {body}");

    let (status, _, body) =
        handle_http_daemon_request(&mut harness, "POST", "/v1/memory", false, b"[broken");
    assert_eq!(
        status, 400,
        "shared route malformed JSON must return 400: {body}"
    );

    // Loopback authority must reject userinfo smuggling and invalid ports.
    for bad_host in [
        "localhost@evil.com",
        "127.0.0.1@evil.com:80",
        "localhost:abc",
        "[::1]evil",
        "127.0.0.1:99999",
    ] {
        let head = HttpRequestHead {
            method: "GET".into(),
            path: "/health".into(),
            host: Some(bad_host.into()),
            ..Default::default()
        };
        assert!(
            authorize_http_request(&head, "secret", true).is_err(),
            "Host `{bad_host}` must be rejected"
        );
    }

    for good_host in [
        "localhost",
        "localhost:7788",
        "127.0.0.1:7788",
        "[::1]:7788",
    ] {
        let head = HttpRequestHead {
            method: "GET".into(),
            path: "/health".into(),
            host: Some(good_host.into()),
            ..Default::default()
        };
        assert!(
            authorize_http_request(&head, "secret", true).is_ok(),
            "Host `{good_host}` should be accepted"
        );
    }
}

#[test]
fn codemode_atomic_error_rolls_back_vm_state_and_bash_disables_parallel() {
    let dir = tempfile::tempdir().unwrap();
    let policy =
        WorkspacePolicy::new(dir.path().to_path_buf(), PermissionMode::WorkspaceWrite).unwrap();
    let ctx = ToolContext::new(policy);
    let registry = ToolRegistry::default_coding_tools(false);

    // Bash tool must never claim `runs_alongside = true`.
    let bash = registry.get("bash").expect("bash tool");
    assert!(
        !bash.runs_alongside(&json!({ "command": "echo hi" }), &ctx),
        "bash must not run concurrently inside Code Mode parallel()"
    );

    // Code Mode atomic failure must roll back `harness.vm_state`.
    let policy2 =
        WorkspacePolicy::new(dir.path().to_path_buf(), PermissionMode::WorkspaceWrite).unwrap();
    let client = Arc::new(LlmClient::from_spec(
        "mock://codemode-test",
        ClientOptions::default(),
    ));
    let harness = AgentHarness::new(client, policy2, AgentConfig::default());
    harness
        .vm_state
        .lock()
        .unwrap()
        .insert("keep".into(), json!("original"));
    let out = harness.execute_code(json!({
        "code": "state.keep = 'mutated'; state.temp = 123; throw new Error('boom');",
        "atomic": true
    }));
    assert!(out.is_error, "expected script error: {}", out.content);
    let vm = harness.vm_state.lock().unwrap();
    assert_eq!(vm.get("keep"), Some(&json!("original")));
    assert!(
        !vm.contains_key("temp"),
        "temp vm_state key should be rolled back on atomic failure"
    );
}

#[test]
fn builtin_commit_command_and_per_file_undo_work() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    let b = dir.path().join("b.txt");
    std::fs::write(&a, "a1\n").unwrap();
    std::fs::write(&b, "b1\n").unwrap();

    let cmds = CommandRegistry::discover(dir.path(), &[]);
    assert!(
        cmds.get("commit").is_some(),
        "builtin /commit starter command should exist"
    );

    let policy =
        WorkspacePolicy::new(dir.path().to_path_buf(), PermissionMode::WorkspaceWrite).unwrap();
    let client = Arc::new(LlmClient::from_spec(
        "mock://undo-file-test",
        ClientOptions::default(),
    ));
    let mut harness = AgentHarness::new(client, policy, AgentConfig::default());

    harness.checkpoints.begin_turn();
    harness.checkpoints.record_before_write(&a).unwrap();
    std::fs::write(&a, "a2\n").unwrap();
    harness.checkpoints.mark_edited(&a, Some(b"a2\n"));
    harness.checkpoints.record_before_write(&b).unwrap();
    std::fs::write(&b, "b2\n").unwrap();
    harness.checkpoints.mark_edited(&b, Some(b"b2\n"));

    let resp_str = handle_jsonrpc_line(
        &mut harness,
        r#"{"jsonrpc":"2.0","id":1,"method":"session.undo_file","params":{"path":"a.txt"}}"#,
    )
    .unwrap();
    let resp: serde_json::Value = serde_json::from_str(&resp_str).unwrap();
    assert!(resp.get("error").is_none(), "unexpected error: {resp}");
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "a1\n");
    assert_eq!(
        std::fs::read_to_string(&b).unwrap(),
        "b2\n",
        "undo_file must leave other files untouched"
    );
}
