use crate::llm::types::ToolDefinition;
use crate::policy::ApprovalDecision;
use crate::session::PlanStep;
use crate::tools::{Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub(crate) const EXIT_PLAN_MODE: &str = "exit_plan_mode";

pub struct TaskPlanTool;

/// Tool active only while interactive Plan Mode is enabled: presents the proposed Markdown plan
/// to the user for approval and transitions back to the write/execute mode upon approval.
pub struct ExitPlanModeTool {
    pub approved: Arc<AtomicBool>,
    pub plan_file: PathBuf,
}

impl Tool for ExitPlanModeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: EXIT_PLAN_MODE.into(),
            description: "Submit your completed implementation plan in Plan Mode for user approval. Upon approval, Kestrel exits read-only Plan Mode and lets you execute the plan.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Short title for the implementation plan" },
                    "plan": { "type": "string", "description": "Structured Markdown plan covering files to change, approach, and verification" },
                    "steps": {
                        "type": "array",
                        "description": "Optional checklist of implementation steps",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string" },
                                "status": { "type": "string", "enum": ["pending", "in_progress", "done", "skipped"] }
                            },
                            "required": ["title", "status"]
                        }
                    }
                },
                "required": ["title", "plan"]
            }),
        }
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(title) = args
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolOutput::err("missing required argument: title");
        };
        let Some(plan) = args
            .get("plan")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolOutput::err("missing required argument: plan");
        };

        if let Some(arr) = args.get("steps").and_then(|v| v.as_array()) {
            let mut steps = Vec::with_capacity(arr.len());
            for item in arr {
                let st_title = item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let status = item
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("pending")
                    .trim()
                    .to_string();
                if !st_title.is_empty() {
                    steps.push(PlanStep {
                        title: st_title,
                        status,
                    });
                }
            }
            if !steps.is_empty() {
                *ctx.plan.lock().unwrap_or_else(|e| e.into_inner()) = steps;
            }
        }

        // Save plan artifact under `.kestrel/plans/<session>.md` (best effort).
        if let Some(parent) = self.plan_file.parent() {
            if std::fs::create_dir_all(parent).is_ok() {
                let doc = format!("# {title}\n\n{plan}\n");
                let _ = crate::writes::write_checked(&self.plan_file, doc.as_bytes());
            }
        }

        let summary = format!("Approve plan: {title}\n\n{plan}");
        match ctx.policy.approval.decide(&summary) {
            ApprovalDecision::AllowOnce
            | ApprovalDecision::AlwaysAllowCategory
            | ApprovalDecision::AlwaysSave => {
                self.approved.store(true, Ordering::SeqCst);
                ToolOutput::ok(format!(
                    "Plan '{title}' approved. Exiting read-only Plan Mode — proceed to execute the plan."
                ))
            }
            ApprovalDecision::DenyWithNote(note) => ToolOutput::ok(format!(
                "Plan not approved yet. User requested revisions: {note}\nStay in read-only Plan Mode, update your plan, and call `{EXIT_PLAN_MODE}` again."
            )),
            ApprovalDecision::Deny => ToolOutput::ok(format!(
                "Plan was not approved. Stay in read-only Plan Mode and ask the user what to change before calling `{EXIT_PLAN_MODE}` again."
            )),
        }
    }
}

impl Tool for TaskPlanTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "task_plan".into(),
            description: "Write or update your list of steps for a task with several parts, so that none is forgotten.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": { "type": "string" },
                                "status": { "type": "string", "enum": ["pending", "in_progress", "done", "skipped"] }
                            },
                            "required": ["title", "status"]
                        }
                    }
                },
                "required": ["steps"]
            }),
        }
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(arr) = args.get("steps").and_then(|v| v.as_array()) else {
            return ToolOutput::err("missing required array argument: steps");
        };
        let mut steps = Vec::with_capacity(arr.len());
        for item in arr {
            let title = item
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let status = item
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("pending")
                .trim()
                .to_string();
            if !title.is_empty() {
                steps.push(PlanStep { title, status });
            }
        }
        let summary = steps
            .iter()
            .enumerate()
            .map(|(i, s)| format!("{}. [{}] {}", i + 1, s.status, s.title))
            .collect::<Vec<_>>()
            .join("\n");
        *ctx.plan.lock().unwrap() = steps;
        ToolOutput::ok(format!("Updated plan:\n{summary}"))
    }
}
