use kestrel::agent::{AgentConfig, AgentHarness};
use kestrel::llm::{ClientOptions, LlmClient};
use kestrel::policy::{PermissionMode, WorkspacePolicy};
use kestrel::server::handle_http_daemon_request;
use std::sync::Arc;

#[test]
fn http_daemon_exposes_steer_diff_undo_redo_and_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("demo.txt");
    std::fs::write(&f, "v1\n").unwrap();

    let policy =
        WorkspacePolicy::new(dir.path().to_path_buf(), PermissionMode::WorkspaceWrite).unwrap();
    let client = Arc::new(LlmClient::from_spec(
        "mock://http-parity",
        ClientOptions::default(),
    ));
    let mut harness = AgentHarness::new(client, policy, AgentConfig::default());

    // GET /v1/tasks returns empty tasks list.
    let (status, _, body) =
        handle_http_daemon_request(&mut harness, "GET", "/v1/tasks", false, b"");
    assert_eq!(status, 200, "body: {body}");
    let val: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(val["tasks"].is_array());

    // POST /v1/steer validates message and returns accepted: false when idle.
    let (status, _, _) =
        handle_http_daemon_request(&mut harness, "POST", "/v1/steer", false, b"{}");
    assert_eq!(status, 400);
    let (status, _, body) = handle_http_daemon_request(
        &mut harness,
        "POST",
        "/v1/steer",
        false,
        br#"{"message":"focus on tests"}"#,
    );
    assert_eq!(status, 200, "body: {body}");
    let val: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(val["accepted"], false);

    // Record a turn edit, inspect GET /v1/diff, then POST /v1/undo and POST /v1/redo.
    harness.checkpoints.begin_turn();
    harness.checkpoints.record_before_write(&f).unwrap();
    std::fs::write(&f, "v2\n").unwrap();
    harness.checkpoints.mark_edited(&f, Some(b"v2\n"));

    let (status, _, body) =
        handle_http_daemon_request(&mut harness, "GET", "/v1/diff?scope=session", false, b"");
    assert_eq!(status, 200, "body: {body}");
    assert!(
        body.contains("demo.txt"),
        "expected diff to mention demo.txt: {body}"
    );

    let (status, _, body) =
        handle_http_daemon_request(&mut harness, "POST", "/v1/undo", false, b"");
    assert_eq!(status, 200, "body: {body}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "v1\n");

    let (status, _, body) =
        handle_http_daemon_request(&mut harness, "POST", "/v1/redo", false, b"");
    assert_eq!(status, 200, "body: {body}");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "v2\n");
}
