use crate::llm::types::ToolDefinition;
use crate::policy::ActionKind;
use crate::tools::{truncate_output, Tool, ToolContext, ToolOutput};
use crate::worktree::WorktreeManager;
use serde_json::{json, Value};

pub struct WorktreeListTool;

impl Tool for WorktreeListTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "worktree_list".into(),
            description: "List active isolated git worktrees under .kestrel/worktrees/.".into(),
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
        match WorktreeManager::list(&ctx.policy.canonical_root) {
            Ok(list) => {
                ToolOutput::ok(serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into()))
            }
            Err(e) => ToolOutput::err(format!("worktree_list failed: {e}")),
        }
    }
}

pub struct WorktreeDiffTool;

impl Tool for WorktreeDiffTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "worktree_diff".into(),
            description: "Inspect committed and uncommitted changes in an isolated git worktree relative to HEAD.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Worktree ID (wt-...) or branch name (kestrel/wt-...)" }
                },
                "required": ["id"]
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(id) = args
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            return ToolOutput::err("missing required argument: id");
        };
        match WorktreeManager::diff(&ctx.policy.canonical_root, id) {
            Ok(diff) => ToolOutput::ok(truncate_output(&diff, 32_000, 600)),
            Err(e) => ToolOutput::err(format!("worktree_diff failed: {e}")),
        }
    }
}

pub struct WorktreeCreateTool;

impl Tool for WorktreeCreateTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "worktree_create".into(),
            description: "Create an isolated git worktree under .kestrel/worktrees/<id> on a fresh kestrel/* branch.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "label": { "type": "string", "description": "Optional short label included in the worktree ID and branch name" },
                    "base_ref": { "type": "string", "description": "Optional base git ref/branch/commit (default HEAD)" }
                }
            }),
        }
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        if let Err(e) =
            ctx.policy
                .check_action(&ActionKind::WriteFile(WorktreeManager::worktrees_dir(
                    &ctx.policy.canonical_root,
                )))
        {
            return ToolOutput::err(format!("worktree_create denied: {e}"));
        }
        let label = args.get("label").and_then(|v| v.as_str());
        let base_ref = args.get("base_ref").and_then(|v| v.as_str());
        match WorktreeManager::create(&ctx.policy.canonical_root, label, base_ref) {
            Ok(info) => ToolOutput::ok(serde_json::to_string_pretty(&info).unwrap_or(info.id)),
            Err(e) => ToolOutput::err(format!("worktree_create failed: {e}")),
        }
    }
}

pub struct WorktreeMergeTool;

impl Tool for WorktreeMergeTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "worktree_merge".into(),
            description: "Merge a worktree branch back into the parent workspace (applies changes to the working tree with file checkpoints by default; set `commit: true` to create a Git commit with the user's identity). Auto-cleans up on clean merge; aborts safely and preserves worktree on conflicts.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Worktree ID (wt-...) or branch name (kestrel/wt-...)" },
                    "cleanup": { "type": "boolean", "description": "Remove worktree & ephemeral branch after a clean merge (default true)" },
                    "commit": { "type": "boolean", "description": "Create a Git merge commit using the user's Git identity instead of applying uncommitted changes (default false)" }
                },
                "required": ["id"]
            }),
        }
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(id) = args
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            return ToolOutput::err("missing required argument: id");
        };
        let resolved_wt = WorktreeManager::resolve(&ctx.policy.canonical_root, id);
        let cleanup = args
            .get("cleanup")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let commit = args
            .get("commit")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if ctx.policy.mode == crate::policy::PermissionMode::ReadOnly {
            return ToolOutput::err("worktree_merge denied: write blocked in read-only mode");
        }
        if commit {
            let branch = resolved_wt
                .as_ref()
                .map(|wt| wt.branch.as_str())
                .unwrap_or(id);
            if let Err(e) = ctx
                .policy
                .check_command(&format!("git merge --no-ff --no-edit {branch}"), false)
            {
                return ToolOutput::err(format!("worktree_merge denied: {e}"));
            }
        }
        let root = &ctx.policy.canonical_root;
        match ctx.checkpoints.recording(|before_write| {
            let checked = |path: &std::path::Path| {
                ctx.policy.check_merge_target(path)?;
                before_write(path)
            };
            WorktreeManager::merge_with_options(root, id, cleanup, commit, &checked)
        }) {
            Ok(mut outcome) => {
                // Only a merge that a model asked for has a checkpoint.
                if outcome.merged && outcome.had_changes && !commit {
                    outcome.summary.push_str(" `/undo` takes it back.");
                }
                let text = serde_json::to_string_pretty(&outcome)
                    .unwrap_or_else(|_| outcome.summary.clone());
                if outcome.merged {
                    ToolOutput::ok(text)
                } else {
                    ToolOutput::err(truncate_output(&text, 32_000, 600))
                }
            }
            Err(e) => ToolOutput::err(format!("worktree_merge failed: {e}")),
        }
    }
}

pub struct WorktreeRemoveTool;

impl Tool for WorktreeRemoveTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "worktree_remove".into(),
            description:
                "Remove a git worktree that Kestrel made and delete its ephemeral kestrel/* branch."
                    .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Worktree ID (wt-...) or branch name (kestrel/wt-...)" },
                    "force": { "type": "boolean", "description": "Force removal even with uncommitted changes (default true)" }
                },
                "required": ["id"]
            }),
        }
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(id) = args
            .get("id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            return ToolOutput::err("missing required argument: id");
        };
        let target_path = WorktreeManager::resolve(&ctx.policy.canonical_root, id)
            .map(|wt| wt.path)
            .unwrap_or_else(|_| {
                WorktreeManager::worktrees_dir(&ctx.policy.canonical_root).join(id)
            });
        if let Err(e) = ctx.policy.check_action(&ActionKind::WriteFile(target_path)) {
            return ToolOutput::err(format!("worktree_remove denied: {e}"));
        }
        let force = args.get("force").and_then(|v| v.as_bool()).unwrap_or(true);
        match WorktreeManager::remove(&ctx.policy.canonical_root, id, force) {
            Ok(()) => ToolOutput::ok(format!("Removed worktree '{id}'.")),
            Err(e) => ToolOutput::err(format!("worktree_remove failed: {e}")),
        }
    }
}
