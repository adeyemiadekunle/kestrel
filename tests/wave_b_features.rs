//! Regression tests for Wave B core features: Auto Post-Edit LSP Diagnostics & Interactive Plan Mode.

use kestrel::agent::{AgentConfig, AgentHarness};
use kestrel::llm::{ClientOptions, LlmClient};
use kestrel::policy::{ApprovalDecision, ApprovalHandler, PermissionMode, WorkspacePolicy};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tempfile::TempDir;

struct ScriptedApprovals {
    calls: AtomicUsize,
    decisions: Vec<ApprovalDecision>,
}

impl ApprovalHandler for ScriptedApprovals {
    fn confirm(&self, _action_summary: &str) -> bool {
        true
    }
    fn decide(&self, _action_summary: &str) -> ApprovalDecision {
        let i = self.calls.fetch_add(1, Ordering::SeqCst);
        self.decisions
            .get(i)
            .cloned()
            .unwrap_or(ApprovalDecision::AllowOnce)
    }
}

#[test]
fn interactive_plan_mode_enforces_readonly_saves_artifact_and_transitions_on_approval() {
    let ws = TempDir::new().unwrap();
    let approvals = Arc::new(ScriptedApprovals {
        calls: AtomicUsize::new(0),
        decisions: vec![
            ApprovalDecision::DenyWithNote("include rollback steps".into()),
            ApprovalDecision::AllowOnce,
        ],
    });
    let policy = WorkspacePolicy::new(ws.path().to_path_buf(), PermissionMode::WorkspaceWrite)
        .unwrap()
        .with_approval(approvals);
    let client = Arc::new(LlmClient::from_spec(
        "mock://plan-test",
        ClientOptions::default(),
    ));
    let mut harness = AgentHarness::new(client, policy, AgentConfig::default());

    // Enter Plan Mode: enforces ReadOnly and registers exit_plan_mode.
    assert_eq!(harness.enter_plan_mode(), PermissionMode::ReadOnly);
    assert!(harness.plan_mode);
    assert!(harness.tools.get("exit_plan_mode").is_some());
    assert!(harness.tools.get("write_file").is_none());

    // First submission gets DenyWithNote: stays in read-only Plan Mode.
    let rev = harness.execute_tool(
        "exit_plan_mode",
        json!({
            "title": "Refactor auth",
            "plan": "1. Update token parser",
            "steps": [{ "title": "Update token parser", "status": "pending" }]
        }),
    );
    assert!(!rev.is_error, "{}", rev.content);
    assert!(rev.content.contains("include rollback steps"));
    assert!(harness.plan_mode);
    assert_eq!(harness.policy.mode, PermissionMode::ReadOnly);

    // Plan artifact was written under `.kestrel/plans/<session>.md`.
    let plan_file = ws
        .path()
        .join(".kestrel")
        .join("plans")
        .join(format!("{}.md", harness.session.id));
    assert!(
        plan_file.is_file(),
        "expected plan artifact at {plan_file:?}"
    );
    let saved = std::fs::read_to_string(&plan_file).unwrap();
    assert!(saved.contains("# Refactor auth"));

    // Second submission is approved.
    let ok = harness.execute_tool(
        "exit_plan_mode",
        json!({
            "title": "Refactor auth",
            "plan": "1. Update token parser\n2. Add rollback",
            "steps": [
                { "title": "Update token parser", "status": "pending" },
                { "title": "Add rollback", "status": "pending" }
            ]
        }),
    );
    assert!(!ok.is_error, "{}", ok.content);
    assert!(ok.content.contains("approved"));

    // Manual exit restores prior WorkspaceWrite mode and removes exit_plan_mode.
    assert_eq!(harness.exit_plan_mode(None), PermissionMode::WorkspaceWrite);
    assert!(!harness.plan_mode);
    assert!(harness.tools.get("exit_plan_mode").is_none());
    assert!(harness.tools.get("write_file").is_some());
}

#[test]
fn lsp_post_edit_diagnostics_is_noop_when_no_server_is_active_or_configured() {
    let ws = TempDir::new().unwrap();
    let file = ws.path().join("lib.rs");
    std::fs::write(&file, "fn broken( {}\n").unwrap();

    let lsp = kestrel::intel::lsp::LspManager::new(ws.path().to_path_buf(), Vec::new());
    // Must NOT cold-spawn rust-analyzer when neither running nor explicitly configured.
    assert!(lsp.post_edit_diagnostics(&file, 10).is_none());
}
