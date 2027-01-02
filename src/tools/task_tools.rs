use crate::llm::types::ToolDefinition;
use crate::policy::{Need, PermissionMode};
use crate::tasks::TaskSummary;
use crate::tools::bash_tool::can_repeat;
use crate::tools::{truncate_output, Tool, ToolContext, ToolOutput};
use serde_json::{json, Value};

pub struct TaskStartTool;

impl Tool for TaskStartTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "task_start".into(),
            description: "Start a non-blocking sandboxed background shell task (dev server, file watcher, long build) with ring-buffered + .kestrel/tasks/<id>.log capture. Tasks are automatically stopped when Kestrel exits (in `kestrel run`, pass `--keep-tasks` to leave them running).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to run in the background" },
                    "label": { "type": "string", "description": "Optional short human-readable task label" },
                    "working_dir": { "type": "string", "description": "Folder to run it in, relative to the workspace, or the full path of another folder of the user" },
                    "network": { "type": "boolean", "description": "Set to true for a server that opens a port, or a command that needs the network. The user may be asked. Without it there is no network." }
                },
                "required": ["command"]
            }),
        }
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        if ctx.policy.mode == PermissionMode::ReadOnly {
            return ToolOutput::err("task_start is blocked in read-only mode");
        }
        let Some(command) = args.get("command").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: command");
        };
        let label = args.get("label").and_then(|v| v.as_str());
        let working_dir = args.get("working_dir").and_then(|v| v.as_str());
        let network = args["network"] == true || ctx.policy.has_network_rule(command);
        match start(ctx, command, label, working_dir, network) {
            Ok((summary, note)) => {
                let summary = serde_json::to_string_pretty(&summary).unwrap_or(summary.id);
                ToolOutput::ok(format!("{summary}{note}"))
            }
            Err(e) => ToolOutput::err(format!("task_start failed: {e}")),
        }
    }
}

/// Starts a command, and again with a network or ports if it fails at once for want of them and the
/// user allows it. With it comes what the model has to know about that.
fn start(
    ctx: &ToolContext,
    command: &str,
    label: Option<&str>,
    working_dir: Option<&str>,
    network: bool,
) -> anyhow::Result<(TaskSummary, String)> {
    let hook = || ctx.gate.when_task_ends(&ctx.policy.canonical_root);
    let tasks = &ctx.tasks;
    let mut policy = ctx.policy.clone();
    let mut task = tasks.start_for(&policy, command, label, working_dir, network, hook())?;
    let mut note = String::new();
    // Why another one failed, the model hears once it has ended.
    while let Some(need) = can_repeat(command)
        .then(|| tasks.lacked_at_start(&task.id))
        .flatten()
    {
        match ctx.policy.may_run_again(command, need) {
            Some(Ok(())) => {
                // One that goes on without its port makes room for the next.
                tasks.stop(&task.id)?;
                tasks.status(&task.id)?;
                let cwd = match working_dir {
                    Some(dir) => ctx.policy.resolve_workspace_path(dir)?,
                    None => ctx.policy.canonical_root.clone(),
                };
                let with = match need {
                    Need::Network => "a network",
                    Need::Ports => "ports on this computer",
                };
                policy.sandbox_extra.localhost |= need == Need::Ports;
                let network = need == Need::Network;
                task = tasks.launch(&policy, command, label, &cwd, network, hook())?;
                note = format!(
                    "\n[It failed without {with}. The user allowed that, so it was started again.]"
                );
            }
            Some(Err(why)) => {
                note =
                    format!("\n[It failed without a network, and {why}. Do not ask for it again.]");
                break;
            }
            None => {
                note = format!("\n[{}]", need.advice());
                break;
            }
        }
    }
    if !note.is_empty() {
        task = tasks.status(&task.id)?;
    }
    // Otherwise, if it has ended meanwhile, the model hears that with its next step.
    Ok((task, note))
}

pub struct TaskListTool;

impl Tool for TaskListTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "task_list".into(),
            description: "List all managed background tasks and their current running/completed/stopped status.".into(),
            parameters: json!({
                "type": "object",
                "properties": {}
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn execute(&self, _args: Value, ctx: &ToolContext) -> ToolOutput {
        let list = ctx.tasks.list();
        ToolOutput::ok(serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()))
    }
}

pub struct TaskStatusTool;

impl Tool for TaskStatusTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "task_status".into(),
            description: "Check status, PID, exit code, and log path of a background task by ID."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Background task ID (task-...)" }
                },
                "required": ["id"]
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(id) = args.get("id").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: id");
        };
        match ctx.tasks.status(id) {
            Ok(summary) => {
                ToolOutput::ok(serde_json::to_string_pretty(&summary).unwrap_or(summary.id))
            }
            Err(e) => ToolOutput::err(e.to_string()),
        }
    }
}

pub struct TaskOutputTool;

impl Tool for TaskOutputTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "task_output".into(),
            description: "Read recent stdout/stderr tail lines from a managed background task. Give \
                          `wait_secs` to wait until it has ended, instead of asking again and again."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Background task ID (task-...)" },
                    "tail_lines": { "type": "integer", "description": "Number of recent lines to return (default 80, max 500)" },
                    "wait_secs": { "type": "integer", "description": "Wait this long for the task to end first (at most 600)" }
                },
                "required": ["id"]
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(id) = args.get("id").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: id");
        };
        let tail = args
            .get("tail_lines")
            .and_then(|v| v.as_u64())
            .unwrap_or(80) as usize;
        if let Some(secs) = args["wait_secs"].as_u64() {
            let limit = std::time::Duration::from_secs(secs.min(600));
            ctx.tasks.wait(id, limit);
        }
        match ctx.tasks.output(id, tail) {
            Ok((summary, output)) => {
                let is_kept_offline = ctx.policy.is_kept_offline(&summary.command);
                let header = format!(
                    "Task {} (state={:?}, pid={}, exit={:?}, log={})\n---\n",
                    summary.id,
                    summary.state,
                    summary.pid,
                    summary.exit_code,
                    summary.log_path.display()
                );
                let mut text = truncate_output(&format!("{header}{output}"), 24_000, 400);
                let lacked = ctx.tasks.lacked(id).filter(|_| !is_kept_offline);
                if let Some(need) = lacked {
                    text.push_str(&format!("\n[{}]", need.advice()));
                }
                ToolOutput::ok(text)
            }
            Err(e) => ToolOutput::err(e.to_string()),
        }
    }
}

pub struct TaskStopTool;

impl Tool for TaskStopTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "task_stop".into(),
            description: "Gracefully stop a running background task (SIGTERM -> SIGKILL to its process group).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Background task ID (task-...)" }
                },
                "required": ["id"]
            }),
        }
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        if ctx.policy.mode == PermissionMode::ReadOnly {
            return ToolOutput::err("task_stop is blocked in read-only mode");
        }
        let Some(id) = args.get("id").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: id");
        };
        match ctx.tasks.stop(id) {
            Ok(summary) => {
                ToolOutput::ok(serde_json::to_string_pretty(&summary).unwrap_or(summary.id))
            }
            Err(e) => ToolOutput::err(e.to_string()),
        }
    }
}
