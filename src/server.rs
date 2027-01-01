use crate::agent::{AgentHarness, CollectingEventSink, EventSink, HarnessEvent};
use crate::checkpoint::CheckpointManager;
use crate::commands::CommandRegistry;
use crate::intel::diagnostics::run_workspace_diagnostics;
use crate::intel::repo_map::build_visible_repo_map;
use crate::llm::capabilities::ProviderKind;
use crate::llm::types::{ContentPart, ToolDefinition};
use crate::llm::{list_provider_models, live_providers, ClientOptions};
use crate::mcp::{read_jsonrpc_message, write_jsonrpc_message, NotJson};
use crate::memory::{MemoryScope, MemoryStore};
use crate::plugins::PluginManager;
use crate::policy::{
    ActionKind, ApprovalDecision, ApprovalHandler, PermissionMode, Question, WorkspacePolicy,
};
use crate::skills::SkillManager;
use crate::tasks::BackgroundTaskManager;
use crate::tools::subagent_tool::SubagentPreset;
use crate::tools::{Tool, ToolContext, ToolOutput};
use crate::turn::TurnControl;
use crate::worktree::WorktreeManager;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::time::Duration;

struct StdioJsonRpcSink {
    out: Arc<Mutex<io::Stdout>>,
    use_content_length: bool,
}

impl EventSink for StdioJsonRpcSink {
    fn on_event(&self, event: &HarnessEvent) {
        if let Ok(params) = serde_json::to_value(event) {
            let note = json!({
                "jsonrpc": "2.0",
                "method": "harness/event",
                "params": params,
            });
            let mut g = self.out.lock().unwrap();
            let _ = write_jsonrpc_message(&mut *g, &note, self.use_content_length);
        }
    }
}

struct RpcCallbackBridge {
    out: Arc<Mutex<io::Stdout>>,
    use_content_length: Arc<AtomicBool>,
    waiters: Waiters,
    next_id: AtomicU64,
}

/// Who waits for which answer of the program. `None` once it cannot answer any more.
type Waiters = Arc<Mutex<Option<HashMap<String, mpsc::Sender<Value>>>>>;

impl RpcCallbackBridge {
    /// Sends the program a request and waits for the answer. `None` if there is none in time, the
    /// turn is stopped or the program is gone.
    fn request(&self, method: &str, params: Value, limit: Option<Duration>) -> Option<Value> {
        let id = format!("cb-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = mpsc::channel();
        self.waiters
            .lock()
            .unwrap()
            .as_mut()?
            .insert(id.clone(), tx);
        let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let sent = {
            let mut out = self.out.lock().unwrap();
            let use_cl = self.use_content_length.load(Ordering::Relaxed);
            write_jsonrpc_message(&mut *out, &message, use_cl)
        };
        let answer = sent.ok().and_then(|()| crate::turn::receive(&rx, limit));
        if let Some(waiters) = self.waiters.lock().unwrap().as_mut() {
            waiters.remove(&id);
        }
        answer
    }

    /// Lets the user of the program answer a question of the model.
    fn ask(&self, question: &Question) -> Option<String> {
        let mut params = json!({ "text": question.text, "options": question.options });
        for (name, value) in [("server", &question.server), ("url", &question.url)] {
            if let Some(value) = value {
                params[name] = json!(value);
            }
        }
        // People take as long as they need.
        let reply = self.request("question.ask", params, None)?;
        reply["result"]["answer"].as_str().map(ToString::to_string)
    }

    /// Lets the host program approve or deny a side-effecting action (`2C`).
    fn approve(&self, action_summary: &str) -> ApprovalDecision {
        let params = json!({
            "action": action_summary,
            "can_save": crate::policy::ChannelApprovalHandler::save_label(action_summary).is_some(),
        });
        let Some(reply) = self.request("approval.ask", params, None) else {
            return ApprovalDecision::Deny;
        };
        if reply.get("error").is_some() {
            return ApprovalDecision::Deny;
        }
        let result = &reply["result"];
        let note = result
            .get("note")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(decision) = result.get("decision").and_then(Value::as_str) {
            return match decision.trim().to_ascii_lowercase().as_str() {
                "allow_once" | "allow" | "once" | "yes" => ApprovalDecision::AllowOnce,
                "always_session" | "always" | "allow_always" => {
                    ApprovalDecision::AlwaysAllowCategory
                }
                "always_save" | "save" => ApprovalDecision::AlwaysSave,
                _ => match note {
                    Some(n) => ApprovalDecision::DenyWithNote(n.to_string()),
                    None => ApprovalDecision::Deny,
                },
            };
        }
        if let Some(approved) = result.get("approved").and_then(Value::as_bool) {
            return if approved {
                ApprovalDecision::AllowOnce
            } else if let Some(n) = note {
                ApprovalDecision::DenyWithNote(n.to_string())
            } else {
                ApprovalDecision::Deny
            };
        }
        match note {
            Some(n) => ApprovalDecision::DenyWithNote(n.to_string()),
            None => ApprovalDecision::Deny,
        }
    }

    fn invoke(&self, name: &str, args: Value) -> ToolOutput {
        let params = json!({ "name": name, "arguments": args });
        match self.request("tool.invoke", params, Some(Duration::from_secs(60))) {
            Some(resp) => {
                if let Some(err) = resp.get("error") {
                    let msg = err
                        .get("message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("host callback error");
                    return ToolOutput::err(msg.to_string());
                }
                let result = resp.get("result").cloned().unwrap_or(Value::Null);
                if let Some(obj) = result.as_object() {
                    let is_err = obj
                        .get("is_error")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let content = match obj.get("content") {
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                        None => result.to_string(),
                    };
                    if is_err {
                        ToolOutput::err(content)
                    } else {
                        ToolOutput::ok(content)
                    }
                } else if let Some(s) = result.as_str() {
                    ToolOutput::ok(s.to_string())
                } else {
                    ToolOutput::ok(result.to_string())
                }
            }
            None => ToolOutput::err(format!(
                "host callback for tool '{name}' timed out or disconnected"
            )),
        }
    }
}

struct RpcPolicyHandler {
    inner: Arc<dyn ApprovalHandler>,
    bridge: Arc<RpcCallbackBridge>,
    ask_approvals: bool,
    ask_questions: bool,
    /// Set while the program is asked, so that it can call back before it answers.
    busy: Option<Arc<AtomicBool>>,
}

impl ApprovalHandler for RpcPolicyHandler {
    fn confirm(&self, action_summary: &str) -> bool {
        if self.ask_approvals {
            self.decide(action_summary).is_allowed()
        } else {
            self.inner.confirm(action_summary)
        }
    }

    fn decide(&self, action_summary: &str) -> ApprovalDecision {
        if self.ask_approvals {
            let _busy = self.busy.as_deref().map(InFlightGuard::new);
            self.bridge.approve(action_summary)
        } else {
            self.inner.decide(action_summary)
        }
    }

    fn can_ask(&self) -> bool {
        self.ask_approvals || self.inner.can_ask()
    }

    fn can_answer(&self) -> bool {
        self.ask_questions || self.inner.can_answer()
    }

    fn ask(&self, question: &Question) -> Option<String> {
        if self.ask_questions {
            let answer = self.bridge.ask(question)?;
            let trimmed = answer.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        } else {
            self.inner.ask(question)
        }
    }

    fn opens_pages(&self) -> bool {
        !self.ask_questions && self.inner.opens_pages()
    }
}

struct RpcCallbackTool {
    def: ToolDefinition,
    read_only: bool,
    bridge: Arc<RpcCallbackBridge>,
}

impl Tool for RpcCallbackTool {
    fn definition(&self) -> ToolDefinition {
        self.def.clone()
    }

    fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        if !self.read_only {
            let action = ActionKind::ExternalTool(self.def.name.clone());
            if let Err(e) = ctx.policy.check_action(&action) {
                return ToolOutput::err(e.to_string());
            }
        }
        self.bridge.invoke(&self.def.name, args)
    }
}

/// The answer to a message that cannot be read.
fn not_json() -> Value {
    let error = json!({ "code": -32700, "message": "this is not valid JSON" });
    json!({ "jsonrpc": "2.0", "id": null, "error": error })
}

/// Runs the MCP 2024-11-05 tool server over stdio (supporting both NDJSON and Content-Length framing).
pub fn serve_mcp_stdio(harness: &mut AgentHarness) -> Result<()> {
    /// Which requests wait, which one runs, and which ones the client does not want any more.
    #[derive(Default)]
    struct Calls {
        waiting: HashSet<String>,
        running: Option<String>,
        cancelled: HashSet<String>,
    }
    let stdout = Arc::new(Mutex::new(io::stdout()));
    let calls = Arc::new(Mutex::new(Calls::default()));
    let control = harness.control.clone();
    let (requests, incoming) = mpsc::channel::<(Value, Value, bool)>();
    let (out, known) = (stdout.clone(), calls.clone());
    // Read on a thread, so that a ping is answered and a call can be cancelled while one runs.
    std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        loop {
            let (msg, use_cl) = match read_jsonrpc_message(&mut reader) {
                Ok(message) => message,
                Err(e) if e.is::<NotJson>() => {
                    let _ = write_jsonrpc_message(&mut *out.lock().unwrap(), &not_json(), false);
                    continue;
                }
                Err(_) => break,
            };
            let method = msg.get("method").and_then(Value::as_str);
            let Some(id) = msg.get("id").cloned() else {
                if method == Some("notifications/cancelled") {
                    let id = msg["params"]["requestId"].to_string();
                    let mut calls = known.lock().unwrap();
                    if calls.running.as_ref() == Some(&id) {
                        calls.cancelled.insert(id);
                        control.stop();
                    } else if calls.waiting.contains(&id) {
                        calls.cancelled.insert(id);
                    }
                }
                continue;
            };
            if method == Some("ping") {
                let pong = answer(&id, Ok(json!({})));
                let _ = write_jsonrpc_message(&mut *out.lock().unwrap(), &pong, use_cl);
                continue;
            }
            known.lock().unwrap().waiting.insert(id.to_string());
            if requests.send((msg, id, use_cl)).is_err() {
                return;
            }
        }
        drop(requests);
        // Requests that were piped in are still answered, unless nobody reads the answers.
        loop {
            if reader_is_gone(&mut out.lock().unwrap()) {
                control.stop();
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });

    for (msg, req_id, use_cl) in incoming {
        let id = req_id.to_string();
        // From here on it can be stopped, also before the model is asked.
        let running = {
            let mut calls = calls.lock().unwrap();
            calls.waiting.remove(&id);
            if calls.cancelled.remove(&id) {
                continue;
            }
            calls.running = Some(id.clone());
            harness.control.run()
        };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        let described = |d: ToolDefinition, read_only: bool| {
            let mut item = json!({
                "name": d.name,
                "description": d.description,
                "inputSchema": d.parameters,
            });
            if read_only {
                item["annotations"] = json!({ "readOnlyHint": true });
            }
            item
        };
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "kestrel", "version": env!("CARGO_PKG_VERSION") }
            })),
            "tools/list" => {
                let mut defs = harness.tools.definitions();
                for extra in ["repo_map", "diagnostics"] {
                    if !defs.iter().any(|tool| tool.name == extra) {
                        defs.extend(harness.catalog.get(extra).map(|tool| tool.definition()));
                    }
                }
                let mut tools: Vec<Value> = defs
                    .into_iter()
                    .map(|d| {
                        let ro = harness
                            .tools
                            .get(&d.name)
                            .or_else(|| harness.catalog.get(&d.name).cloned())
                            .is_some_and(|t| t.is_read_only());
                        described(d, ro)
                    })
                    .collect();
                tools.push(json!({
                    "name": "agent_prompt",
                    "description": "Run a full multi-step coding agent prompt in the workspace.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "prompt": { "type": "string" },
                            "schema": {
                                "type": "object",
                                "description": "A JSON Schema, if the answer has to be JSON that fits it"
                            }
                        },
                        "required": ["prompt"]
                    }
                }));
                Ok(json!({ "tools": tools }))
            }
            "tools/call" => {
                let name = text(&params, "name");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let (text, is_err) = if name == "agent_prompt" {
                    let sink = CollectingEventSink::default();
                    match run(harness, text(&args, "prompt"), Vec::new(), &args, &sink) {
                        // A report is not what was asked for.
                        Ok(reply) => {
                            let lacks_answer = answer_schema(&args).is_some();
                            (reply, lacks_answer && harness.answer.is_none())
                        }
                        Err(e) => (format!("{e:#}"), true),
                    }
                } else {
                    let _turn = crate::turn::join(Some(running.signal.clone()));
                    let out = harness.execute_tool(name, args);
                    (out.content, out.is_error)
                };
                Ok(json!({ "content": [{ "type": "text", "text": text }], "isError": is_err }))
            }
            other => Err(RpcError::unknown(other)),
        };
        drop(running);
        let is_unwanted = {
            let mut calls = calls.lock().unwrap();
            calls.running = None;
            calls.cancelled.remove(&id)
        };
        // The protocol has no answer to a request that was cancelled.
        if !is_unwanted {
            let resp = answer(&req_id, result);
            write_jsonrpc_message(&mut *stdout.lock().unwrap(), &resp, use_cl)?;
        }
    }

    Ok(())
}

/// Why a request failed. The servers send it in their own way.
struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

type RpcResult = std::result::Result<Value, RpcError>;

/// The codes of JSON-RPC, and those of Kestrel.
const UNKNOWN_METHOD: i64 = -32601;
const BAD_PARAMS: i64 = -32602;
const FAILED: i64 = -32000;
const NOT_FOUND: i64 = -32004;
const BUSY: i64 = -32009;
const NOT_RUN: i64 = -32010;

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    fn unknown(method: &str) -> Self {
        Self::new(UNKNOWN_METHOD, format!("method not found: {method}"))
    }
}

impl From<anyhow::Error> for RpcError {
    fn from(e: anyhow::Error) -> Self {
        Self::new(FAILED, format!("{e:#}"))
    }
}

/// The JSON-RPC answer to a request.
fn answer(id: &Value, result: RpcResult) -> Value {
    match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(e) => {
            let mut error = json!({ "code": e.code, "message": e.message });
            if let Some(data) = e.data {
                error["data"] = data;
            }
            json!({ "jsonrpc": "2.0", "id": id, "error": error })
        }
    }
}

fn optional_text<'a>(params: &'a Value, name: &str) -> Option<&'a str> {
    params.get(name).and_then(Value::as_str)
}

fn text<'a>(params: &'a Value, name: &str) -> &'a str {
    optional_text(params, name).unwrap_or_default()
}

fn number(params: &Value, name: &str, default: u64) -> u64 {
    params.get(name).and_then(Value::as_u64).unwrap_or(default)
}

fn flag(params: &Value, name: &str, default: bool) -> bool {
    params.get(name).and_then(Value::as_bool).unwrap_or(default)
}

fn memory_scope(params: &Value) -> Option<MemoryScope> {
    optional_text(params, "scope").and_then(MemoryScope::parse)
}

#[derive(Clone)]
struct SharedRpcState {
    session_id: String,
    model: String,
    config: Option<Arc<crate::config::HarnessConfig>>,
    permission_mode: String,
    reports_to: Option<String>,
    policy: WorkspacePolicy,
    skills: Arc<SkillManager>,
    plugins: Arc<PluginManager>,
    commands: Arc<CommandRegistry>,
    subagents: Arc<[SubagentPreset]>,
    memory: Arc<MemoryStore>,
    checkpoints: Arc<CheckpointManager>,
    tasks: Arc<BackgroundTaskManager>,
    suggestions: Arc<crate::suggest::Suggestions>,
}

impl SharedRpcState {
    fn from_harness(harness: &AgentHarness) -> Self {
        Self {
            session_id: harness.session.id.clone(),
            model: harness.client.spec.canonical_id(),
            config: harness.harness_config.clone(),
            permission_mode: harness.policy.mode.as_str().to_string(),
            reports_to: crate::reports::settings(harness.harness_config.as_deref())
                .map(|reports| reports.endpoint.clone()),
            policy: harness.policy.clone(),
            skills: harness.skills.clone(),
            plugins: harness.plugins.clone(),
            commands: harness.commands.clone(),
            subagents: harness.subagent_presets.clone().into(),
            memory: harness.memory.clone(),
            checkpoints: harness.checkpoints.clone(),
            tasks: harness.tasks.clone(),
            suggestions: harness.suggestions(),
        }
    }
}

struct InFlightGuard<'a>(&'a AtomicBool);

impl<'a> InFlightGuard<'a> {
    fn new(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::Release);
        Self(flag)
    }
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Requests that wait for their turn, seen from the thread that reads them.
#[derive(Default)]
struct RpcQueue {
    /// Requests that were passed on and not answered yet.
    open: AtomicUsize,
    /// How often a turn was stopped. Prompts queued before a stop are not run after it.
    stops: AtomicUsize,
}

/// Whether the program at the other end of this pipe has closed it or ended.
#[cfg(unix)]
fn reader_is_gone(output: &mut io::Stdout) -> bool {
    use std::os::fd::AsRawFd;
    let mut poll = libc::pollfd {
        fd: output.as_raw_fd(),
        // macOS only tells when asked.
        events: libc::POLLHUP,
        revents: 0,
    };
    // SAFETY: a plain syscall with one valid entry, which does not wait.
    let ready = unsafe { libc::poll(&mut poll, 1, 0) };
    ready > 0 && poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
}

/// Whether the program at the other end of this pipe has closed it or ended.
#[cfg(not(unix))]
fn reader_is_gone(output: &mut io::Stdout) -> bool {
    // Between two messages, an empty line means nothing.
    output
        .write_all(b"\n")
        .and_then(|()| output.flush())
        .is_err()
}

/// Answers `session.stop` and `session.steer`, which act on the turn that is running.
fn control_turn(
    control: &TurnControl,
    queue: &RpcQueue,
    method: &str,
    params: &Value,
) -> RpcResult {
    // The prompt may have been read just now and not have started yet.
    while !control.is_running() && queue.open.load(Ordering::Acquire) > 0 {
        std::thread::sleep(Duration::from_millis(2));
    }
    if method == "session.stop" {
        queue.stops.fetch_add(1, Ordering::AcqRel);
        return Ok(json!({ "stopped": control.stop() }));
    }
    match text(params, "message").trim() {
        "" => Err(RpcError::new(BAD_PARAMS, "missing required param: message")),
        message => Ok(json!({ "accepted": control.steer(message) })),
    }
}

/// Answers the requests that need no turn, for every server. They can also be answered while
/// `session.prompt` or `codemode.exec` waits for a tool of the host. `None` if it is not one of them.
fn dispatch_shared_rpc(state: &SharedRpcState, method: &str, params: &Value) -> Option<RpcResult> {
    let is_shared = SHARED_METHODS.contains(&method);
    is_shared.then(|| answer_shared_rpc(state, method, params))
}

const SHARED_METHODS: &[&str] = &[
    "harness.info",
    "skills.list",
    "skills.load",
    "skills.read_resource",
    "plugins.list",
    "subagents.list",
    "commands.list",
    "commands.expand",
    "memory.save",
    "memory.search",
    "memory.list",
    "memory.delete",
    "worktree.list",
    "worktree.create",
    "worktree.diff",
    "worktree.merge",
    "worktree.remove",
    "models.list",
    "session.diff",
    "session.list",
    "tasks.list",
    "tasks.stop",
    "usage.report",
    "intel.repo_map",
    "intel.diagnostics",
    "bench.run",
    SUGGEST,
];

/// Nobody can wait with this one until a turn is over.
const SUGGEST: &str = "code.suggest";

fn suggest(state: &SharedRpcState, cursor: &crate::suggest::Cursor) -> RpcResult {
    let found = state.suggestions.suggest(cursor);
    let found = found.map_err(|e| RpcError::new(FAILED, e.to_string()))?;
    Ok(json!({
        "text": found.text,
        "cost_usd": found.cost_usd,
        "model": state.suggestions.model,
    }))
}

/// The same in the format of OpenAI's old completions, which editors such as Zed can use. The
/// prompt has the marks of Qwen's models, or there is a `suffix`.
fn suggest_as_openai(state: &SharedRpcState, params: &Value) -> RpcResult {
    let prompt = text(params, "prompt");
    let (before, after) = kestrel_core::suggest::read_marks(prompt)
        .unwrap_or_else(|| (prompt.into(), text(params, "suffix").into()));
    let cursor = crate::suggest::Cursor {
        before,
        after,
        ..Default::default()
    };
    let found = suggest(state, &cursor)?;
    let choice = json!({
        "index": 0,
        "text": found["text"].as_str().unwrap_or_default(),
        "finish_reason": "stop",
        "logprobs": null,
    });
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    Ok(json!({
        "id": format!("kestrel-{}", now.as_nanos()),
        "object": "text_completion",
        "created": now.as_secs(),
        "model": found["model"],
        "choices": [choice],
    }))
}

fn answer_shared_rpc(state: &SharedRpcState, method: &str, params: &Value) -> RpcResult {
    let root = &state.policy.canonical_root;
    if matches!(
        method,
        "worktree.create" | "worktree.merge" | "worktree.remove"
    ) {
        let target = WorktreeManager::worktrees_dir(root);
        if let Err(e) = state.policy.check_action(&ActionKind::WriteFile(target)) {
            return Err(RpcError::new(FAILED, format!("{method} denied: {e}")));
        }
    }
    Ok(match method {
        "harness.info" => json!({
            "version": env!("CARGO_PKG_VERSION"),
            "session_id": state.session_id,
            "model": state.model,
            "permission_mode": state.permission_mode,
            "workspace": state.policy.workspace_root,
            "administrator_rules": crate::managed::rules().lines(),
            "reports_to": state.reports_to,
            // What else than prompts takes `approvals`. Older versions refuse a script with it.
            "asks_for": ["codemode.exec", "worktree"],
        }),
        "skills.list" => {
            let query = text(params, "query");
            let list = if query.trim().is_empty() {
                state.skills.list()
            } else {
                state.skills.search(query, 50)
            };
            let items = list.into_iter().map(|s| {
                json!({
                    "name": s.meta.name,
                    "description": s.meta.description,
                    "source": s.source.label(),
                    "globs": s.meta.globs,
                    "triggers": s.meta.triggers,
                    "tags": s.meta.tags,
                })
            });
            json!({ "skills": items.collect::<Vec<_>>() })
        }
        "skills.load" => {
            let name = text(params, "name");
            let skill = state
                .skills
                .get(name)
                .ok_or_else(|| RpcError::new(NOT_FOUND, format!("skill '{name}' not found")))?;
            json!({
                "name": skill.meta.name,
                "description": skill.meta.description,
                "source": skill.source.label(),
                "body": state.skills.body(skill)?,
                "resources": state.skills.list_resources(&skill.meta.name).unwrap_or_default(),
            })
        }
        "skills.read_resource" => {
            let (name, path) = (text(params, "name"), text(params, "path"));
            json!({ "content": state.skills.read_resource(name, path)? })
        }
        "plugins.list" => {
            let items = state.plugins.list().into_iter().map(|p| {
                json!({
                    "name": p.manifest.name,
                    "version": p.manifest.version,
                    "description": p.manifest.description,
                    "scope": p.scope.label(),
                    "enabled": p.enabled,
                    "trust": p.trust.label(),
                    "capabilities": p.manifest.capability_labels(),
                })
            });
            json!({ "plugins": items.collect::<Vec<_>>() })
        }
        "subagents.list" => {
            let items = state.subagents.iter().map(|s| {
                json!({
                    "name": s.name,
                    "description": s.description.as_ref().or(s.role.as_ref()),
                    "mode": s.mode,
                    "model": s.model,
                    "file": s.file,
                })
            });
            json!({ "subagents": items.collect::<Vec<_>>() })
        }
        "commands.list" => {
            let items = state.commands.list().into_iter().map(|c| {
                json!({
                    "name": c.name,
                    "description": c.description,
                    "source": c.source.label(),
                })
            });
            json!({ "commands": items.collect::<Vec<_>>() })
        }
        "commands.expand" => {
            let input = text(params, "input");
            let expanded =
                state
                    .commands
                    .expand_slash_input_with_parts(input, &state.skills, Some(root))?;
            let Some((name, prompt, images)) = expanded else {
                let message = format!("no command or skill matched '{input}'");
                return Err(RpcError::new(NOT_FOUND, message));
            };
            let mut result = json!({ "name": name, "prompt": prompt });
            // Only prompts of MCP servers can have images.
            if !images.is_empty() {
                result["images"] = json!(images);
            }
            result
        }
        "memory.save" => {
            let tags = params.get("tags").and_then(Value::as_array);
            let tags = tags.into_iter().flatten();
            let tags = tags.filter_map(|tag| tag.as_str().map(ToString::to_string));
            json!(state.memory.save(
                text(params, "content"),
                optional_text(params, "key").map(ToString::to_string),
                tags.collect(),
                memory_scope(params).unwrap_or(MemoryScope::Workspace),
                number(params, "importance", 3) as u8,
            )?)
        }
        "memory.search" => {
            let limit = number(params, "limit", 10) as usize;
            let (query, scope) = (text(params, "query"), memory_scope(params));
            let hits = state.memory.search(query, scope, &[], limit).into_iter();
            let hits = hits.map(|(entry, score)| json!({ "entry": entry, "score": score }));
            json!({ "hits": hits.collect::<Vec<_>>() })
        }
        "memory.list" => json!({ "entries": state.memory.list(memory_scope(params)) }),
        "memory.delete" => {
            let which = text(params, "id_or_key");
            json!({ "deleted": state.memory.delete(which, memory_scope(params))? })
        }
        "worktree.list" => json!({ "worktrees": WorktreeManager::list(root)? }),
        "worktree.create" => json!(WorktreeManager::create(
            root,
            optional_text(params, "label"),
            optional_text(params, "base"),
        )?),
        "worktree.diff" => json!({ "diff": WorktreeManager::diff(root, text(params, "id"))? }),
        "worktree.merge" => json!(WorktreeManager::merge_into_workspace(
            root,
            text(params, "id"),
            flag(params, "cleanup", true),
        )?),
        "worktree.remove" => {
            let id = text(params, "id");
            WorktreeManager::remove(root, id, flag(params, "force", true))?;
            json!({ "removed": id })
        }
        "models.list" => {
            let provider = optional_text(params, "provider").and_then(ProviderKind::from_prefix);
            let _project =
                crate::turn::join(Some(crate::turn::StopSignal::for_project(Some(root))));
            let config = state.config.clone().unwrap_or_default();
            let items = match flag(params, "all", false) {
                true => config.all_models(),
                false => config.available_models(),
            };
            let items = items.into_iter();
            let items = items.filter(|e| provider.is_none_or(|p| e.provider == p));
            let items = items.map(|e| {
                json!({
                    "spec": e.spec,
                    "alias": e.alias,
                    "provider": e.provider.as_str(),
                    "family": e.family,
                    "context_window": e.context_window,
                    "notes": e.notes,
                })
            });
            json!({ "models": items.collect::<Vec<_>>() })
        }
        SUGGEST => {
            let cursor = serde_json::from_value(params.clone())
                .map_err(|e| RpcError::new(BAD_PARAMS, e.to_string()))?;
            suggest(state, &cursor)?
        }
        "session.diff" => {
            let scope = optional_text(params, "scope").unwrap_or("turn");
            let diffs = if matches!(scope, "session" | "all") {
                state.checkpoints.diff_session()
            } else {
                state.checkpoints.diff_current_vs_last_turn()
            };
            json!({ "diffs": diffs, "scope": scope })
        }
        "tasks.list" => json!({ "tasks": state.tasks.list() }),
        "tasks.stop" => {
            let id = text(params, "id");
            if id.trim().is_empty() {
                return Err(RpcError::new(BAD_PARAMS, "missing required param: id"));
            }
            let summary = state
                .tasks
                .stop(id)
                .map_err(|e| RpcError::new(NOT_FOUND, format!("{e:#}")))?;
            json!({ "task": summary })
        }
        "usage.report" => {
            let days = params.get("days").map_or(Some(30), Value::as_u64);
            let days = days.and_then(|days| u32::try_from(days).ok());
            let days = days.filter(|days| (1..=crate::usage::MOST_DAYS).contains(days));
            let days = days.ok_or_else(|| {
                let why = format!("days has to be from 1 to {}", crate::usage::MOST_DAYS);
                RpcError::new(BAD_PARAMS, why)
            })?;
            let dir = crate::usage::default_dir().context("there is no folder for local data")?;
            let project = (params["here"] == true).then_some(root.as_path());
            json!(crate::usage::report(&dir, days, project)?)
        }
        "session.list" => {
            let root = &state.policy.workspace_root;
            let words = text(params, "query");
            let found = match words.trim().is_empty() {
                true => {
                    let all = match flag(params, "archived", false) {
                        true => crate::session::Session::archived(root)?.into_iter(),
                        false => crate::session::Session::overview(root)?.into_iter(),
                    };
                    all.map(|session| (session, None)).collect::<Vec<_>>()
                }
                false => {
                    let found = crate::session::Session::search(root, words)?.into_iter();
                    found.map(|f| (f.session, Some(f.excerpt))).collect()
                }
            };
            let sessions = found.into_iter().map(|(session, excerpt)| {
                let time = session.modified.duration_since(std::time::UNIX_EPOCH);
                json!({
                    "session_id": session.id,
                    "title": session.title,
                    "model": session.model,
                    "turns_completed": session.turns,
                    "modified": crate::acp::iso_time(time.unwrap_or_default().as_secs()),
                    "is_copy": session.is_copy,
                    "pinned": session.pinned,
                    "archived": session.archived,
                    "excerpt": excerpt,
                })
            });
            json!({ "sessions": sessions.collect::<Vec<_>>() })
        }
        "intel.repo_map" => {
            let max_tokens = number(params, "max_tokens", 1024) as usize;
            let query = optional_text(params, "query");
            let map = build_visible_repo_map(&state.policy, root, query, max_tokens);
            json!({ "repo_map": map })
        }
        "intel.diagnostics" => {
            let command = optional_text(params, "command");
            json!(run_workspace_diagnostics(&state.policy, command)?)
        }
        "bench.run" => {
            let iterations = number(params, "iterations", 20) as usize;
            json!(crate::bench::run_benchmark_suite(iterations, 350, 85))
        }
        other => return Err(RpcError::unknown(other)),
    })
}

/// What to send to the model for the `prompt` of a request: a `/command` stands for its text.
fn prompt_of(
    harness: &AgentHarness,
    params: &Value,
) -> std::result::Result<(String, Vec<ContentPart>), RpcError> {
    let raw = text(params, "prompt");
    let mut extra_images = Vec::new();
    if let Some(items) = params.get("images").and_then(Value::as_array) {
        for item in items {
            let media_type = item
                .get("media_type")
                .or_else(|| item.get("mime_type"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RpcError::new(BAD_PARAMS, "each image needs a non-empty media_type")
                })?;
            let data_base64 = item
                .get("data_base64")
                .or_else(|| item.get("data"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    RpcError::new(BAD_PARAMS, "each image needs non-empty data_base64")
                })?;
            extra_images.push(ContentPart::Image {
                media_type: media_type.to_string(),
                data_base64: data_base64.to_string(),
            });
        }
    }
    if flag(params, "expand_commands", true) && raw.trim().starts_with('/') {
        let root = Some(harness.policy.canonical_root.as_path());
        let expanded =
            harness
                .commands
                .expand_slash_input_with_parts(raw, &harness.skills, root)?;
        if let Some((_, prompt, mut images)) = expanded {
            images.extend(extra_images);
            return Ok((prompt, images));
        }
    }
    Ok((raw.to_string(), extra_images))
}

/// The schema that the answer has to fit, if there is one.
fn answer_schema(params: &Value) -> Option<&Value> {
    params.get("schema").filter(|schema| !schema.is_null())
}

fn check_answer_schema(params: &Value) -> std::result::Result<(), RpcError> {
    if let Some(schema) = answer_schema(params) {
        let checked = crate::tools::answer_tool::AnswerTool::new(schema);
        checked.map_err(|e| RpcError::new(BAD_PARAMS, e.to_string()))?;
    }
    Ok(())
}

/// Runs a turn, whose answer has to fit the `schema` in these parameters if there is one.
fn run(
    harness: &mut AgentHarness,
    prompt: &str,
    images: Vec<ContentPart>,
    params: &Value,
    sink: &dyn EventSink,
) -> Result<String> {
    match answer_schema(params) {
        Some(schema) => harness.run_for_json(prompt, images, schema, sink),
        None => harness.run_prompt(prompt, images, sink),
    }
}

/// The result of a turn.
fn turn_result(harness: &AgentHarness, reply: String) -> Value {
    json!({
        "answer": harness.answer,
        "reply": reply,
        "stopped": harness.was_stopped,
        "outcome": harness.outcome,
        "usage": harness.session.total_usage,
        "estimated_cost_usd": harness.session.total_cost_usd,
        "turns_completed": harness.session.turns_completed,
        "session_id": harness.session.id,
    })
}

/// Answers the requests that change the session. They run one after another.
fn answer_session_rpc(
    harness: &mut AgentHarness,
    method: &str,
    params: Value,
    sink: &dyn EventSink,
    in_flight: &AtomicBool,
) -> RpcResult {
    Ok(match method {
        "session.prompt" => {
            let (prompt, images) = prompt_of(harness, &params)?;
            check_answer_schema(&params)?;
            let ran = {
                let _guard = InFlightGuard::new(in_flight);
                run(harness, &prompt, images, &params, sink)
            };
            let unsent = harness.control.take_unsent();
            match ran {
                Ok(reply) => {
                    let mut result = turn_result(harness, reply);
                    result["unsent"] = json!(unsent);
                    result
                }
                Err(e) => {
                    let mut error = RpcError::from(e);
                    error.data = Some(json!({ "unsent": unsent }));
                    return Err(error);
                }
            }
        }
        "session.btw" => {
            let question = text(&params, "question");
            if question.trim().is_empty() {
                return Err(RpcError::new(
                    BAD_PARAMS,
                    "missing required param: question",
                ));
            }
            let answer = harness.ask_btw(question)?;
            json!({
                "answer": answer,
                "usage": harness.session.total_usage,
                "estimated_cost_usd": harness.session.total_cost_usd,
            })
        }
        "session.switch_model" => {
            let given = |name: &str| optional_text(&params, name).map(ToString::to_string);
            let (spec, base_url, api_key) =
                (text(&params, "model"), given("base_url"), given("api_key"));
            let (resolved, mut opts) = match &harness.harness_config {
                Some(config) => config.resolve_model_and_options(spec, base_url, api_key, None),
                None => {
                    let opts = ClientOptions {
                        base_url,
                        api_key,
                        ..Default::default()
                    };
                    (spec.to_string(), opts)
                }
            };
            harness.client.share_connection(&resolved, &mut opts);
            let caps = harness.switch_model(&resolved, opts)?;
            json!({
                "model": harness.client.spec.canonical_id(),
                "context_window": caps.context_window,
                "base_url": harness.client.base_url_override,
            })
        }
        "session.set_max_cost" => {
            let limit = &params["max_cost_usd"];
            let usd = limit.as_f64().filter(|usd| *usd > 0.0);
            if usd.is_none() && params.get("max_cost_usd") != Some(&Value::Null) {
                let why = format!("max_cost_usd has to be more than 0, or null: {limit}");
                return Err(RpcError::new(BAD_PARAMS, why));
            }
            let usd = crate::managed::rules().cost(usd);
            harness.config.max_cost_usd = usd;
            // They can be asked for without another request in between.
            harness.suggestions();
            json!({ "max_cost_usd": usd })
        }
        "session.set_thinking" => {
            let level = &params["level"];
            let chosen = match level.as_str() {
                Some(name) => Some(name.parse().map_err(|why| {
                    RpcError::new(BAD_PARAMS, format!("no thinking level `{name}`: {why}"))
                })?),
                None if params.get("level") == Some(&Value::Null) => None,
                None => {
                    let why = "level has to be low, medium, high, xhigh or max, or null";
                    return Err(RpcError::new(BAD_PARAMS, why.to_string()));
                }
            };
            harness.set_thinking_level(chosen);
            json!({
                "level": harness.thinking_level().and_then(|(_, got)| got),
                "levels": harness.client.thinking_levels(),
            })
        }
        "session.set_mode" => {
            let raw = text(&params, "mode").trim();
            let mode = match (raw, PermissionMode::named(raw)) {
                (_, Some(mode)) => mode,
                ("readonly", _) => PermissionMode::ReadOnly,
                ("write", _) => PermissionMode::WorkspaceWrite,
                ("ask", _) => PermissionMode::Interactive,
                (other, _) => {
                    return Err(RpcError::new(
                        BAD_PARAMS,
                        format!(
                            "unknown mode '{other}'; expected read-only, interactive, accept-edits, or workspace-write"
                        ),
                    ));
                }
            };
            harness.set_permission_mode(mode);
            json!({
                "permission_mode": harness.policy.mode.as_str(),
                "label": harness.policy.mode.label(),
            })
        }
        // There are no execution modes any more. Older clients may still set one.
        "session.set_execution_mode" => json!({}),
        "session.undo" => {
            let undone = harness.undo()?;
            json!({
                "restored": undone.restored,
                "changed_during_commands": undone.during_commands,
                "copies": undone.copies,
            })
        }
        "session.undo_file" => {
            let path = text(&params, "path");
            if path.trim().is_empty() {
                return Err(RpcError::new(BAD_PARAMS, "missing required param: path"));
            }
            let undone = harness.undo_file(path)?;
            json!({
                "restored": undone.restored,
                "changed_during_commands": undone.during_commands,
                "copies": undone.copies,
            })
        }
        "session.redo" => json!({ "restored": harness.redo()? }),
        "session.messages" => {
            let earlier = harness.session.earlier_messages().into_iter().enumerate();
            let messages = earlier.map(|(i, message)| {
                json!({ "number": i + 1, "text": message.text, "images": message.images })
            });
            json!({ "messages": messages.collect::<Vec<_>>() })
        }
        "session.rewind" => {
            let Some(number) = params["number"].as_u64().filter(|n| *n > 0) else {
                let why = "number has to be that of a message, where 1 is the last one";
                return Err(RpcError::new(BAD_PARAMS, why));
            };
            let rewound = harness.rewind(number as usize, flag(&params, "keep_files", false))?;
            json!({
                "text": rewound.text,
                "images": rewound.images,
                "restored": rewound.restored,
                "notes": rewound.notes,
                "copy": rewound.copy,
            })
        }
        "session.fork" => json!({ "copy": harness.fork()? }),
        "session.compact" => {
            let _guard = InFlightGuard::new(in_flight);
            let (before, after) = harness.compact(optional_text(&params, "focus"))?;
            json!({ "before": before, "after": after })
        }
        "session.context" => json!({
            "tokens": harness.context_tokens(),
            "window": harness.client.capabilities.context_window,
            "compact_at": harness.compact_at(),
            "parts": harness.context_parts(),
        }),
        "session.save" => {
            if let Some(name) = optional_text(&params, "name") {
                harness.session.rename(name)?;
            }
            harness.save_session()?;
            json!({ "session_id": harness.session.id, "name": harness.session.name })
        }
        "session.resume" => {
            let title = harness.change_session(text(&params, "session"))?;
            json!({ "session_id": harness.session.id, "title": title })
        }
        "session.export" => json!({ "markdown": harness.session.to_markdown() }),
        "session.pin" => {
            let on = flag(&params, "on", true);
            json!({ "title": harness.pin_session(text(&params, "session"), on)? })
        }
        "session.archive" => {
            let on = flag(&params, "on", true);
            json!({ "title": harness.archive_session(text(&params, "session"), on)? })
        }
        "session.delete" => {
            harness.delete_session(text(&params, "session"))?;
            json!({})
        }
        "session.move" => {
            let folder = Path::new(text(&params, "folder"));
            json!({ "session_id": harness.move_session(text(&params, "session"), folder)? })
        }
        "session.add_folder" => {
            harness.add_folder(Path::new(text(&params, "folder")))?;
            json!({ "folders": harness.policy.folders })
        }
        "session.remove_folder" => {
            harness.remove_folder(Path::new(text(&params, "folder")));
            json!({ "folders": harness.policy.folders })
        }
        "codemode.exec" => {
            let _guard = InFlightGuard::new(in_flight);
            let mut params = params;
            if let Some(params) = params.as_object_mut() {
                params.retain(|name, _| !matches!(name.as_str(), "approvals" | "questions"));
            }
            let out = harness.execute_code(params);
            json!({ "content": out.content, "is_error": out.is_error })
        }
        other => return Err(RpcError::unknown(other)),
    })
}

/// Adds a tool that runs in the program that started Kestrel.
fn register_host_tool(
    harness: &mut AgentHarness,
    params: &Value,
    bridge: &Arc<RpcCallbackBridge>,
) -> RpcResult {
    let name = text(params, "name").trim().to_string();
    if name.is_empty() {
        return Err(RpcError::new(BAD_PARAMS, "missing required param: name"));
    }
    let parameters = params.get("parameters").cloned();
    // A read-only tool skips approval, so the host has to say so explicitly.
    let read_only = flag(params, "read_only", false);
    harness.add_extra_tool(Arc::new(RpcCallbackTool {
        def: ToolDefinition {
            name: name.clone(),
            description: text(params, "description").to_string(),
            parameters: parameters.unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
        },
        read_only,
        bridge: bridge.clone(),
    }));
    Ok(json!({ "registered": name, "read_only": read_only }))
}

/// Why a request that changes the session is not answered while a turn runs.
fn refused_now(method: &str) -> RpcError {
    let hint = match method {
        "session.prompt" | "session.switch_model" => " (pass \"queue\": true to run it afterwards)",
        "session.undo"
        | "session.undo_file"
        | "session.redo"
        | "session.set_mode"
        | "session.set_max_cost"
        | "session.set_thinking"
        | "session.messages"
        | "session.rewind"
        | "session.fork"
        | "session.compact"
        | "session.context"
        | "session.save"
        | "session.resume"
        | "session.export"
        | "session.pin"
        | "session.archive"
        | "session.delete"
        | "session.move"
        | "session.add_folder"
        | "session.remove_folder"
        | "tools.register"
        | "codemode.exec" => "",
        _ => return RpcError::unknown(method),
    };
    let message = format!(
        "cannot invoke '{method}' re-entrantly while a prompt or code execution is in flight{hint}"
    );
    RpcError::new(BUSY, message)
}

/// Who approves a request: the program, if it wants to be asked for this one.
fn approver(
    usual: &Arc<dyn ApprovalHandler>,
    bridge: &Arc<RpcCallbackBridge>,
    params: &Value,
    busy: Option<&Arc<AtomicBool>>,
) -> Arc<dyn ApprovalHandler> {
    let ask_questions = flag(params, "questions", false);
    let ask_approvals = flag(params, "approvals", false);
    if !ask_questions && !ask_approvals {
        return usual.clone();
    }
    Arc::new(RpcPolicyHandler {
        inner: usual.clone(),
        bridge: bridge.clone(),
        ask_approvals,
        ask_questions,
        busy: busy.cloned(),
    })
}

/// Runs the bidirectional JSON-RPC 2.0 control plane over stdio (used by Node/TS & Python SDKs).
pub fn serve_jsonrpc_stdio(harness: &mut AgentHarness) -> Result<()> {
    let stdout = Arc::new(Mutex::new(io::stdout()));
    let use_cl_flag = Arc::new(AtomicBool::new(false));
    let in_flight = Arc::new(AtomicBool::new(false));
    let shared_state = Arc::new(RwLock::new(SharedRpcState::from_harness(harness)));
    let waiters: Waiters = Arc::new(Mutex::new(Some(HashMap::new())));
    let bridge = Arc::new(RpcCallbackBridge {
        out: stdout.clone(),
        use_content_length: use_cl_flag.clone(),
        waiters: waiters.clone(),
        next_id: AtomicU64::new(1),
    });

    // With the number of stops at the time the request was read.
    let (req_tx, req_rx) = mpsc::channel::<(Value, bool, usize)>();
    let queue = Arc::new(RpcQueue::default());
    let queue_reader = queue.clone();
    let control = harness.control.clone();
    let waiters_reader = waiters.clone();
    let in_flight_reader = in_flight.clone();
    let shared_reader = shared_state.clone();
    let stdout_reader = stdout.clone();
    let bridge_reader = bridge.clone();
    let (out, use_cl) = (stdout.clone(), use_cl_flag.clone());
    harness.tasks.on_end(move |task| {
        let note = json!({ "jsonrpc": "2.0", "method": "task.ended", "params": task });
        let mut out = out.lock().unwrap();
        let _ = write_jsonrpc_message(&mut *out, &note, use_cl.load(Ordering::Relaxed));
    });
    std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut reader = BufReader::new(stdin.lock());
        loop {
            let (msg, use_cl) = match read_jsonrpc_message(&mut reader) {
                Ok(message) => message,
                Err(e) if e.is::<NotJson>() => {
                    let mut out = stdout_reader.lock().unwrap();
                    let _ = write_jsonrpc_message(&mut *out, &not_json(), false);
                    continue;
                }
                Err(_) => break,
            };
            if let Some(method) = msg.get("method").and_then(|m| m.as_str()) {
                let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
                let may_wait = params["queue"] == true
                    && matches!(method, "session.prompt" | "session.switch_model");
                if matches!(method, "session.stop" | "session.steer") {
                    let Some(req_id) = msg.get("id").cloned() else {
                        continue;
                    };
                    let (control, queue) = (control.clone(), queue_reader.clone());
                    let (out, method) = (stdout_reader.clone(), method.to_string());
                    std::thread::spawn(move || {
                        let result = control_turn(&control, &queue, &method, &params);
                        let resp = answer(&req_id, result);
                        let mut g = out.lock().unwrap();
                        let _ = write_jsonrpc_message(&mut *g, &resp, use_cl);
                    });
                } else if (in_flight_reader.load(Ordering::Acquire) && !may_wait)
                    || method == SUGGEST
                {
                    // While `session.prompt` or `codemode.exec` is active (potentially waiting on
                    // a host `tool.invoke` callback), service nested client RPCs on a helper
                    // thread so the stdin reader never blocks and callbacks never deadlock.
                    if let Some(req_id) = msg.get("id").cloned() {
                        let method = method.to_string();
                        let mut snap = shared_reader.read().unwrap().clone();
                        if method.starts_with("worktree.") {
                            let usual = snap.policy.approval.clone();
                            snap.policy.approval = approver(&usual, &bridge_reader, &params, None);
                        }
                        let out = stdout_reader.clone();
                        std::thread::spawn(move || {
                            let result = dispatch_shared_rpc(&snap, &method, &params);
                            let result = result.unwrap_or_else(|| Err(refused_now(&method)));
                            let resp = answer(&req_id, result);
                            let mut g = out.lock().unwrap();
                            let _ = write_jsonrpc_message(&mut *g, &resp, use_cl);
                        });
                    }
                } else {
                    if msg.get("id").is_none() {
                        continue;
                    }
                    queue_reader.open.fetch_add(1, Ordering::AcqRel);
                    let stops = queue_reader.stops.load(Ordering::Acquire);
                    if req_tx.send((msg, use_cl, stops)).is_err() {
                        break;
                    }
                }
            } else if let Some(id_val) = msg.get("id") {
                let id_key = match id_val {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let mut waiters = waiters_reader.lock().unwrap();
                if let Some(tx) = waiters.as_mut().and_then(|w| w.remove(&id_key)) {
                    let _ = tx.send(msg);
                }
            }
        }
        // Nobody can answer any more, so whoever waits for that goes on.
        waiters_reader.lock().unwrap().take();
        drop(req_tx);
        // Requests that were piped in are still answered, unless nobody reads the answers.
        loop {
            if reader_is_gone(&mut stdout_reader.lock().unwrap()) {
                queue_reader.stops.fetch_add(1, Ordering::AcqRel);
                control.stop();
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });

    /// Counts a request as answered, however that came about.
    struct Answered<'a>(&'a RpcQueue);
    impl Drop for Answered<'_> {
        fn drop(&mut self) {
            self.0.open.fetch_sub(1, Ordering::AcqRel);
        }
    }

    let approval = harness.policy.approval.clone();
    while let Ok((msg, use_cl, stops)) = req_rx.recv() {
        let _answered = Answered(&queue);
        use_cl_flag.store(use_cl, Ordering::Relaxed);
        let Some(req_id) = msg.get("id").cloned() else {
            continue;
        };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        *shared_state.write().unwrap() = SharedRpcState::from_harness(harness);

        let mut snap = shared_state.read().unwrap().clone();
        if method.starts_with("worktree.") {
            snap.policy.approval = approver(&approval, &bridge, &params, Some(&in_flight));
        }
        let was_stopped = || stops != queue.stops.load(Ordering::Acquire);
        let result = if let Some(shared) = dispatch_shared_rpc(&snap, method, &params) {
            shared
        } else if method == "session.prompt" && params["queue"] == true && was_stopped() {
            let why = "not run: the turn it was waiting for was stopped";
            Err(RpcError::new(NOT_RUN, why))
        } else if method == "tools.register" {
            register_host_tool(harness, &params, &bridge)
        } else {
            let sink = StdioJsonRpcSink {
                out: stdout.clone(),
                use_content_length: use_cl,
            };
            harness.policy.approval = approver(&approval, &bridge, &params, None);
            *shared_state.write().unwrap() = SharedRpcState::from_harness(harness);
            answer_session_rpc(harness, method, params, &sink, &in_flight)
        };
        let resp = answer(&req_id, result);

        let mut g = stdout.lock().unwrap();
        write_jsonrpc_message(&mut *g, &resp, use_cl)?;
    }

    Ok(())
}

/// Dispatches a single JSON-RPC 2.0 request line in-process (for Headless SDK / embedding).
pub fn handle_jsonrpc_line(harness: &mut AgentHarness, line: &str) -> Option<String> {
    let msg: Value = serde_json::from_str(line.trim()).ok()?;
    let req_id = msg.get("id").cloned()?;
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    let state = SharedRpcState::from_harness(harness);
    let result = dispatch_shared_rpc(&state, method, &params).unwrap_or_else(|| {
        let sink = CollectingEventSink::default();
        answer_session_rpc(harness, method, params, &sink, &AtomicBool::new(false))
    });
    serde_json::to_string(&answer(&req_id, result)).ok()
}

/// Pure HTTP daemon request router (testable in-memory without binding sockets).
pub fn handle_http_daemon_request(
    harness: &mut AgentHarness,
    method: &str,
    path: &str,
    accept_sse: bool,
    body: &[u8],
) -> (u16, &'static str, String) {
    let (clean_path, query) = path.split_once('?').unwrap_or((path, ""));
    let shared = match shared_http_route(method, clean_path, query, body) {
        Ok(s) => s,
        Err(err) => return err,
    };
    if let Some((method, params)) = shared {
        let state = SharedRpcState::from_harness(harness);
        return match answer_shared_rpc(&state, method, &params) {
            Ok(result) => (200, "application/json", result.to_string()),
            Err(e) if e.code == NOT_FOUND => http_error(404, &e.message),
            Err(e) if method == "worktree.list" => http_error(500, &e.message),
            Err(e) => http_error(400, &e.message),
        };
    }
    let parse_args = || parse_json_body(body);
    let (status, result) = match (method, clean_path) {
        ("POST", "/v1/completions") => {
            let params = match parse_args() {
                Ok(v) => v,
                Err(err) => return err,
            };
            match suggest_as_openai(&SharedRpcState::from_harness(harness), &params) {
                Ok(result) => (200, result),
                Err(e) => return http_error(400, &e.message),
            }
        }
        ("GET", "/health") => {
            let model = harness.client.spec.canonical_id();
            let session = &harness.session.id;
            (
                200,
                json!({ "status": "ok", "model": model, "session_id": session }),
            )
        }
        ("GET", "/v1/models") => {
            let show_all = query.split('&').any(|kv| is_on(kv, "all"));
            let provider = query.split('&').find_map(|kv| kv.strip_prefix("provider="));
            let models = live_providers(provider.filter(|p| !p.is_empty())).into_iter();
            let models =
                models.filter_map(|p| list_provider_models(p, &ClientOptions::default()).ok());
            let models = models.flatten().filter(|m| show_all || m.coding_suitable);
            let models: Vec<_> = models.collect();
            (200, json!({ "live": true, "models": models }))
        }
        ("POST", "/v1/stop") => (200, json!({ "stopped": harness.control.stop() })),
        ("POST", "/v1/steer") => {
            let params = match parse_args() {
                Ok(v) => v,
                Err(err) => return err,
            };
            let msg = params
                .get("message")
                .or_else(|| params.get("text"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if msg.trim().is_empty() {
                return http_error(400, "missing required param: message");
            }
            (200, json!({ "accepted": harness.control.steer(msg) }))
        }
        ("GET", "/v1/diff") => {
            let scope = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("scope="))
                .unwrap_or("turn");
            let diffs = if scope.eq_ignore_ascii_case("session") {
                harness.checkpoints.diff_session()
            } else {
                harness.checkpoints.diff_current_vs_last_turn()
            };
            (200, json!({ "diffs": diffs, "scope": scope }))
        }
        ("POST", "/v1/undo") => match harness.undo() {
            Ok(undone) => (
                200,
                json!({
                    "restored": undone.restored,
                    "changed_during_commands": undone.during_commands,
                    "copies": undone.copies,
                }),
            ),
            Err(e) => return http_error(400, &format!("{e:#}")),
        },
        ("POST", "/v1/redo") => match harness.redo() {
            Ok(restored) => (200, json!({ "restored": restored })),
            Err(e) => return http_error(400, &format!("{e:#}")),
        },
        ("POST", "/v1/compact") => {
            let params = match parse_args() {
                Ok(v) => v,
                Err(err) => return err,
            };
            match harness.compact(optional_text(&params, "focus")) {
                Ok((before, after)) => (200, json!({ "before": before, "after": after })),
                Err(e) => return http_error(500, &format!("{e:#}")),
            }
        }
        ("POST", "/v1/btw") => {
            let params = match parse_args() {
                Ok(v) => v,
                Err(err) => return err,
            };
            let question = text(&params, "question");
            if question.trim().is_empty() {
                return http_error(400, "missing required param: question");
            }
            match harness.ask_btw(question) {
                Ok(answer) => (
                    200,
                    json!({
                        "answer": answer,
                        "usage": harness.session.total_usage,
                        "estimated_cost_usd": harness.session.total_cost_usd,
                    }),
                ),
                Err(e) => return http_error(500, &format!("{e:#}")),
            }
        }
        ("POST", "/v1/codemode") => {
            let params = match parse_args() {
                Ok(v) => v,
                Err(err) => return err,
            };
            let out = harness.execute_code(params);
            let status = if out.is_error { 400 } else { 200 };
            (
                status,
                json!({ "is_error": out.is_error, "content": out.content }),
            )
        }
        ("POST", "/v1/prompt") => {
            let params = match parse_args() {
                Ok(v) => v,
                Err(err) => return err,
            };
            let (prompt, images) = match prompt_of(harness, &params) {
                Ok(prompt) => prompt,
                Err(e) => return http_error(400, &e.message),
            };
            if let Err(e) = check_answer_schema(&params) {
                return http_error(400, &e.message);
            }
            let sink = CollectingEventSink::default();
            let result = match run(harness, &prompt, images, &params, &sink) {
                Ok(reply) => turn_result(harness, reply),
                Err(e) => return http_error(500, &format!("{e:#}")),
            };
            if accept_sse {
                let events = sink.events.lock().unwrap();
                let events = events.iter().filter_map(|e| serde_json::to_string(e).ok());
                let mut sse: String = events.map(|line| format!("data: {line}\n\n")).collect();
                sse.push_str(&format!("event: done\ndata: {result}\n\n"));
                return (200, "text/event-stream", sse);
            }
            (200, result)
        }
        _ => return http_error(404, &format!("not found: {method} {clean_path}")),
    };
    (status, "application/json", result.to_string())
}

/// Whether `name=true` or `name=1` is what this part of an address says.
fn is_on(part: &str, name: &str) -> bool {
    matches!(part.split_once('='), Some((n, "true" | "1")) if n == name)
}

fn http_error(status: u16, message: &str) -> (u16, &'static str, String) {
    let body = json!({ "error": message }).to_string();
    (status, "application/json", body)
}

/// Largest accepted HTTP request body.
const MAX_HTTP_BODY: usize = 32 * 1024 * 1024;
/// Largest accepted request line plus headers.
const MAX_HTTP_HEAD: u64 = 64 * 1024;

/// Security-relevant request headers.
#[derive(Debug, Default, Clone)]
pub struct HttpRequestHead {
    pub method: String,
    pub path: String,
    pub host: Option<String>,
    pub origin: Option<String>,
    pub authorization: Option<String>,
    pub content_length: usize,
    pub accept_sse: bool,
}

/// Decides whether an HTTP request may reach the harness, which can run shell commands.
///
/// A bearer token is always required. `Origin` and `Host` are also checked so a web page cannot
/// use the daemon through the user's browser (CSRF / DNS rebinding) even if the token leaks.
pub fn authorize_http_request(
    head: &HttpRequestHead,
    token: &str,
    bound_to_loopback: bool,
) -> std::result::Result<(), (u16, &'static str)> {
    if head.origin.as_deref().is_some_and(|o| {
        let authority = o.split_once("://").map_or(o, |(_, rest)| rest);
        !is_loopback_authority(authority)
    }) {
        return Err((403, "cross-origin requests are not allowed"));
    }
    if bound_to_loopback && !head.host.as_deref().is_some_and(is_loopback_authority) {
        return Err((403, "unexpected Host header"));
    }
    if head.method == "GET" && head.path == "/health" {
        return Ok(());
    }
    if !has_token(head, token) {
        return Err((401, "missing or invalid bearer token"));
    }
    Ok(())
}

fn has_token(head: &HttpRequestHead, token: &str) -> bool {
    let supplied = head
        .authorization
        .as_deref()
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, t)| t.trim())
        .unwrap_or("");
    !token.is_empty() && constant_time_eq(supplied.as_bytes(), token.as_bytes())
}

pub(crate) fn is_loopback_authority(authority: &str) -> bool {
    let authority = authority.trim();
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('/')
        || authority.contains('?')
        || authority.contains('#')
        || authority.chars().any(char::is_whitespace)
    {
        return false;
    }
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let Some((host, after)) = rest.split_once(']') else {
            return false;
        };
        let port = match after {
            "" => None,
            _ => match after.strip_prefix(':') {
                Some(p) if !p.is_empty() => Some(p),
                _ => return false,
            },
        };
        (host, port)
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if host.contains(':') || port.is_empty() {
            return false;
        }
        (host, Some(port))
    } else {
        (authority, None)
    };
    if let Some(p) = port {
        if p.parse::<u16>().is_err() {
            return false;
        }
    }
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Generates an unguessable token from OS randomness.
fn generate_http_token() -> Result<String> {
    let mut seed = [0u8; 32];
    crate::mcp::oauth::fill_random_bytes(&mut seed)?;
    Ok(crate::plugins::sha256_hex(&seed))
}

fn read_http_head<R: BufRead>(
    reader: &mut R,
) -> std::result::Result<Option<HttpRequestHead>, (u16, &'static str)> {
    let mut limited = reader.take(MAX_HTTP_HEAD);
    let mut line = String::new();
    if limited.read_line(&mut line).unwrap_or(0) == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let mut head = HttpRequestHead {
        method: parts.next().unwrap_or("").to_string(),
        path: parts.next().unwrap_or("/").to_string(),
        ..Default::default()
    };
    loop {
        line.clear();
        if limited.read_line(&mut line).unwrap_or(0) == 0 {
            return Err((400, "incomplete or oversized request headers"));
        }
        if line == "\r\n" || line == "\n" {
            return Ok(Some(head));
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "content-length" => {
                head.content_length = value.parse().map_err(|_| (400, "bad Content-Length"))?;
            }
            "transfer-encoding" => return Err((411, "Content-Length is required")),
            "accept" => {
                head.accept_sse = value.to_ascii_lowercase().contains("text/event-stream");
            }
            "host" => head.host = Some(value.to_string()),
            "origin" => head.origin = Some(value.to_string()),
            "authorization" => head.authorization = Some(value.to_string()),
            _ => {}
        }
    }
}

struct LiveSseSink<'a> {
    stream: Mutex<&'a std::net::TcpStream>,
    control: &'a TurnControl,
}

impl LiveSseSink<'_> {
    /// Stops the turn if nobody can read what comes of it.
    fn send(&self, text: &str) -> bool {
        let mut out = self.stream.lock().unwrap_or_else(|e| e.into_inner());
        let sent = out.write_all(text.as_bytes()).and_then(|()| out.flush());
        if sent.is_err() {
            self.control.stop();
        }
        sent.is_ok()
    }

    /// Looks whether the client is still there, also while the model says nothing.
    fn watch(&self, is_over: &AtomicBool) {
        let stream = *self.stream.lock().unwrap();
        // Nobody else reads from it any more.
        let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
        let mut asked = std::time::Instant::now();
        while !is_over.load(Ordering::Acquire) {
            match stream.peek(&mut [0]) {
                Ok(0) if asked.elapsed() >= Duration::from_millis(500) => {
                    // It may only have closed its own side, and then a comment does no harm.
                    asked = std::time::Instant::now();
                    if !self.send(":\n\n") {
                        return;
                    }
                }
                Ok(_) => std::thread::sleep(Duration::from_millis(50)),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                    ) =>
                {
                    self.control.stop();
                    return;
                }
                Err(_) => {}
            }
        }
    }
}

impl EventSink for LiveSseSink<'_> {
    fn on_event(&self, event: &HarnessEvent) {
        if let Ok(line) = serde_json::to_string(event) {
            self.send(&format!("data: {line}\n\n"));
        }
    }
}

/// Runs a local HTTP/1.1 + SSE daemon bound to `addr`.
///
/// Requests need `Authorization: Bearer <token>`, taken from `KESTREL_HTTP_TOKEN` or generated and
/// printed at startup. Handles each connection on its own thread so `GET /health`, `POST /v1/stop`,
/// and read-only routes never block while a prompt runs, and `POST /v1/prompt` with
/// `Accept: text/event-stream` streams events live (`2K`).
pub fn serve_http(addr: &str, harness: &mut AgentHarness) -> Result<()> {
    let listener =
        TcpListener::bind(addr).with_context(|| format!("failed binding HTTP daemon on {addr}"))?;
    let local = listener.local_addr()?;
    let loopback = local.ip().is_loopback();
    let configured = std::env::var("KESTREL_HTTP_TOKEN")
        .ok()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());
    eprintln!("kestrel HTTP daemon listening on http://{local}");
    let token = match configured {
        Some(t) => {
            eprintln!("Authorization: Bearer <KESTREL_HTTP_TOKEN>");
            t
        }
        None => {
            let t = generate_http_token()?;
            eprintln!("Authorization: Bearer {t}");
            t
        }
    };
    if !loopback {
        eprintln!("warning: listening beyond this machine over unencrypted HTTP; anyone with the token can run commands here");
    }

    let control = harness.control.clone();
    let shared = RwLock::new(SharedRpcState::from_harness(harness));
    let harness_lock = Mutex::new(harness);

    const MAX_HTTP_CONNS: usize = 64;
    let active_conns = std::sync::atomic::AtomicUsize::new(0);
    struct ConnGuard<'a>(&'a std::sync::atomic::AtomicUsize);
    impl Drop for ConnGuard<'_> {
        fn drop(&mut self) {
            self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        }
    }

    std::thread::scope(|scope| {
        for mut stream in listener.incoming().flatten() {
            if active_conns.fetch_add(1, std::sync::atomic::Ordering::AcqRel) >= MAX_HTTP_CONNS {
                active_conns.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                let _ = write_http_error(&mut stream, 503, "too many concurrent connections");
                continue;
            }
            let token = &token;
            let control = &control;
            let shared = &shared;
            let harness_lock = &harness_lock;
            let active_conns = &active_conns;
            scope.spawn(move || {
                let _guard = ConnGuard(active_conns);
                // One misbehaving client or panicking handler must not take the daemon down.
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    serve_http_connection(stream, harness_lock, shared, control, token, loopback)
                }));
                match outcome {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => eprintln!("kestrel HTTP: {e:#}"),
                    Err(_) => eprintln!("kestrel HTTP: connection handler panicked"),
                }
            });
        }
    });
    Ok(())
}

type HttpReply = (u16, &'static str, String);

fn parse_json_body(body: &[u8]) -> std::result::Result<Value, HttpReply> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(json!({}));
    }
    serde_json::from_slice(body).map_err(|e| http_error(400, &format!("invalid JSON body: {e}")))
}

fn shared_http_route(
    method: &str,
    clean_path: &str,
    query: &str,
    body: &[u8],
) -> std::result::Result<Option<(&'static str, Value)>, HttpReply> {
    let route = match (method, clean_path) {
        ("GET", "/v1/skills") => Some(("skills.list", json!({}))),
        ("GET", "/v1/plugins") => Some(("plugins.list", json!({}))),
        ("GET", "/v1/subagents") => Some(("subagents.list", json!({}))),
        ("GET", "/v1/commands") => Some(("commands.list", json!({}))),
        ("POST", "/v1/commands/expand") => Some(("commands.expand", parse_json_body(body)?)),
        ("GET", "/v1/memory") => Some(("memory.list", json!({}))),
        ("POST", "/v1/memory") => Some(("memory.save", parse_json_body(body)?)),
        ("GET", "/v1/usage") => {
            let days = query.split('&').find_map(|kv| kv.strip_prefix("days="));
            let days = days.map_or(json!(30), |days| json!(days.parse::<u64>().ok()));
            let here = query.split('&').any(|kv| is_on(kv, "here"));
            Some(("usage.report", json!({ "days": days, "here": here })))
        }
        ("POST", "/v1/suggest") => Some((SUGGEST, parse_json_body(body)?)),
        ("GET", "/v1/worktrees") => Some(("worktree.list", json!({}))),
        ("GET", "/v1/tasks") => Some(("tasks.list", json!({}))),
        ("POST", "/v1/repo-map") => Some(("intel.repo_map", parse_json_body(body)?)),
        ("GET", "/v1/models") if !query.split('&').any(|kv| is_on(kv, "live")) => {
            let all = query.split('&').any(|kv| is_on(kv, "all"));
            let provider = query.split('&').find_map(|kv| kv.strip_prefix("provider="));
            Some(("models.list", json!({ "all": all, "provider": provider })))
        }
        _ => None,
    };
    Ok(route)
}

fn serve_http_connection(
    connection: std::net::TcpStream,
    harness_lock: &Mutex<&mut AgentHarness>,
    shared: &RwLock<SharedRpcState>,
    control: &TurnControl,
    token: &str,
    loopback: bool,
) -> Result<()> {
    // No `try_clone`: on Windows, a new copy may not know that it is connected.
    let mut stream = &connection;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream);

    let head = match read_http_head(&mut reader) {
        Ok(Some(h)) => h,
        Ok(None) => return Ok(()),
        Err((status, msg)) => return reject_http(stream, reader, status, msg),
    };
    if let Err((status, msg)) = authorize_http_request(&head, token, loopback) {
        return reject_http(stream, reader, status, msg);
    }
    if head.content_length > MAX_HTTP_BODY {
        return reject_http(stream, reader, 413, "request body too large");
    }
    let mut body = vec![0u8; head.content_length];
    if reader.read_exact(&mut body).is_err() {
        return write_http_error(&mut stream, 400, "request body shorter than Content-Length");
    }

    let (clean_path, query) = head.path.split_once('?').unwrap_or((&head.path, ""));

    // Lock-free routes that must never block while a prompt is in flight (`2K`).
    if head.method == "GET" && clean_path == "/health" {
        let mut resp = json!({ "status": "ok" });
        if has_token(&head, token) {
            let snap = shared.read().unwrap();
            resp["model"] = json!(snap.model);
            resp["session_id"] = json!(snap.session_id);
        }
        let resp = resp.to_string();
        return write_http_response(&mut stream, 200, "application/json", &resp);
    }
    if head.method == "POST" && clean_path == "/v1/stop" {
        let resp = json!({ "stopped": control.stop() }).to_string();
        return write_http_response(&mut stream, 200, "application/json", &resp);
    }
    if head.method == "POST" && clean_path == "/v1/steer" {
        let params = match parse_json_body(&body) {
            Ok(v) => v,
            Err((status, ct, resp)) => return write_http_response(&mut stream, status, ct, &resp),
        };
        let msg = params
            .get("message")
            .or_else(|| params.get("text"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if msg.trim().is_empty() {
            return write_http_error(&mut stream, 400, "missing required param: message");
        }
        let resp = json!({ "accepted": control.steer(msg) }).to_string();
        return write_http_response(&mut stream, 200, "application/json", &resp);
    }
    if head.method == "POST" && clean_path == "/v1/completions" {
        let snap = shared.read().unwrap().clone();
        let params = match parse_json_body(&body) {
            Ok(v) => v,
            Err((status, ct, resp)) => return write_http_response(&mut stream, status, ct, &resp),
        };
        let (status, ct, resp) = match suggest_as_openai(&snap, &params) {
            Ok(result) => (200, "application/json", result.to_string()),
            Err(e) => http_error(400, &e.message),
        };
        return write_http_response(&mut stream, status, ct, &resp);
    }
    let shared_route = match shared_http_route(&head.method, clean_path, query, &body) {
        Ok(r) => r,
        Err((status, ct, resp)) => return write_http_response(&mut stream, status, ct, &resp),
    };
    if let Some((rpc_method, params)) = shared_route {
        let snap = shared.read().unwrap().clone();
        let (status, ct, resp) = match answer_shared_rpc(&snap, rpc_method, &params) {
            Ok(result) => (200, "application/json", result.to_string()),
            Err(e) if e.code == NOT_FOUND => http_error(404, &e.message),
            Err(e) if rpc_method == "worktree.list" => http_error(500, &e.message),
            Err(e) => http_error(400, &e.message),
        };
        return write_http_response(&mut stream, status, ct, &resp);
    }

    // Live streaming SSE for POST /v1/prompt (`2K`).
    if head.method == "POST" && clean_path == "/v1/prompt" && head.accept_sse {
        let params = match parse_json_body(&body) {
            Ok(v) => v,
            Err((status, ct, resp)) => return write_http_response(&mut stream, status, ct, &resp),
        };
        let mut harness = harness_lock.lock().unwrap();
        let (prompt, images) = match prompt_of(&harness, &params) {
            Ok(prompt) => prompt,
            Err(e) => return write_http_error(&mut stream, 400, &e.message),
        };
        if let Err(e) = check_answer_schema(&params) {
            return write_http_error(&mut stream, 400, &e.message);
        }
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n"
        )?;
        stream.flush()?;
        let sink = LiveSseSink {
            stream: Mutex::new(stream),
            control,
        };
        let is_over = AtomicBool::new(false);
        let ran = std::thread::scope(|scope| {
            /// Ends the thread below, also after a panic.
            struct Over<'a>(&'a AtomicBool);
            impl Drop for Over<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _over = Over(&is_over);
            scope.spawn(|| sink.watch(&is_over));
            run(&mut harness, &prompt, images, &params, &sink)
        });
        *shared.write().unwrap() = SharedRpcState::from_harness(&harness);
        let mut out = sink.stream.lock().unwrap();
        match ran {
            Ok(reply) => {
                let result = turn_result(&harness, reply);
                let _ = write!(*out, "event: done\ndata: {result}\n\n");
            }
            Err(e) => {
                let err = json!({ "error": format!("{e:#}") });
                let _ = write!(*out, "event: error\ndata: {err}\n\n");
            }
        }
        let _ = out.flush();
        return Ok(());
    }

    let mut harness = harness_lock.lock().unwrap();
    let (status, content_type, resp) = handle_http_daemon_request(
        &mut harness,
        &head.method,
        &head.path,
        head.accept_sse,
        &body,
    );
    *shared.write().unwrap() = SharedRpcState::from_harness(&harness);
    write_http_response(&mut stream, status, content_type, &resp)
}

/// Answers without having read the whole request. Closing a socket that still holds unread data
/// resets the connection, and the client may never see the answer, so discard some of it first.
fn reject_http(
    mut stream: &std::net::TcpStream,
    mut reader: BufReader<&std::net::TcpStream>,
    status: u16,
    msg: &str,
) -> Result<()> {
    write_http_error(&mut stream, status, msg)?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    // Bounded, because the daemon serves one connection at a time.
    stream.set_read_timeout(Some(Duration::from_millis(250)))?;
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    let mut buf = [0u8; 16 * 1024];
    while std::time::Instant::now() < deadline {
        if !matches!(reader.read(&mut buf), Ok(n) if n > 0) {
            break;
        }
    }
    Ok(())
}

fn write_http_error(stream: &mut impl Write, status: u16, msg: &str) -> Result<()> {
    write_http_response(
        stream,
        status,
        "application/json",
        &json!({ "error": msg }).to_string(),
    )
}

fn write_http_response(
    stream: &mut impl Write,
    status: u16,
    content_type: &str,
    body: &str,
) -> Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        411 => "Length Required",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    write!(
        stream,
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()?;
    Ok(())
}
