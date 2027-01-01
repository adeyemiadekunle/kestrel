//! The Agent Client Protocol (<https://agentclientprotocol.com>), with which editors such as Zed and
//! the JetBrains IDEs show an agent. One process can serve several sessions in different projects.

use crate::agent::{AgentHarness, EventSink, HarnessEvent};
use crate::config::{HarnessConfig, NO_MODEL};
use crate::llm::thinking::ThinkingLevel;
use crate::llm::types::{ContentPart, ToolCall, ToolResultData};
use crate::mcp::McpServerConfig;
use crate::paths::PathExt;
use crate::policy::{
    ApprovalDecision, ApprovalHandler, ChannelApprovalHandler, PermissionMode, Question,
};
use crate::session::{Earlier, PlanStep, Said, Session, STOPPED};
use crate::session_commands::Usage;
use crate::status;
use crate::tools::ask_tool::ASK_USER;
use crate::turn::{self, TurnControl};
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::UNIX_EPOCH;

const VERSION: u64 = 1;
const INVALID_REQUEST: i64 = -32600;
const NO_METHOD: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL: i64 = -32603;
const NOT_FOUND: i64 = -32002;

/// How many earlier sessions of a project are listed.
const LISTED: usize = 50;

/// Sets Kestrel up for a project, with the MCP servers that the editor adds.
pub type Open = dyn Fn(
        &Path,
        Vec<McpServerConfig>,
        Arc<dyn ApprovalHandler>,
    ) -> Result<(AgentHarness, HarnessConfig)>
    + Send
    + Sync;

type Reply = std::result::Result<Value, (i64, String)>;

/// Serves an editor until it closes `input`.
pub fn serve(input: impl BufRead, out: impl Write + Send + 'static, open: Box<Open>) -> Result<()> {
    let server = Arc::new(Server {
        wire: Arc::new(Wire {
            out: Mutex::new(Box::new(out)),
            waiting: Mutex::default(),
            next_id: AtomicU64::new(1),
            takes_own_words: AtomicBool::new(false),
            starts_in_manual: AtomicBool::new(false),
        }),
        open,
        opening: Mutex::new(()),
        sessions: Mutex::default(),
        roots: Mutex::default(),
    });
    let mut threads: Vec<std::thread::JoinHandle<()>> = Vec::new();
    for line in input.split(b'\n') {
        let line = line.context("the editor cannot be read")?;
        if line.trim_ascii().is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            let error = json!({ "code": -32700, "message": "this is not valid JSON" });
            server
                .wire
                .send(&json!({ "jsonrpc": "2.0", "id": null, "error": error }));
            continue;
        };
        threads.retain(|t| !t.is_finished());
        threads.extend(server.clone().receive(message));
    }
    for session in server.sessions.lock().unwrap().values() {
        session.control.stop();
    }
    for thread in threads {
        let _ = thread.join();
    }
    Ok(())
}

struct Wire {
    out: Mutex<Box<dyn Write + Send>>,
    /// Who waits for the editor's answer to a request.
    waiting: Mutex<HashMap<u64, mpsc::Sender<Value>>>,
    next_id: AtomicU64,
    /// Whether the editor lets the user answer in their own words. The protocol only has choices, so
    /// this is for the extension of Kestrel.
    takes_own_words: AtomicBool,
    /// Whether a session begins in a mode that asks first, unless the user chose another one.
    starts_in_manual: AtomicBool,
}

impl Wire {
    fn send(&self, message: &Value) {
        let mut out = self.out.lock().unwrap();
        // If the editor is gone, its closed input ends the program.
        let _ = writeln!(out, "{message}").and_then(|()| out.flush());
    }

    fn update(&self, session: &str, update: Value) {
        let params = json!({ "sessionId": session, "update": update });
        self.send(&json!({ "jsonrpc": "2.0", "method": "session/update", "params": params }));
    }

    fn say(&self, session: &str, kind: &str, text: &str) {
        if !text.is_empty() {
            let content = json!({ "type": "text", "text": text });
            self.update(
                session,
                json!({ "sessionUpdate": kind, "content": content }),
            );
        }
    }
}

struct Server {
    wire: Arc<Wire>,
    open: Box<Open>,
    /// Projects are set up one after the other.
    opening: Mutex<()>,
    sessions: Mutex<HashMap<String, Arc<Opened>>>,
    /// The projects that the editor has named, for the sessions that are not open.
    roots: Mutex<HashSet<PathBuf>>,
}

/// An open session.
struct Opened {
    /// Missing while a turn runs.
    harness: Mutex<Option<AgentHarness>>,
    config: HarnessConfig,
    control: TurnControl,
    view: Arc<View>,
    suggestions: Arc<crate::suggest::Suggestions>,
    /// What can be chosen, to answer while the harness is busy with a turn.
    options: Mutex<Value>,
}

/// What the editor shows of a session.
struct View {
    wire: Arc<Wire>,
    /// Known once the session is open.
    id: Mutex<String>,
    root: PathBuf,
    state: Mutex<Shown>,
    always_allowed: Mutex<HashSet<String>>,
}

#[derive(Default)]
struct Shown {
    running: Vec<Running>,
    calls: u64,
    plan: Vec<PlanStep>,
    text: bool,
    usage: Value,
}

/// A tool call that runs.
#[derive(Clone)]
struct Running {
    /// Kestrel's id. The ids of a model may repeat.
    key: String,
    /// The id that the editor got.
    id: String,
    /// The role of the subagent that does it, or nothing.
    by: String,
    call: ToolCall,
}

impl Server {
    /// Handles a message. What can take long goes to a thread, so that a turn can be stopped.
    fn receive(self: Arc<Self>, message: Value) -> Option<std::thread::JoinHandle<()>> {
        let Some(method) = message["method"].as_str().map(str::to_string) else {
            let waiting = message["id"]
                .as_u64()
                .and_then(|id| self.wire.waiting.lock().unwrap().remove(&id));
            if let Some(waiting) = waiting {
                let _ = waiting.send(message["result"].clone());
            }
            return None;
        };
        let params = message["params"].clone();
        let Some(id) = message.get("id").cloned() else {
            if method == "session/cancel" {
                if let Ok(session) = self.session(&params) {
                    session.control.stop();
                }
            }
            return None;
        };
        // A stop that comes right after the prompt has to find the turn.
        let turn = match method.as_str() {
            "session/prompt" => match self.begin(&params) {
                Ok(turn) => Some(turn),
                Err(error) => {
                    self.reply(id, Err(error));
                    return None;
                }
            },
            _ => None,
        };
        Some(std::thread::spawn(move || {
            let run = std::panic::AssertUnwindSafe(|| match turn {
                Some((session, harness)) => self.prompt(&session, harness, &params),
                None => self.answer(&method, &params),
            });
            let reply = std::panic::catch_unwind(run)
                .unwrap_or_else(|_| Err((INTERNAL, "Kestrel crashed at this request".into())));
            let opened = match (&reply, method.as_str()) {
                (Ok(value), "session/new") => value["sessionId"].as_str().map(str::to_string),
                (Ok(_), "session/load" | "session/resume") => {
                    params["sessionId"].as_str().map(str::to_string)
                }
                _ => None,
            };
            self.reply(id, reply);
            // The editor does not know a new session before the reply.
            if let Some(id) = opened {
                self.show_commands(&id);
                self.ask_for_models(&id);
            }
        }))
    }

    fn reply(&self, id: Value, reply: Reply) {
        self.wire.send(&match reply {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err((code, message)) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
            }
        });
    }

    fn answer(&self, method: &str, params: &Value) -> Reply {
        match method {
            "initialize" => {
                let ours = &params["clientCapabilities"]["_meta"]["kestrel"];
                for (wish, name) in [
                    (&self.wire.takes_own_words, "takesOwnWords"),
                    (&self.wire.starts_in_manual, "startsInManual"),
                ] {
                    wish.store(ours[name] == true, Ordering::Relaxed);
                }
                Ok(json!({
                    "protocolVersion": VERSION,
                    "agentInfo": {
                        "name": "kestrel",
                        "title": "Kestrel",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "agentCapabilities": {
                        "loadSession": true,
                        "promptCapabilities": { "image": true, "embeddedContext": true },
                        "mcpCapabilities": { "http": true },
                        "sessionCapabilities": {
                            "list": {},
                            "resume": {},
                            "close": {},
                            "additionalDirectories": {},
                            "delete": {},
                            "title": {},
                            // A draft of the protocol.
                            "archive": {},
                        },
                    },
                    "authMethods": [],
                }))
            }
            "session/new" => self.open_session(params, None, false),
            "session/load" | "session/resume" => {
                let id = text(params, "sessionId")?;
                self.open_session(params, Some(id), method == "session/load")
            }
            "session/list" => self.list(params),
            "session/set_title" => {
                let id = text(params, "sessionId")?;
                let title = text(params, "title")?;
                if title.trim().is_empty() {
                    return Err((INVALID_PARAMS, "`title` is empty".into()));
                }
                let open = self.sessions.lock().unwrap().get(id).cloned();
                let now = match open {
                    Some(session) => {
                        let mut harness = session.harness.lock().unwrap();
                        let harness = harness.as_mut().ok_or_else(busy)?;
                        crate::session_commands::rename(harness, title).map(|_| {
                            let now = harness.session.title();
                            let update =
                                json!({ "sessionUpdate": "session_info_update", "title": now });
                            self.wire.update(id, update);
                            now
                        })
                    }
                    None => Session::set_name(&self.root_of(id)?, id, title),
                };
                let now = now.map_err(|e| (INVALID_PARAMS, format!("{e:#}")))?;
                Ok(json!({ "title": now }))
            }
            "session/archive" => {
                let id = text(params, "sessionId")?;
                self.change_closed(id, |root| Session::set_archived(root, id, true))
            }
            "session/unarchive" => {
                let id = text(params, "sessionId")?;
                self.change_closed(id, |root| Session::set_archived(root, id, false))
            }
            "session/delete" => {
                let id = text(params, "sessionId")?;
                match self.change_closed(id, |root| Session::delete(root, id)) {
                    // One that is not there is as good as deleted.
                    Err((NOT_FOUND, _)) => {
                        // Nothing was said in it yet, so it is open, but not saved.
                        if let Some(session) = self.sessions.lock().unwrap().remove(id) {
                            session.control.stop();
                        }
                        Ok(json!({}))
                    }
                    done => done,
                }
            }
            "_kestrel/suggest" => {
                let session = self.session(params)?;
                let cursor = serde_json::from_value(params["cursor"].clone())
                    .map_err(|e| (INVALID_PARAMS, e.to_string()))?;
                let found = session.suggestions.suggest(&cursor);
                found
                    .map(|found| json!(found))
                    .map_err(|e| (INTERNAL, e.to_string()))
            }
            "_kestrel/earlier_messages" => {
                let root = &self.session(params)?.view.root;
                Ok(json!({ "messages": Session::written_before(root, "") }))
            }
            // The messages that `_kestrel/rewind` can go back to, the last one first.
            "_kestrel/own_messages" => {
                let session = self.session(params)?;
                let slot = session.harness.lock().unwrap();
                let harness = slot.as_ref().ok_or_else(busy)?;
                let messages = harness.session.earlier_messages().into_iter();
                let messages: Vec<_> = messages.map(|m| json!({ "text": m.text })).collect();
                Ok(json!({ "messages": messages }))
            }
            // The editor shows the conversation, so unlike with the command, nothing is said in it.
            "_kestrel/rewind" => {
                let session = self.session(params)?;
                let mut slot = session.harness.lock().unwrap();
                let harness = slot.as_mut().ok_or_else(busy)?;
                let number = params["number"].as_u64().unwrap_or_default() as usize;
                let earlier = harness.session.earlier_messages();
                let message = number.checked_sub(1).and_then(|n| earlier.get(n));
                // The list of the editor could be an old one.
                if message.is_none_or(|m| Some(m.text.as_str()) != params["text"].as_str()) {
                    return Err((INVALID_PARAMS, "this message is not there any more".into()));
                }
                let keep_files = params["keepFiles"] == true;
                let rewound = harness
                    .rewind(number, keep_files)
                    .map_err(|e| (INTERNAL, format!("{e:#}")))?;
                let root = &harness.policy.canonical_root;
                let name = |path: &PathBuf| path.strip_prefix(root).unwrap_or(path).slashed();
                let restored: Vec<String> = rewound.restored.iter().map(name).collect();
                let changed = harness.checkpoints.turns_with_changes();
                session.view.show_usage(&harness.usage());
                Ok(json!({
                    "images": rewound.images,
                    "restored": restored,
                    "notes": rewound.notes,
                    "canUndo": changed.contains(&harness.session.last_turn()),
                }))
            }
            "_kestrel/steer" => {
                let session = self.session(params)?;
                let message = params
                    .get("text")
                    .or_else(|| params.get("message"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| (INVALID_PARAMS, "`text` is missing".to_string()))?;
                let steered = !message.trim().is_empty() && session.control.steer(message);
                Ok(json!({ "steered": steered }))
            }
            "_kestrel/trust_workspace" => {
                let session = self.session(params)?;
                let mut slot = session.harness.lock().unwrap();
                let harness = slot.as_mut().ok_or_else(busy)?;
                let root = harness.policy.canonical_root.clone();
                let store = crate::plugins::TrustedPluginsStore::new(
                    crate::plugins::TrustedPluginsStore::default_path(),
                );
                let digest = crate::trust::workspace_digest(&root);
                store
                    .trust_workspace(&root, &digest)
                    .map_err(|e| (INTERNAL, format!("failed trusting workspace: {e:#}")))?;
                let trust = crate::trust::WorkspaceTrust::Store(store);
                let refreshed = crate::config::HarnessConfig::load_with_trust(None, &root, &trust)
                    .map_err(|e| (INTERNAL, format!("failed reloading config: {e:#}")))?;
                harness.policy.trust = trust;
                harness.apply_settings(&refreshed);
                Ok(json!({
                    "trusted": true,
                    "untrustedSettings": refreshed.ignored_workspace_settings,
                }))
            }
            "session/close" => {
                let id = text(params, "sessionId")?;
                if let Some(session) = self.sessions.lock().unwrap().remove(id) {
                    session.control.stop();
                }
                Ok(json!({}))
            }
            "session/set_mode" => {
                self.set(params, "mode", text(params, "modeId")?)?;
                Ok(json!({}))
            }
            "session/set_config_option" => {
                let session =
                    self.set(params, text(params, "configId")?, text(params, "value")?)?;
                let options = session.options.lock().unwrap().clone();
                // The user may have signed in to another provider meanwhile.
                self.ask_for_models(text(params, "sessionId")?);
                Ok(json!({ "configOptions": options }))
            }
            _ => Err((NO_METHOD, format!("Kestrel does not know `{method}`"))),
        }
    }

    fn session(&self, params: &Value) -> std::result::Result<Arc<Opened>, (i64, String)> {
        let id = text(params, "sessionId")?;
        let found = self.sessions.lock().unwrap().get(id).cloned();
        found.ok_or_else(|| (NOT_FOUND, format!("the session {id} is not open")))
    }

    fn open_session(&self, params: &Value, earlier: Option<&str>, replay: bool) -> Reply {
        let cwd = PathBuf::from(text(params, "cwd")?);
        if !cwd.is_absolute() || !cwd.is_dir() {
            let message = format!("`cwd` is not the full path of a folder: {}", cwd.display());
            return Err((INVALID_PARAMS, message));
        }
        let open = earlier.and_then(|id| self.sessions.lock().unwrap().get(id).cloned());
        if open.is_some_and(|s| s.harness.lock().unwrap().is_none()) {
            return Err(busy());
        }
        self.roots.lock().unwrap().insert(cwd.clone());
        let folders = other_folders(params)?;
        let _one = self.opening.lock().unwrap_or_else(|e| e.into_inner());
        let earlier = earlier.map(|id| Session::load(&cwd, id));
        let earlier = earlier
            .transpose()
            .map_err(|e| (NOT_FOUND, format!("{e:#}")))?;
        let view = Arc::new(View {
            wire: self.wire.clone(),
            id: Mutex::default(),
            root: cwd.canonical().unwrap_or_else(|_| cwd.clone()),
            state: Mutex::default(),
            always_allowed: Mutex::default(),
        });
        let approval = Arc::new(Approval(Arc::downgrade(&view)));
        let servers = params["mcpServers"].as_array().into_iter().flatten();
        let servers = servers.filter_map(mcp_server).collect();
        let (mut harness, config) =
            (self.open)(&cwd, servers, approval).map_err(|e| (INTERNAL, format!("{e:#}")))?;
        for folder in &folders {
            let added = harness.policy.add_folder(folder);
            added.map_err(|e| (INVALID_PARAMS, format!("`additionalDirectories`: {e:#}")))?;
        }
        let is_earlier = earlier.is_some();
        // The settings of a project do not make it less careful.
        let careful = PermissionMode::Interactive;
        if self.wire.starts_in_manual.load(Ordering::Relaxed)
            && !config.mode_is_own
            && careful.is_stricter_than(harness.policy.mode)
        {
            harness.set_permission_mode(careful);
        }
        if let Some(earlier) = earlier {
            let stricter = earlier
                .mode
                .filter(|mode| mode.is_stricter_than(harness.policy.mode));
            if let Some(mode) = stricter {
                harness.set_permission_mode(mode);
            }
            harness.resume(earlier);
        }
        harness.control.set_project(view.root.clone());
        let id = harness.session.id.clone();
        *view.id.lock().unwrap() = id.clone();
        // The protocol tells of nothing between turns, so this is for the extension of Kestrel.
        // Others leave out what they do not know.
        let shown = Arc::downgrade(&view);
        harness.tasks.on_end(move |task| {
            if let Some(view) = shown.upgrade() {
                let params = json!({
                    "sessionId": view.id(),
                    "text": task.news(),
                    "taskId": task.id,
                    "exitCode": task.exit_code,
                });
                let note =
                    json!({ "jsonrpc": "2.0", "method": "_kestrel/task_ended", "params": params });
                view.wire.send(&note);
            }
        });
        if replay {
            let mut seen = HashSet::new();
            for part in harness.session.earlier_parts() {
                let (kind, text) = match &part {
                    Earlier::Said(Said::User(text)) => ("user_message_chunk", text.as_str()),
                    Earlier::Said(Said::Assistant(text)) => {
                        // That it was stopped is not a part of the answer.
                        let said = text.strip_suffix(STOPPED);
                        self.wire
                            .say(&id, "agent_message_chunk", said.unwrap_or(text).trim_end());
                        if said.is_some() {
                            let update = json!({
                                "sessionUpdate": "agent_message_chunk",
                                "content": { "type": "text", "text": "\n\n_(Stopped.)_" },
                                "_meta": { "kestrel": { "isStopped": true } },
                            });
                            self.wire.update(&id, update);
                        }
                        continue;
                    }
                    Earlier::Said(Said::Summarized) => {
                        ("agent_message_chunk", "_(Earlier parts were summarized.)_")
                    }
                    Earlier::Thought(text) => ("agent_thought_chunk", text.as_str()),
                    Earlier::Call(call, result) => {
                        view.show_earlier_call(call, result.as_ref(), &mut seen);
                        continue;
                    }
                };
                self.wire.say(&id, kind, text);
            }
            view.show_plan(&harness);
        }
        let mut reply = json!({
            "modes": {
                "currentModeId": harness.policy.mode.as_str(),
                "availableModes": modes(&harness).iter().map(|(id, name, description)| {
                    json!({ "id": id, "name": name, "description": description })
                }).collect::<Vec<_>>(),
            },
            "configOptions": config_options(&harness, &config),
        });
        if !params["sessionId"].is_string() {
            reply["sessionId"] = json!(id);
        }
        // The protocol has no suggestions or workspace trust metadata, so this is for Kestrel editors.
        let suggestions = harness.suggestions();
        let mut kestrel_meta = serde_json::Map::new();
        if let Some(model) = &suggestions.model {
            kestrel_meta.insert("suggestionModel".into(), json!(model));
        }
        if is_earlier {
            let changed = harness.checkpoints.turns_with_changes();
            let can_undo = changed.contains(&harness.session.last_turn());
            kestrel_meta.insert("canUndo".into(), json!(can_undo));
        }
        if !config.ignored_workspace_settings.is_empty() {
            kestrel_meta.insert(
                "untrustedSettings".into(),
                json!(config.ignored_workspace_settings),
            );
        }
        let mut notes = harness.notes.clone();
        notes.extend(harness.policy.notes.iter().cloned());
        if !notes.is_empty() {
            kestrel_meta.insert("notes".into(), json!(notes));
        }
        if !kestrel_meta.is_empty() {
            reply["_meta"] = json!({ "kestrel": Value::Object(kestrel_meta) });
        }
        let session = Opened {
            control: harness.control.clone(),
            suggestions,
            options: Mutex::new(reply["configOptions"].clone()),
            harness: Mutex::new(Some(harness)),
            config,
            view,
        };
        self.sessions.lock().unwrap().insert(id, Arc::new(session));
        Ok(reply)
    }

    /// The providers say which models the user has. The editor hears of it once they have answered.
    fn ask_for_models(&self, id: &str) {
        let Some(session) = self.sessions.lock().unwrap().get(id).map(Arc::downgrade) else {
            return;
        };
        let root = session.upgrade().map(|session| session.view.root.clone());
        let _project = turn::join(Some(turn::StopSignal::for_project(root.as_deref())));
        crate::llm::offered::refresh(move || {
            let Some(session) = session.upgrade() else {
                return;
            };
            let root = Some(session.view.root.as_path());
            let _project = turn::join(Some(turn::StopSignal::for_project(root)));
            let mut options = session.options.lock().unwrap();
            let all = options.as_array_mut().into_iter().flatten();
            for model in all.filter(|option| option["id"] == "model") {
                let current = model["currentValue"].as_str().unwrap_or_default();
                let choices = json!(model_choices(current, &session.config));
                if model["options"] == choices {
                    return;
                }
                model["options"] = choices;
            }
            let update =
                json!({ "sessionUpdate": "config_option_update", "configOptions": *options });
            session.view.wire.update(&session.view.id(), update);
        });
    }

    fn show_commands(&self, id: &str) {
        let Some(session) = self.sessions.lock().unwrap().get(id).cloned() else {
            return;
        };
        let harness = session.harness.lock().unwrap();
        let Some(harness) = harness.as_ref() else {
            return;
        };
        let mut commands: Vec<Value> = crate::session_commands::BUILTIN_COMMANDS
            .iter()
            .filter(|c| c.acp)
            .map(|c| {
                let mut item = json!({
                    "name": c.name,
                    "description": c.description,
                });
                if let Some(hint) = c.hint {
                    item["input"] = json!({ "hint": hint });
                }
                item
            })
            .collect();
        let known = harness.commands.list();
        let known = known.iter().map(|c| (&c.name, &c.description));
        let skills = harness.skills.list();
        let skills = skills.iter().map(|s| (&s.meta.name, &s.meta.description));
        let mut seen: HashSet<String> = crate::session_commands::BUILTIN_COMMANDS
            .iter()
            .filter(|c| c.acp)
            .map(|c| c.name.to_string())
            .collect();
        for (name, description) in known.chain(skills) {
            if seen.insert(name.to_ascii_lowercase()) {
                commands.push(json!({
                    "name": name,
                    "description": description,
                    "input": { "hint": "more instructions" },
                }));
            }
        }
        self.wire.update(
            id,
            json!({ "sessionUpdate": "available_commands_update", "availableCommands": commands }),
        );
        session.view.show_usage(&harness.usage());
    }

    /// The project of a saved session. Its ID says nothing about that, so it is one of those that
    /// the editor has named before.
    fn root_of(&self, id: &str) -> std::result::Result<PathBuf, (i64, String)> {
        let roots = self.roots.lock().unwrap();
        let is_there = |root: &&PathBuf| Session::path_of(root, id).is_ok_and(|p| p.is_file());
        let found = roots.iter().find(is_there).cloned();
        found.ok_or_else(|| (NOT_FOUND, format!("there is no session {id}")))
    }

    /// Closes a session if it is open, stops what it does, and then changes what is saved.
    fn change_closed(&self, id: &str, act: impl Fn(&Path) -> Result<()>) -> Reply {
        let root = self.root_of(id)?;
        if let Some(session) = self.sessions.lock().unwrap().remove(id) {
            session.control.stop();
        }
        // A turn takes a moment to end, and saves the session then.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match act(&root) {
                Ok(()) => return Ok(json!({})),
                Err(e)
                    if format!("{e:#}").starts_with(crate::manage_sessions::IS_OPEN)
                        && std::time::Instant::now() < end =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                Err(e) => return Err((INTERNAL, format!("{e:#}"))),
            }
        }
    }

    fn list(&self, params: &Value) -> Reply {
        let wanted = params["archived"].as_str().unwrap_or("exclude");
        let roots: HashSet<PathBuf> = match params["cwd"].as_str() {
            Some(cwd) => [PathBuf::from(cwd)].into(),
            None => {
                let open = self.sessions.lock().unwrap();
                open.values().map(|s| s.view.root.clone()).collect()
            }
        };
        let mut found = Vec::new();
        self.roots.lock().unwrap().extend(roots.iter().cloned());
        for root in roots {
            let mut sessions = Vec::new();
            if wanted != "only" {
                sessions.extend(Session::overview(&root).unwrap_or_default());
            }
            if matches!(wanted, "only" | "include") {
                sessions.extend(Session::archived(&root).unwrap_or_default());
            }
            found.extend(sessions.into_iter().map(|session| (session, root.clone())));
        }
        found.sort_by_key(|(session, _)| (!session.pinned, std::cmp::Reverse(session.modified)));
        let sessions = found.into_iter().filter_map(|(session, root)| {
            let time = session.modified.duration_since(UNIX_EPOCH).ok()?.as_secs();
            Some(json!({
                "sessionId": session.id,
                "cwd": root,
                "title": session.title,
                "updatedAt": iso_time(time),
                "archived": session.archived,
            }))
        });
        Ok(json!({ "sessions": sessions.take(LISTED).collect::<Vec<_>>() }))
    }

    /// Changes the mode or the model. Mode switches during a running turn apply on the next step.
    fn set(
        &self,
        params: &Value,
        option: &str,
        value: &str,
    ) -> std::result::Result<Arc<Opened>, (i64, String)> {
        let session = self.session(params)?;
        let mut slot = session.harness.lock().unwrap();
        if option == "mode" && slot.is_none() {
            let all = [
                PermissionMode::ReadOnly,
                PermissionMode::Interactive,
                PermissionMode::AcceptEdits,
                PermissionMode::WorkspaceWrite,
            ];
            let mode = all
                .into_iter()
                .find(|mode| mode.as_str() == value)
                .ok_or_else(|| (INVALID_PARAMS, format!("there is no mode called `{value}`")))?;
            let rules = crate::managed::rules();
            if rules.mode(mode) != mode {
                return Err((INVALID_PARAMS, rules.refuse(&format!("the mode {value}"))));
            }
            session.control.set_mode(mode);
            for option in session
                .options
                .lock()
                .unwrap()
                .as_array_mut()
                .into_iter()
                .flatten()
            {
                if option["id"] == "mode" {
                    option["currentValue"] = json!(mode.as_str());
                }
            }
            let id = session.view.id();
            self.wire.update(
                &id,
                json!({ "sessionUpdate": "current_mode_update", "currentModeId": mode.as_str() }),
            );
            drop(slot);
            return Ok(session);
        }
        let harness = slot.as_mut().ok_or_else(busy)?;
        let _project = turn::join(Some(turn::StopSignal::for_project(Some(
            &session.view.root,
        ))));
        match option {
            "mode" => {
                let all = [
                    PermissionMode::ReadOnly,
                    PermissionMode::Interactive,
                    PermissionMode::AcceptEdits,
                    PermissionMode::WorkspaceWrite,
                ];
                let mode = all.into_iter().find(|mode| mode.as_str() == value);
                let mode = mode.ok_or_else(|| {
                    (INVALID_PARAMS, format!("there is no mode called `{value}`"))
                })?;
                let rules = crate::managed::rules();
                if rules.mode(mode) != mode {
                    return Err((INVALID_PARAMS, rules.refuse(&format!("the mode {value}"))));
                }
                // One that a turn did not get to must not replace this one later.
                session.control.take_mode();
                harness.set_permission_mode(mode);
            }
            "model" => {
                let config = &session.config;
                config
                    .check_model(value)
                    .map_err(|e| (INVALID_PARAMS, e.to_string()))?;
                let (spec, options) = config.resolve_model_and_options(value, None, None, None);
                harness
                    .switch_model(&spec, options)
                    .map_err(|e| (INVALID_PARAMS, format!("{e:#}")))?;
            }
            "thinking" => {
                let level = match value {
                    "default" => None,
                    name => Some(name.parse().map_err(|why| (INVALID_PARAMS, why))?),
                };
                harness.set_thinking_level(level);
            }
            _ => {
                return Err((
                    INVALID_PARAMS,
                    format!("there is no option called `{option}`"),
                ))
            }
        }
        let id = session.view.id();
        let mode = harness.policy.mode.as_str();
        let options = config_options(harness, &session.config);
        *session.options.lock().unwrap() = options.clone();
        let usage = harness.usage();
        drop(slot);
        if option == "mode" {
            let update = json!({ "sessionUpdate": "current_mode_update", "currentModeId": mode });
            self.wire.update(&id, update);
        }
        let update = json!({ "sessionUpdate": "config_option_update", "configOptions": options });
        self.wire.update(&id, update);
        session.view.show_usage(&usage);
        Ok(session)
    }

    fn begin(
        &self,
        params: &Value,
    ) -> std::result::Result<(Arc<Opened>, AgentHarness), (i64, String)> {
        let session = self.session(params)?;
        let harness = session.harness.lock().unwrap().take().ok_or_else(busy)?;
        session.control.begin();
        Ok((session, harness))
    }

    fn prompt(&self, session: &Opened, harness: AgentHarness, params: &Value) -> Reply {
        // Also after a panic, the session can go on.
        let mut harness = PutBack(Some(harness), &session.harness);
        let harness = harness.0.as_mut().expect("just put in");
        use_waiting_mode(harness);
        let view = &session.view;
        let id = view.id();
        {
            let mut state = view.state.lock().unwrap();
            state.plan = harness.plan.lock().unwrap().clone();
            state.running.clear();
            state.text = false;
        }
        let (line, images) = read_prompt(&params["prompt"], &view.root);
        let sink = Sink {
            view,
            plan: harness.plan.clone(),
            usage: harness.usage_now.clone(),
        };
        let command = line.trim();
        let first_word = command.split_whitespace().next().unwrap_or("");
        let rest_arg = command[first_word.len()..].trim();
        let builtin = first_word
            .starts_with('/')
            .then(|| crate::session_commands::lookup_builtin(first_word))
            .flatten();
        let own = builtin.is_some();
        let result = match command {
            _ if own => {
                let builtin = builtin.unwrap();
                let turn = harness.control.run();
                let _turn = crate::turn::join(Some(turn.signal.clone()));
                harness.was_stopped = false;
                let said = if !builtin.acp {
                    Ok(format!(
                        "`/{}` is a terminal-only command and is handled through your editor UI here.",
                        builtin.name
                    ))
                } else {
                    match builtin.name {
                        "memory" => crate::session_commands::memory(&harness.memory, rest_arg),
                        "usage" => crate::usage::command(rest_arg).map(|said| fenced(&said, "")),
                        "limit" => crate::session_commands::limit(harness, rest_arg),
                        "add-dir" => crate::session_commands::add_folder(harness, rest_arg),
                        "remove-dir" => crate::session_commands::remove_folder(harness, rest_arg),
                        "thinking" => {
                            let said = crate::session_commands::thinking(harness, rest_arg);
                            let options = config_options(harness, &session.config);
                            self.wire.update(
                                &id,
                                json!({ "sessionUpdate": "config_option_update", "configOptions": options }),
                            );
                            said
                        }
                        "mode" => {
                            let said = crate::session_commands::set_mode(harness, rest_arg);
                            let options = config_options(harness, &session.config);
                            self.wire.update(
                                &id,
                                json!({ "sessionUpdate": "config_option_update", "configOptions": options }),
                            );
                            Ok(said)
                        }
                        "tasks" => crate::session_commands::tasks(&harness.tasks, rest_arg)
                            .map(|said| fenced(&said, "")),
                        "plan" => Ok(fenced(
                            &crate::session_commands::plan(&harness.plan.lock().unwrap()),
                            "",
                        )),
                        "diff" => Ok(fenced(
                            &crate::session_commands::changes(&harness.checkpoints, rest_arg),
                            "diff",
                        )),
                        "skills" => Ok(fenced(&crate::session_commands::skills(harness), "")),
                        "plugins" => Ok(fenced(&crate::session_commands::plugins(harness), "")),
                        "sessions" => crate::session_commands::sessions(harness, rest_arg)
                            .map(|said| fenced(&said, "")),
                        "pin" => {
                            let on = rest_arg != "undo";
                            harness.pin_session("", on).map(|title| {
                                if on {
                                    format!("Pinned: {title}")
                                } else {
                                    format!("No longer pinned: {title}")
                                }
                            })
                        }
                        "archive" => crate::session_commands::archive(harness, rest_arg),
                        "rewind" => {
                            crate::session_commands::rewind(harness, rest_arg).map(|(said, text)| {
                                view.show_plan(harness);
                                match text {
                                    Some(text) => format!(
                                        "{said}\n\nYour editor may still show what came after it. The \
                                         message was:\n\n{}",
                                        fenced(&text, "")
                                    ),
                                    // A list in the plain text of a terminal.
                                    None => fenced(&said, ""),
                                }
                            })
                        }
                        "rename" => {
                            let said = crate::session_commands::rename(harness, rest_arg);
                            let title = harness.session.title();
                            self.wire.update(
                                &id,
                                json!({ "sessionUpdate": "session_info_update", "title": title }),
                            );
                            said
                        }
                        "export" => crate::session_commands::export(harness, rest_arg),
                        "fork" => crate::session_commands::fork(harness),
                        "agents" => Ok(fenced(&crate::session_commands::agents(harness), "")),
                        "tokens" | "context" => Ok(fenced(&harness.usage().text(), "")),
                        "btw" => harness.ask_btw(rest_arg),
                        "undo" => harness.undo().map(|undone| {
                            let note = undone.note().map(|note| format!(" {note}"));
                            match undone.restored.len() {
                                0 => "Nothing to undo.".to_string(),
                                n => format!(
                                    "Took back the changes to {n} file(s).{}",
                                    note.unwrap_or_default()
                                ),
                            }
                        }),
                        "redo" => harness.redo().map(|files| match files.len() {
                            0 => "Nothing to redo.".to_string(),
                            n => format!("Brought back the changes to {n} file(s)."),
                        }),
                        _ => {
                            let focus = (!rest_arg.is_empty()).then_some(rest_arg);
                            let sizes = harness.compact_about(0, focus);
                            sizes.map(crate::session_commands::compacted)
                        }
                    }
                };
                harness.was_stopped = said.is_err() && turn.signal.is_stopped();
                said.inspect(|said| self.wire.say(&id, "agent_message_chunk", said))
            }
            _ if command.starts_with('/') && is_command(harness, command) => {
                harness.run_command_with(command, images, &sink)
            }
            _ => harness.run_prompt(&line, images, &sink),
        };
        let stopped = harness.was_stopped;
        // They must not get into a later turn, but the user should not lose them either. The protocol
        // has nothing for that, so this is for the extension of Kestrel.
        let unsent = harness.control.take_unsent();
        if !unsent.is_empty() {
            let params = json!({ "sessionId": id, "messages": unsent });
            let note = json!({ "jsonrpc": "2.0", "method": "_kestrel/unsent", "params": params });
            self.wire.send(&note);
        }
        use_waiting_mode(harness);
        *session.options.lock().unwrap() = config_options(harness, &session.config);
        view.show_usage(&harness.usage());
        if let Err(e) = harness.session.save() {
            eprintln!("warning: this session could not be saved: {e:#}");
        }
        let answer = match result {
            _ if stopped => return Ok(json!({ "stopReason": "cancelled" })),
            Ok(answer) => answer,
            Err(e) => return Err((INTERNAL, format!("{e:#}"))),
        };
        if !own && !view.state.lock().unwrap().text {
            self.wire.say(&id, "agent_message_chunk", &answer);
        }
        use crate::agent::TurnOutcome;
        let reason = match harness.outcome {
            TurnOutcome::StepLimit | TurnOutcome::SpendingLimit => "max_turn_requests",
            _ => "end_turn",
        };
        Ok(json!({ "stopReason": reason }))
    }
}

/// Uses a mode that the user chose during a turn that was over before it got to it.
fn use_waiting_mode(harness: &mut AgentHarness) {
    if let Some(mode) = harness.control.take_mode() {
        harness.set_permission_mode(mode);
    }
}

/// Gives the harness back to its session when dropped.
struct PutBack<'a>(Option<AgentHarness>, &'a Mutex<Option<AgentHarness>>);

impl Drop for PutBack<'_> {
    fn drop(&mut self) {
        *self.1.lock().unwrap_or_else(|e| e.into_inner()) = self.0.take();
    }
}

impl View {
    fn id(&self) -> String {
        self.id.lock().unwrap().clone()
    }

    /// Returns the id of the chosen option, and what the user wrote instead.
    fn ask(&self, mut params: Value) -> Option<(Option<String>, Option<String>)> {
        let (tx, rx) = mpsc::channel();
        let id = self.wire.next_id.fetch_add(1, Ordering::Relaxed);
        self.wire.waiting.lock().unwrap().insert(id, tx);
        params["sessionId"] = json!(self.id());
        self.wire.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": params,
        }));
        let answer = crate::turn::receive(&rx, None);
        self.wire.waiting.lock().unwrap().remove(&id);
        let answer = answer?;
        let outcome = &answer["outcome"];
        if outcome["outcome"] != "selected" {
            return None;
        }
        let words = answer["_meta"]["kestrel"]["answer"].as_str();
        let words = words.map(str::trim).filter(|words| !words.is_empty());
        let chosen = outcome["optionId"].as_str();
        Some((chosen.map(Into::into), words.map(Into::into)))
    }

    fn update(&self, update: Value) {
        self.wire.update(&self.id(), update);
    }

    fn show_plan(&self, harness: &AgentHarness) {
        let plan = harness.plan.lock().unwrap().clone();
        if !plan.is_empty() {
            self.update(plan_update(&plan));
        }
    }

    /// Shows how full the context is, if that has changed. What fills it is not part of the
    /// protocol, so it is only for the extension of Kestrel.
    fn show_usage(&self, usage: &Usage) {
        let update = json!({
            "sessionUpdate": "usage_update",
            "used": usage.context,
            "size": usage.window,
            "cost": { "amount": usage.cost_usd, "currency": "USD" },
            "_meta": { "kestrel": { "compactAt": usage.compact_at, "parts": usage.parts } },
        });
        let mut state = self.state.lock().unwrap();
        if state.usage != update {
            state.usage = update.clone();
            drop(state);
            self.update(update);
        }
    }

    fn call_started(&self, key: String, by: &str, call: ToolCall) {
        let mut state = self.state.lock().unwrap();
        state.calls += 1;
        let id = format!("call-{}", state.calls);
        state.running.push(Running {
            key,
            id: id.clone(),
            by: by.to_string(),
            call: call.clone(),
        });
        drop(state);
        let title = said_by(by, status::running(std::slice::from_ref(&call)));
        let mut update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": id,
            "title": title,
            "kind": kind(&call.name),
            "status": "in_progress",
            "rawInput": call.arguments,
            "_meta": { "kestrel": { "tool": call.name } },
        });
        if let Some(path) = self.path(&call) {
            let mut loc = json!({ "path": path });
            if let Some(line) = self.line(&call, &path) {
                loc["line"] = json!(line);
            }
            update["locations"] = json!([loc]);
        }
        if let Some(content) = self.change(&call) {
            update["content"] = json!([content]);
        }
        self.update(update);
    }

    fn call_ended(&self, key: &str, is_error: bool, preview: &str, duration_ms: u64) {
        let mut state = self.state.lock().unwrap();
        let Some(at) = state.running.iter().position(|r| r.key == key) else {
            return;
        };
        let Running { id, by, call, .. } = state.running.remove(at);
        drop(state);
        let mut update = json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": id,
            "status": if is_error { "failed" } else { "completed" },
            "_meta": { "kestrel": { "durationMs": duration_ms } },
        });
        // The title of a question is the question.
        if !is_error && call.name != ASK_USER {
            update["title"] = json!(said_by(&by, status::done(&call)));
        }
        // Keep edits showing their native diff, and hide bulky read/search dumps unless errored.
        if is_error || (!hides_output(&call) && self.change(&call).is_none()) {
            update["content"] = json!([block(preview, "")]);
        }
        self.update(update);
    }

    /// Shows a call of a saved session as it ended. `seen` are the files of the calls before it.
    fn show_earlier_call(
        &self,
        call: &ToolCall,
        result: Option<&ToolResultData>,
        seen: &mut HashSet<PathBuf>,
    ) {
        // The plan is shown by itself.
        if call.name == "task_plan" {
            return;
        }
        let path = self.path(call);
        let was_seen = path.as_ref().is_some_and(|p| !seen.insert(p.clone()));
        let is_error = result.is_none_or(|result| result.is_error);
        let output = result.map_or("", |result| result.content.as_str());
        // What a file held before it was written anew is not saved.
        let is_known = call.name != "write_file" || !was_seen && output.starts_with("Wrote ");
        let change = (!is_error && is_known)
            .then(|| self.change_from(call, None))
            .flatten();
        let mut state = self.state.lock().unwrap();
        state.calls += 1;
        let id = format!("call-{}", state.calls);
        drop(state);
        let mut update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": id,
            "title": if is_error {
                status::running(std::slice::from_ref(call))
            } else {
                status::done(call)
            },
            "kind": kind(&call.name),
            "status": if is_error { "failed" } else { "completed" },
            "rawInput": call.arguments,
            "_meta": { "kestrel": { "tool": call.name } },
        });
        if let Some(path) = path {
            update["locations"] = json!([{ "path": path }]);
        }
        if let Some(change) = change {
            update["content"] = json!([change]);
        } else if is_error || !hides_output(call) {
            let preview: String = output.chars().take(180).collect();
            update["content"] = json!([block(&preview, "")]);
        }
        self.update(update);
    }

    fn path(&self, call: &ToolCall) -> Option<PathBuf> {
        Some(self.root.join(call.arguments["path"].as_str()?))
    }

    fn line(&self, call: &ToolCall, path: &Path) -> Option<u64> {
        if let Some(start) = call.arguments.get("start_line").and_then(Value::as_u64) {
            return (start > 0).then_some(start);
        }
        if call.name == "edit_file" {
            let needle = call.arguments.get("old_string").and_then(Value::as_str)?;
            if needle.is_empty() {
                return None;
            }
            let inside = path.canonical().is_ok_and(|p| p.starts_with(&self.root));
            if !inside {
                return None;
            }
            let text = std::fs::read_to_string(path).ok()?;
            return line_of_match(&text, needle);
        }
        None
    }

    /// The change that a call makes to a file, as far as the call says it.
    fn change(&self, call: &ToolCall) -> Option<Value> {
        let path = self.path(call).filter(|_| call.name == "write_file");
        let inside = |p: &PathBuf| p.canonical().is_ok_and(|p| p.starts_with(&self.root));
        let before = path.filter(inside);
        self.change_from(call, before.and_then(|p| std::fs::read_to_string(p).ok()))
    }

    /// The same, where `before` is what a file held that is written anew.
    fn change_from(&self, call: &ToolCall, before: Option<String>) -> Option<Value> {
        let arg = |name: &str| call.arguments[name].as_str();
        let (old, new) = match call.name.as_str() {
            "edit_file" => (arg("old_string").map(str::to_string), arg("new_string")?),
            "write_file" => (before, arg("content")?),
            "apply_patch" => return Some(block(arg("patch")?, "diff")),
            _ => return None,
        };
        let path = self.path(call)?;
        Some(json!({ "type": "diff", "path": path, "oldText": old, "newText": new }))
    }
}

struct Sink<'a> {
    view: &'a View,
    plan: Arc<Mutex<Vec<PlanStep>>>,
    usage: Arc<Mutex<Usage>>,
}

impl EventSink for Sink<'_> {
    fn on_event(&self, event: &HarnessEvent) {
        let view = self.view;
        let say = |kind: &str, text: &str| view.wire.say(&view.id(), kind, text);
        match event {
            HarnessEvent::TextDelta(text) => {
                view.state.lock().unwrap().text = true;
                say("agent_message_chunk", text);
            }
            HarnessEvent::ThinkingDelta(text) => say("agent_thought_chunk", text),
            HarnessEvent::Notice { text } => {
                say("agent_message_chunk", &format!("\n\n_{text}_\n\n"));
            }
            HarnessEvent::ReplyDiscarded => {
                say("agent_message_chunk", "\n\n_(The reply starts again.)_\n\n");
            }
            HarnessEvent::RetryScheduled { reason, .. } => {
                say(
                    "agent_thought_chunk",
                    &format!("\nTrying again: {reason}\n"),
                );
            }
            HarnessEvent::ModelFailover { from, to, reason } => {
                let note = format!("\n\n_({from} failed, so {to} goes on: {reason})_\n\n");
                say("agent_message_chunk", &note);
            }
            HarnessEvent::ToolCallRequested {
                id,
                name,
                arguments,
            } => {
                let usage = self.usage.lock().unwrap().clone();
                view.show_usage(&usage);
                // `task_plan` emits a native ACP `plan` update on completion; skip duplicate card.
                if name == "task_plan" {
                    return;
                }
                let call = ToolCall {
                    id: id.clone(),
                    name: name.clone(),
                    arguments: arguments.clone(),
                    thought_signature: None,
                };
                view.call_started(id.clone(), "", call);
            }
            HarnessEvent::ToolCallCompleted {
                id,
                is_error,
                preview,
                duration_ms,
                ..
            } => {
                view.call_ended(id, *is_error, preview, *duration_ms);
                let plan = self.plan.lock().unwrap().clone();
                let mut state = view.state.lock().unwrap();
                if state.plan != plan {
                    state.plan = plan.clone();
                    drop(state);
                    view.update(plan_update(&plan));
                }
            }
            HarnessEvent::Subagent {
                id, role, event, ..
            } => match event.as_ref() {
                HarnessEvent::ToolCallRequested {
                    id: call_id,
                    name,
                    arguments,
                } => {
                    if name == "task_plan" {
                        return;
                    }
                    let call = ToolCall {
                        id: call_id.clone(),
                        name: name.clone(),
                        arguments: arguments.clone(),
                        thought_signature: None,
                    };
                    view.call_started(format!("{id}/{call_id}"), role, call);
                }
                HarnessEvent::ToolCallCompleted {
                    id: call_id,
                    is_error,
                    preview,
                    duration_ms,
                    ..
                } => view.call_ended(&format!("{id}/{call_id}"), *is_error, preview, *duration_ms),
                _ => {}
            },
            _ => {}
        }
    }
}

/// Asks the user in the editor.
struct Approval(Weak<View>);

impl ApprovalHandler for Approval {
    fn confirm(&self, summary: &str) -> bool {
        self.decide(summary).is_allowed()
    }

    fn decide(&self, summary: &str) -> ApprovalDecision {
        let Some(view) = self.0.upgrade() else {
            return ApprovalDecision::Deny;
        };
        let category = ChannelApprovalHandler::category_for_summary(summary);
        if view.always_allowed.lock().unwrap().contains(&category) {
            return ApprovalDecision::AllowOnce;
        }
        let shown = crate::policy::visible(summary);
        let title = status::fit(shown.lines().next().unwrap_or_default(), 160);
        let mut call = json!({ "title": title, "status": "pending" });
        // What follows for a file is the change to it, which can name anything.
        let subject = match summary.starts_with("write ") {
            true => summary.lines().next().unwrap_or_default(),
            false => summary,
        };
        let known = {
            let state = view.state.lock().unwrap();
            let named = |call: &ToolCall| {
                let args = ["command", "path", "url"].map(|arg| call.arguments[arg].as_str());
                let mut args = args.into_iter().flatten();
                args.any(|arg| !arg.is_empty() && subject.contains(arg))
            };
            let mut running = state.running.iter().rev();
            let script = |call: &ToolCall| call.name == "code_execute";
            running
                .clone()
                .find(|running| named(&running.call))
                .or_else(|| running.find(|running| script(&running.call)))
                .cloned()
        };
        match &known {
            Some(Running {
                id, call: known, ..
            }) => {
                call["toolCallId"] = json!(id);
                call["kind"] = json!(kind(&known.name));
            }
            None => {
                let mut state = view.state.lock().unwrap();
                state.calls += 1;
                call["toolCallId"] = json!(format!("call-{}", state.calls));
                call["kind"] = json!("other");
            }
        }
        // The title may be shortened. The user has to see all of it, unless there is a comparison.
        if known
            .as_ref()
            .is_none_or(|known| view.change(&known.call).is_none())
        {
            call["content"] = json!([block(&shown, "")]);
        }
        let label = ChannelApprovalHandler::always_label(summary);
        let mut options = vec![
            json!({ "optionId": "once", "name": "Allow once", "kind": "allow_once" }),
            json!({
                "optionId": "session",
                "name": format!("Allow {label} in this session"),
                "kind": "allow_always",
            }),
        ];
        if let Some(label) = ChannelApprovalHandler::save_label(summary) {
            options.push(json!({
                "optionId": "project",
                "name": format!("Always allow {label}"),
                "kind": "allow_always",
            }));
        }
        options.push(json!({ "optionId": "no", "name": "Deny", "kind": "reject_once" }));

        let mut params = json!({ "toolCall": call, "options": options });
        if view.wire.takes_own_words.load(Ordering::Relaxed) {
            params["_meta"] = json!({ "kestrel": { "takesOwnWords": true } });
        }
        let answered = view.ask(params);
        let decision = match answered {
            Some((_, Some(words))) => ApprovalDecision::DenyWithNote(words),
            Some((Some(choice), None)) => match choice.as_str() {
                "once" => ApprovalDecision::AllowOnce,
                "session" => {
                    view.always_allowed.lock().unwrap().insert(category);
                    ApprovalDecision::AllowOnce
                }
                "project" if options.len() == 4 => ApprovalDecision::AlwaysSave,
                _ => ApprovalDecision::Deny,
            },
            _ => ApprovalDecision::Deny,
        };
        view.update(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": call["toolCallId"],
            "status": match (decision.is_allowed(), known.is_none()) {
                (false, _) => "failed",
                (true, true) => "completed",
                (true, false) => "in_progress",
            },
        }));
        decision
    }

    fn can_answer(&self) -> bool {
        true
    }

    fn takes_own_words(&self) -> bool {
        let view = self.0.upgrade();
        view.is_some_and(|view| view.wire.takes_own_words.load(Ordering::Relaxed))
    }

    fn ask(&self, question: &Question) -> Option<String> {
        let view = self.0.upgrade()?;
        let step_info = parse_step_prefix(&question.text);
        let title_text = match step_info {
            Some((current, total, body)) => {
                let first = body.lines().next().unwrap_or_default();
                format!("Question {current}/{total}: {}", status::fit(first, 140))
            }
            None => status::fit(question.text.lines().next().unwrap_or_default(), 160),
        };
        let mut call = json!({
            "title": title_text,
            "status": "pending",
            "kind": "other",
            "content": [block(&question.text, "")],
        });
        let mut state = view.state.lock().unwrap();
        let known = state
            .running
            .iter()
            .rev()
            .filter(|running| running.call.name == ASK_USER)
            .find(|running| running.call.arguments["question"] == json!(question.text))
            .map(|running| running.id.clone());
        let is_own_card = known.is_none();
        let tool_call_id = known.unwrap_or_else(|| {
            state.calls += 1;
            format!("call-{}", state.calls)
        });
        call["toolCallId"] = json!(tool_call_id);
        drop(state);
        let options = question.options.iter().enumerate();
        let options = options.map(|(n, option)| {
            json!({ "optionId": n.to_string(), "name": option, "kind": "allow_once" })
        });
        let mut options: Vec<Value> = options.collect();
        options.push(json!({ "optionId": "none", "name": "No answer", "kind": "reject_once" }));
        let mut params = json!({ "toolCall": call, "options": options });
        let takes_own_words = self.takes_own_words();
        let mut kestrel_meta = serde_json::Map::new();
        if takes_own_words {
            kestrel_meta.insert("takesOwnWords".into(), json!(true));
        }
        if let Some((current, total, _)) = step_info {
            kestrel_meta.insert("step".into(), json!({ "current": current, "total": total }));
        }
        if !kestrel_meta.is_empty() {
            params["_meta"] = json!({ "kestrel": kestrel_meta });
        }
        let answered = view.ask(params);
        let reply = answered.and_then(|(chosen, words)| {
            if takes_own_words && words.is_some() {
                return words;
            }
            question
                .options
                .get(chosen?.parse::<usize>().ok()?)
                .map(|opt| strip_recommended(opt).to_string())
        });
        // Multi-question steps and MCP questions own their own ACP card; close it with the Q&A.
        if is_own_card {
            let summary = match &reply {
                Some(answer) => format!("Question: {}\nThe user answered: {answer}", question.text),
                None => format!("Question: {}\nThe user gave no answer.", question.text),
            };
            view.update(json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": tool_call_id,
                "status": "completed",
                "content": [block(&summary, "")],
            }));
        }
        reply
    }
}

fn text<'a>(params: &'a Value, name: &str) -> std::result::Result<&'a str, (i64, String)> {
    let missing = || (INVALID_PARAMS, format!("`{name}` is missing"));
    params[name].as_str().ok_or_else(missing)
}

fn busy() -> (i64, String) {
    let message = "a turn is running in this session: stop it, or wait until it ends";
    (INVALID_REQUEST, message.into())
}

/// The value, name and description of each mode to choose from. Read-only is not one of them, but an
/// editor has to know it while a session is, as while it plans.
fn modes(harness: &AgentHarness) -> Vec<(&'static str, &'static str, &'static str)> {
    let work_description = if crate::sandbox::is_enforced(harness.policy.sandbox_mode) {
        "Edits files and runs commands in a sandbox"
    } else {
        "Edits files and runs commands without an OS sandbox"
    };
    let all = [
        (
            PermissionMode::ReadOnly.as_str(),
            PermissionMode::ReadOnly.label(),
            "Looks at the project and changes nothing",
        ),
        (
            PermissionMode::Interactive.as_str(),
            PermissionMode::Interactive.label(),
            "Asks before editing files or running commands",
        ),
        (
            PermissionMode::AcceptEdits.as_str(),
            PermissionMode::AcceptEdits.label(),
            "Edits files, and asks before running commands",
        ),
        (
            PermissionMode::WorkspaceWrite.as_str(),
            PermissionMode::WorkspaceWrite.label(),
            work_description,
        ),
    ];
    let is_shown = |id: &str| {
        id != PermissionMode::ReadOnly.as_str() || harness.policy.mode == PermissionMode::ReadOnly
    };
    all.into_iter().filter(|(id, ..)| is_shown(id)).collect()
}

fn model_choices(current: &str, config: &HarnessConfig) -> Vec<Value> {
    let mut models = vec![json!({ "value": current, "name": current })];
    for item in crate::llm::offered::models(config) {
        let value = item.alias.unwrap_or(item.spec);
        if value != current {
            models.push(json!({ "value": value, "name": value, "description": item.notes }));
        }
    }
    models
}

fn config_options(harness: &AgentHarness, config: &HarnessConfig) -> Value {
    let root = &harness.policy.canonical_root;
    let _project = turn::join(Some(turn::StopSignal::for_project(Some(root))));
    let current = harness.client.spec.canonical_id();
    let models = model_choices(&current, config);
    let modes = modes(harness);
    let modes = modes.iter().map(|(value, name, description)| {
        json!({ "value": value, "name": name, "description": description })
    });
    let modes: Vec<Value> = modes.collect();
    let mut options = vec![
        json!({
            "id": "mode", "name": "Mode", "category": "mode", "type": "select",
            "currentValue": harness.policy.mode.as_str(), "options": modes,
        }),
        json!({
            "id": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": current, "options": models,
        }),
    ];
    let levels = harness.client.thinking_levels();
    if !levels.is_empty() {
        let chosen = harness.config.thinking_level;
        let chosen = chosen.and_then(|level| harness.client.thinking_level(level));
        let mut all = vec![json!({
            "value": "default", "name": "Default", "description": "What your settings say",
        })];
        all.extend(
            levels
                .iter()
                .map(|level| json!({ "value": level, "name": level_name(*level) })),
        );
        options.push(json!({
            "id": "thinking", "name": "Thinking", "category": "thought_level", "type": "select",
            "currentValue": chosen.map_or("default", |level| level.as_str()), "options": all,
        }));
    }
    json!(options)
}

fn level_name(level: ThinkingLevel) -> String {
    let name = match level {
        ThinkingLevel::Xhigh => "very high",
        level => level.as_str(),
    };
    name[..1].to_uppercase() + &name[1..]
}

fn is_command(harness: &AgentHarness, line: &str) -> bool {
    let name = line.split_whitespace().next().unwrap_or_default();
    harness.commands.get(name).is_some() || harness.skills.get(name).is_some()
}

fn mcp_server(server: &Value) -> Option<McpServerConfig> {
    let pairs = |name: &str| {
        let pairs = server[name].as_array().into_iter().flatten();
        let pair = |p: &Value| Some((p["name"].as_str()?.into(), p["value"].as_str()?.into()));
        pairs.filter_map(pair).collect()
    };
    let args = server["args"].as_array().into_iter().flatten();
    let config = McpServerConfig {
        name: server["name"].as_str()?.into(),
        command: server["command"].as_str().map(Into::into),
        args: args.filter_map(|a| Some(a.as_str()?.into())).collect(),
        env: pairs("env"),
        url: server["url"].as_str().map(Into::into),
        headers: pairs("headers"),
        ..Default::default()
    };
    // The older kind of HTTP server is not in our capabilities.
    let usable = server["type"] != "sse" && (config.command.is_some() || config.url.is_some());
    usable.then_some(config)
}

/// The folders that an editor wants a session to work in besides the project. It names all of them
/// each time it opens the session.
fn other_folders(params: &Value) -> std::result::Result<Vec<PathBuf>, (i64, String)> {
    let named = match params.get("additionalDirectories") {
        None => return Ok(Vec::new()),
        Some(named) => named.as_array(),
    };
    let full = |name: &Value| {
        let path = PathBuf::from(name.as_str()?);
        path.is_absolute().then_some(path)
    };
    let folders = named.and_then(|named| named.iter().map(full).collect());
    folders.ok_or_else(|| {
        let why = "`additionalDirectories` is not a list of full paths";
        (INVALID_PARAMS, why.to_string())
    })
}

/// The text and the images of a prompt. Files the user refers to are named by their path, and what
/// the editor sends of them comes after the text.
fn read_prompt(blocks: &Value, root: &Path) -> (String, Vec<ContentPart>) {
    let place = |uri: &str| match crate::paths::from_file_url(uri) {
        Some(path) => {
            // The editor may know the folder by another name, such as a link to it.
            let real = path.canonical().unwrap_or_else(|_| path.clone());
            let inside = path.strip_prefix(root).or(real.strip_prefix(root));
            inside.map_or_else(|_| path.slashed(), PathExt::slashed)
        }
        None => uri.to_string(),
    };
    let (mut text, mut files, mut images) = (String::new(), String::new(), Vec::new());
    let mut image = |data: &Value, text: &mut String| match crate::images::check(
        data.as_str().unwrap_or_default(),
    ) {
        Ok((media_type, data_base64)) => images.push(ContentPart::Image {
            media_type: media_type.into(),
            data_base64,
        }),
        Err(why) => text.push_str(&format!("[an image was left out: {why}]")),
    };
    for block in blocks.as_array().into_iter().flatten() {
        match block["type"].as_str() {
            Some("text") => text.push_str(block["text"].as_str().unwrap_or_default()),
            Some("image") => image(&block["data"], &mut text),
            Some("resource_link") => {
                text.push_str(&format!(
                    "`{}`",
                    place(block["uri"].as_str().unwrap_or_default())
                ));
            }
            Some("resource") => {
                let resource = &block["resource"];
                let place = place(resource["uri"].as_str().unwrap_or_default());
                text.push_str(&format!("`{place}`"));
                if let Some(content) = resource["text"].as_str() {
                    files.push_str(&format!("\n\n{place}:\n{}", fenced(content, "")));
                } else if resource["blob"].is_string() {
                    image(&resource["blob"], &mut text);
                }
            }
            _ => {}
        }
    }
    (text + &files, images)
}

fn plan_update(plan: &[PlanStep]) -> Value {
    let entries: Vec<_> = plan
        .iter()
        .map(|step| {
            let status = match step.status.as_str() {
                "in_progress" => "in_progress",
                "done" | "completed" | "skipped" => "completed",
                _ => "pending",
            };
            json!({ "content": step.title, "priority": "medium", "status": status })
        })
        .collect();
    json!({ "sessionUpdate": "plan", "entries": entries })
}

fn kind(tool: &str) -> &'static str {
    match tool {
        "read_file" | "list_dir" | "repo_map" | "skill_load" | "skill_read_resource" => "read",
        "edit_file" | "write_file" | "apply_patch" => "edit",
        "glob_files" | "grep_search" | "web_search" | "memory_search" => "search",
        "bash" | "task_start" | "code_execute" | "diagnostics" => "execute",
        "web_fetch" => "fetch",
        "task_plan" | "subagent" | "subagents_parallel" => "think",
        _ => "other",
    }
}

/// Whether the output of a call is long and for the model only.
fn hides_output(call: &ToolCall) -> bool {
    matches!(
        call.name.as_str(),
        "read_file" | "list_dir" | "glob_files" | "grep_search" | "repo_map"
    )
}

fn said_by(role: &str, title: String) -> String {
    match role {
        "" => title,
        role => format!("{role}: {title}"),
    }
}

fn line_of_match(haystack: &str, needle: &str) -> Option<u64> {
    let byte_idx = haystack.find(needle)?;
    let line = haystack[..byte_idx].bytes().filter(|&b| b == b'\n').count() + 1;
    Some(line as u64)
}

fn parse_step_prefix(text: &str) -> Option<(usize, usize, &str)> {
    let rest = text.strip_prefix('[')?;
    let (counts, after) = rest.split_once("] ")?;
    let (cur, total) = counts.split_once('/')?;
    let current = cur.parse::<usize>().ok()?;
    let total = total.parse::<usize>().ok()?;
    if current == 0 || total <= 1 || current > total {
        return None;
    }
    Some((current, total, after))
}

fn strip_recommended(option: &str) -> &str {
    const PREFIX: &str = "(recommended)";
    let trimmed = option.trim_start();
    if trimmed
        .get(..PREFIX.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
    {
        trimmed[PREFIX.len()..].trim_start()
    } else {
        option
    }
}

/// Text as it is, in an editor that shows Markdown.
fn fenced(text: &str, language: &str) -> String {
    let runs = text.split(|c| c != '`').map(str::len);
    let fence = "`".repeat(runs.max().unwrap_or(0).max(2) + 1);
    format!("{fence}{language}\n{text}\n{fence}")
}

fn block(text: &str, language: &str) -> Value {
    let content = json!({ "type": "text", "text": fenced(text, language) });
    json!({ "type": "content", "content": content })
}

/// Seconds since 1970 as `2026-12-24T18:30:00Z`.
pub(crate) fn iso_time(seconds: u64) -> String {
    let (day, time) = ((seconds / 86_400) as i64, seconds % 86_400);
    // Counted from 1 March of year 0, so that the leap day is the last day of a year.
    let day = day + 719_468;
    let era = day / 146_097;
    let in_era = day % 146_097;
    let year = (in_era - in_era / 1460 + in_era / 36_524 - in_era / 146_096) / 365;
    let in_year = in_era - (365 * year + year / 4 - year / 100);
    let month = (5 * in_year + 2) / 153;
    let date = in_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

/// Why a project cannot be opened without a model.
pub fn check_model(model: &str) -> Result<()> {
    anyhow::ensure!(model != NO_MODEL, crate::auth::no_model_message());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_right() {
        assert_eq!(iso_time(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_time(951_827_696), "2000-02-29T12:34:56Z");
        assert_eq!(iso_time(1_798_137_000), "2026-12-24T18:30:00Z");
    }

    #[test]
    fn text_cannot_leave_its_block() {
        assert_eq!(fenced("a", ""), "```\na\n```");
        assert!(fenced("x ````\nrm", "").starts_with("`````\n"));
    }

    #[test]
    fn strips_recommended_prefix_case_insensitively() {
        assert_eq!(strip_recommended("(Recommended) Use SQLite"), "Use SQLite");
        assert_eq!(
            strip_recommended("(recommended)  Use Postgres"),
            "Use Postgres"
        );
        assert_eq!(strip_recommended("Keep existing"), "Keep existing");
    }

    #[test]
    fn parses_multi_question_step_prefix() {
        assert_eq!(
            parse_step_prefix("[1/3] Which database?"),
            Some((1, 3, "Which database?"))
        );
        assert_eq!(parse_step_prefix("Which database?"), None);
        assert_eq!(parse_step_prefix("[1/1] Single"), None);
        assert_eq!(parse_step_prefix("[4/3] Out of range"), None);
    }

    #[test]
    fn finds_one_based_line_for_acp_locations() {
        let src = "fn a() {}\nfn b() {}\nfn c() {}\n";
        assert_eq!(line_of_match(src, "fn a()"), Some(1));
        assert_eq!(line_of_match(src, "fn c()"), Some(3));
        assert_eq!(line_of_match(src, "missing"), None);
    }
}
