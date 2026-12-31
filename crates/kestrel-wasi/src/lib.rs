//! Portable WASI runtime for Kestrel, which speaks JSON-RPC over stdin and stdout.
//!
//! Embeds Kestrel's zero-OS core (Code Mode VM, Okapi BM25 tool search, universal LLM request
//! normalization, XML extraction/filtering, `SKILL.md` matching, JSON Schema validation, PDF &
//! Jupyter notebook readers, and cost estimation) behind a single WASI artifact consumable from
//! Go (`wazero`), Python (`wasmtime`), Java (`Chicory`), .NET (`Wasmtime`), and Rust.

use anyhow::{anyhow, bail, Result};
use base64::Engine as _;
use kestrel_core::capabilities::{
    builtin_model_catalog, estimate_cost_usd, ModelCapabilities, ModelSpec, ProviderKind,
};
use kestrel_core::export::to_markdown;
use kestrel_core::normalize::prepare_request;
use kestrel_core::notebook::Notebook;
use kestrel_core::pdf;
use kestrel_core::react_xml::{extract_thinking_and_tool_calls, XmlStreamFilter};
use kestrel_core::schema::{check, check_schema};
use kestrel_core::skills::{parse_skill_markdown, ParsedSkill, PortableSkillCatalog, SkillSummary};
use kestrel_core::suggest::{Cursor, INSTRUCTIONS};
use kestrel_core::thinking::ThinkingLevel;
use kestrel_core::tool_search::PortableToolCatalog;
use kestrel_core::types::{CompletionRequest, Message, StreamEvent, TokenUsage, ToolDefinition};
use kestrel_core::vm::{
    vm_abort, CodeModeVm, VmExecutionReport, VmHost, VmLimits, VmToolOutput, VmToolSearchHit,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{BufRead, Write};
use std::time::{Duration, Instant};

/// Draft of a WIT interface with the same operations (`wit/kestrel.wit`). Not exported yet.
pub const WIT_CONTRACT: &str = include_str!("../wit/kestrel.wit");

const DEFAULT_MAX_OUTPUT_BYTES: usize = 262_144;
const DEFAULT_MAX_STATE_BYTES: usize = 1_048_576;

/// Execution guardrails for `WasiSession::execute_code`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WasiVmLimits {
    pub max_steps: Option<usize>,
    pub max_tool_calls: Option<usize>,
    pub max_output_bytes: Option<usize>,
    pub timeout_ms: Option<u64>,
    pub max_state_bytes: Option<usize>,
}

/// Tool permission policy enforced before invoking host tools.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WasiToolPolicy {
    pub allow_tools: Option<Vec<String>>,
    pub deny_tools: Vec<String>,
}

impl WasiToolPolicy {
    fn check(&self, tool_name: &str) -> Result<()> {
        if self.deny_tools.iter().any(|t| t == tool_name) {
            return Err(vm_abort(format!(
                "POLICY_DENIED: tool '{tool_name}' is denied by policy"
            )));
        }
        if let Some(ref allow) = self.allow_tools {
            if !allow.iter().any(|t| t == tool_name) {
                return Err(vm_abort(format!(
                    "POLICY_DENIED: tool '{tool_name}' is not in allow_tools"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CustomModel {
    alias: String,
    spec: String,
    provider: ProviderKind,
    context_window: usize,
    notes: String,
}

fn stream_events_value(events: Vec<StreamEvent>) -> Value {
    let items: Vec<Value> = events
        .into_iter()
        .filter_map(|event| match event {
            StreamEvent::TextDelta(text) => Some(json!({ "type": "text_delta", "text": text })),
            StreamEvent::ThinkingDelta(text) => {
                Some(json!({ "type": "thinking_delta", "text": text }))
            }
            _ => None,
        })
        .collect();
    Value::Array(items)
}

fn report_output_bytes(report: &VmExecutionReport) -> usize {
    let ret = serde_json::to_string(&report.return_value).map_or(0, |s| s.len());
    let logs: usize = report.logs.iter().map(String::len).sum();
    ret.saturating_add(logs)
}

/// Stateful Kestrel WASI session, with the operations that the JSON-RPC methods call.
#[derive(Default)]
pub struct WasiSession {
    tool_defs: Vec<ToolDefinition>,
    catalog: PortableToolCatalog,
    vm_state: BTreeMap<String, Value>,
    custom_models: Vec<CustomModel>,
    skills: Vec<ParsedSkill>,
    skill_catalog: PortableSkillCatalog,
    xml_filter: XmlStreamFilter,
    next_host_call_id: u64,
}

impl WasiSession {
    /// Creates an empty, isolated Kestrel WASI session.
    pub fn new() -> Self {
        Self::default()
    }

    fn parse_spec(&self, spec: &str) -> ModelSpec {
        let custom = self.custom_models.iter().find(|m| m.alias == spec);
        ModelSpec::parse(custom.map_or(spec, |m| m.spec.as_str()))
    }

    /// Lists curated and user-added models, optionally filtered by provider name.
    pub fn list_models(&self, provider: Option<&str>) -> Value {
        let fk = provider.and_then(ProviderKind::from_prefix);
        let mut out: Vec<Value> = builtin_model_catalog()
            .into_iter()
            .filter(|e| fk.is_none_or(|p| e.provider == p))
            .map(|e| {
                json!({
                    "spec": e.spec,
                    "provider": e.provider.as_str(),
                    "family": e.family,
                    "context_window": e.context_window,
                    "notes": e.notes,
                    "is_custom": false,
                })
            })
            .collect();
        for c in &self.custom_models {
            if fk.is_none_or(|p| c.provider == p) {
                out.push(json!({
                    "alias": c.alias,
                    "spec": c.spec,
                    "provider": c.provider.as_str(),
                    "family": format!("Custom ({})", c.provider),
                    "context_window": c.context_window,
                    "notes": c.notes,
                    "is_custom": true,
                }));
            }
        }
        Value::Array(out)
    }

    /// Registers a custom model alias in this session.
    pub fn add_custom_model(
        &mut self,
        alias: &str,
        spec: &str,
        context_window: Option<usize>,
        notes: Option<String>,
    ) -> Result<Value> {
        let parsed = self.parse_spec(spec);
        let caps = ModelCapabilities::infer(&parsed);
        self.custom_models.retain(|m| m.alias != alias);
        let entry = CustomModel {
            alias: alias.to_string(),
            spec: parsed.canonical_id(),
            provider: parsed.provider,
            context_window: context_window.unwrap_or(caps.context_window),
            notes: notes.unwrap_or_else(|| "User-added custom model".into()),
        };
        let rendered = serde_json::to_value(&entry)?;
        self.custom_models.push(entry);
        Ok(rendered)
    }

    /// Inspects inferred capabilities and thinking levels for any `provider/model` spec.
    pub fn inspect_model(&self, spec: &str) -> Value {
        let parsed = self.parse_spec(spec);
        let caps = ModelCapabilities::infer(&parsed);
        json!({
            "spec": parsed.canonical_id(),
            "provider": parsed.provider.as_str(),
            "base_url": parsed.provider.default_base_url(),
            "capabilities": caps,
            "thinking_levels": ThinkingLevel::of_model(&parsed),
        })
    }

    /// Estimates USD cost for one completion from token usage.
    pub fn estimate_cost(&self, spec: &str, usage: TokenUsage) -> f64 {
        estimate_cost_usd(&self.parse_spec(spec), &usage)
    }

    /// Replaces the tool catalog used by BM25/regex discovery.
    pub fn register_tools(&mut self, defs: Vec<ToolDefinition>) -> usize {
        let count = defs.len();
        self.tool_defs = defs.clone();
        self.catalog = PortableToolCatalog::build(defs);
        count
    }

    /// Adds or updates a single tool definition and returns the total count.
    pub fn upsert_tool(&mut self, def: ToolDefinition) -> usize {
        if let Some(slot) = self.tool_defs.iter_mut().find(|t| t.name == def.name) {
            *slot = def;
        } else {
            self.tool_defs.push(def);
        }
        self.catalog = PortableToolCatalog::build(self.tool_defs.clone());
        self.tool_defs.len()
    }

    /// Removes a tool by name, returning `true` if removed.
    pub fn remove_tool(&mut self, name: &str) -> bool {
        let before = self.tool_defs.len();
        self.tool_defs.retain(|t| t.name != name);
        let removed = self.tool_defs.len() < before;
        if removed {
            self.catalog = PortableToolCatalog::build(self.tool_defs.clone());
        }
        removed
    }

    /// Returns all registered tool definitions.
    pub fn list_tools(&self) -> Value {
        serde_json::to_value(&self.tool_defs).unwrap_or_else(|_| json!([]))
    }

    /// Searches registered tools via Okapi BM25 or `regex:<pattern>`.
    pub fn search_tools(&self, query: &str, limit: usize) -> Value {
        let hits = self.catalog.search(query, limit);
        serde_json::to_value(&hits).unwrap_or_else(|_| json!([]))
    }

    /// Parses and registers a `SKILL.md` document.
    pub fn register_skill(&mut self, raw_markdown: &str, fallback_name: &str) -> Result<Value> {
        let parsed = parse_skill_markdown(raw_markdown, fallback_name);
        let key = parsed.frontmatter.name.to_ascii_lowercase();
        self.skills
            .retain(|s| s.frontmatter.name.to_ascii_lowercase() != key);
        let rendered = serde_json::to_value(&parsed)?;
        self.skills.push(parsed);
        self.rebuild_skill_catalog();
        Ok(rendered)
    }

    /// Removes a skill by name (case-insensitive), returning `true` if removed.
    pub fn remove_skill(&mut self, name: &str) -> bool {
        let key = name.to_ascii_lowercase();
        let before = self.skills.len();
        self.skills
            .retain(|s| s.frontmatter.name.to_ascii_lowercase() != key);
        let removed = self.skills.len() < before;
        if removed {
            self.rebuild_skill_catalog();
        }
        removed
    }

    fn rebuild_skill_catalog(&mut self) {
        let summaries = self
            .skills
            .iter()
            .map(|s| SkillSummary::from(&s.frontmatter))
            .collect();
        self.skill_catalog = PortableSkillCatalog::from_summaries(summaries);
    }

    /// Lists summaries of all registered skills.
    pub fn list_skills(&self) -> Value {
        serde_json::to_value(self.skill_catalog.entries()).unwrap_or_else(|_| json!([]))
    }

    /// Renders the `<available_skills>` prompt index.
    pub fn render_skills_prompt_index(&self) -> String {
        self.skill_catalog.render_prompt_index().unwrap_or_default()
    }

    /// Matches registered skills against a prompt and file paths.
    pub fn match_skill_triggers(&self, prompt: &str, paths: &[String]) -> Value {
        let hits = self.skill_catalog.match_triggers(prompt, paths);
        serde_json::to_value(&hits).unwrap_or_else(|_| json!([]))
    }

    /// Searches registered skills by query string.
    pub fn search_skills(&self, query: &str, limit: usize) -> Value {
        let hits = self.skill_catalog.search(query, limit);
        serde_json::to_value(&hits).unwrap_or_else(|_| json!([]))
    }

    /// Normalizes a provider-agnostic `CompletionRequest` for `spec`.
    pub fn normalize_request(
        &self,
        spec: &str,
        mut request_value: Value,
        force_xml_tools: bool,
    ) -> Result<Value> {
        if let Some(obj) = request_value.as_object_mut() {
            obj.entry("tools").or_insert_with(|| json!([]));
            obj.entry("tool_choice").or_insert_with(|| json!("auto"));
            obj.entry("stop_sequences").or_insert_with(|| json!([]));
            obj.entry("stream").or_insert_with(|| json!(false));
            obj.entry("extra_headers").or_insert_with(|| json!({}));
        }
        let mut req: CompletionRequest = serde_json::from_value(request_value)
            .map_err(|e| anyhow!("invalid CompletionRequest: {e}"))?;
        let parsed = self.parse_spec(spec);
        req.thinking_level = req
            .thinking_level
            .and_then(|level| level.for_model(&parsed));
        let caps = ModelCapabilities::infer(&parsed);
        let prep = prepare_request(&req, &caps, force_xml_tools);
        Ok(json!({
            "system_prompt": prep.system_prompt,
            "using_xml_tools": prep.using_xml_tools,
            "request": prep.request,
        }))
    }

    /// Extracts `<think>`, `<tool_call>`, and `<code_mode>` blocks from raw model text.
    pub fn extract_xml(
        &self,
        raw_text: &str,
        known_tools: Option<Vec<String>>,
        parse_tool_calls: bool,
    ) -> Value {
        let known: Option<BTreeSet<String>> = known_tools.map(|v| v.into_iter().collect());
        let out = extract_thinking_and_tool_calls(raw_text, known.as_ref(), parse_tool_calls);
        json!({
            "visible_text": out.visible_text,
            "thinking_blocks": out.thinking_blocks,
            "tool_calls": out.tool_calls,
        })
    }

    /// Feeds a streamed delta through the live XML tag filter.
    pub fn stream_filter_push(&mut self, chunk: &str) -> Value {
        stream_events_value(self.xml_filter.push(chunk))
    }

    /// Flushes and resets the live XML stream filter.
    pub fn stream_filter_finish(&mut self) -> Value {
        let events = self.xml_filter.finish();
        self.xml_filter = XmlStreamFilter::default();
        stream_events_value(events)
    }

    /// Validates a JSON value against a JSON Schema.
    pub fn check_json(&self, schema: &Value, value: &Value) -> Result<Value> {
        check_schema(schema).map_err(|e| anyhow!(e))?;
        match check(schema, value) {
            Ok(()) => Ok(json!({ "valid": true, "error": Value::Null })),
            Err(err) => Ok(json!({ "valid": false, "error": err })),
        }
    }

    /// Renders a conversation as Markdown.
    pub fn export_markdown(&self, title: &str, messages: &[Message]) -> String {
        to_markdown(title, &[], messages, |m| Some(m.text_content()))
    }

    /// Builds an inline cursor suggestion prompt.
    pub fn suggestion_request(&self, cursor: Cursor) -> Value {
        let short = cursor.shortened();
        json!({
            "prompt": short.prefix(),
            "suffix": short.after,
            "instructions": INSTRUCTIONS,
            "question": short.question(),
        })
    }

    /// Cleans a model completion answer for insertion at `cursor`.
    pub fn read_suggestion(&self, cursor: Cursor, answer: &str) -> Option<String> {
        cursor.suggestion(answer)
    }

    /// Extracts text and embedded images from raw PDF bytes.
    pub fn read_pdf(&self, bytes: &[u8]) -> Result<Value> {
        let shown = pdf::read(bytes).map_err(|e| anyhow!(e))?;
        Ok(serde_json::to_value(shown)?)
    }

    /// Formats a Jupyter notebook for model reading.
    pub fn read_notebook(&self, notebook_json: &str) -> Result<Value> {
        let notebook = Notebook::parse(notebook_json).map_err(|e| anyhow!(e))?;
        Ok(serde_json::to_value(notebook.shown())?)
    }

    /// Applies edited cell text to an existing (or new) Jupyter notebook.
    pub fn edit_notebook(&self, notebook_json: Option<&str>, cells: &str) -> Result<String> {
        let notebook = match notebook_json {
            Some(raw) => Notebook::parse(raw),
            None => Ok(Notebook::empty()),
        };
        notebook
            .and_then(|nb| nb.with_text(cells))
            .map_err(|e| anyhow!(e))
    }

    /// Returns the persistent VM `state` object.
    pub fn get_state(&self) -> Value {
        serde_json::to_value(&self.vm_state).unwrap_or_else(|_| json!({}))
    }

    /// Clears persistent VM `state`.
    pub fn reset_state(&mut self) {
        self.vm_state.clear();
    }

    /// Executes a Code Mode script with sandbox limits, tool policies, and a host tool callback.
    pub fn execute_code<F>(
        &mut self,
        script: &str,
        wasi_limits: WasiVmLimits,
        policy: &WasiToolPolicy,
        host_tool: F,
    ) -> Result<VmExecutionReport>
    where
        F: FnMut(&str, Value) -> Result<VmToolOutput>,
    {
        let mut limits = VmLimits::default();
        if let Some(v) = wasi_limits.max_steps {
            limits.max_steps = v;
        }
        if let Some(v) = wasi_limits.max_tool_calls {
            limits.max_tool_calls = v;
        }
        let max_output_bytes = wasi_limits
            .max_output_bytes
            .unwrap_or(DEFAULT_MAX_OUTPUT_BYTES);
        limits.max_output_bytes = max_output_bytes;
        if let Some(ms) = wasi_limits.timeout_ms {
            limits.timeout = Duration::from_millis(ms);
        }
        let max_state_bytes = wasi_limits
            .max_state_bytes
            .unwrap_or(DEFAULT_MAX_STATE_BYTES);

        struct WasiVmHost<'a, F> {
            catalog: &'a PortableToolCatalog,
            state: &'a BTreeMap<String, Value>,
            pending_state: Option<BTreeMap<String, Value>>,
            policy: &'a WasiToolPolicy,
            callback: F,
            started: Instant,
            max_state_bytes: usize,
            policy_error: Option<String>,
            state_limit_error: Option<String>,
            timed_out: Cell<bool>,
        }

        impl<F> VmHost for WasiVmHost<'_, F>
        where
            F: FnMut(&str, Value) -> Result<VmToolOutput>,
        {
            fn call_tool(&mut self, name: &str, args: Value) -> Result<VmToolOutput> {
                if let Err(err) = self.policy.check(name) {
                    self.policy_error = Some(err.to_string());
                    return Err(err);
                }
                (self.callback)(name, args)
            }

            fn call_tools_parallel(&mut self, specs: Vec<(String, Value)>) -> Vec<VmToolOutput> {
                let mut out = Vec::with_capacity(specs.len());
                for (name, args) in specs {
                    match self.call_tool(&name, args) {
                        Ok(res) => out.push(res),
                        Err(err) => {
                            if self.policy_error.is_some() {
                                return Vec::new();
                            }
                            out.push(VmToolOutput {
                                is_error: true,
                                content: err.to_string(),
                            });
                        }
                    }
                }
                out
            }

            fn search_tools(&self, query: &str, limit: usize) -> Vec<VmToolSearchHit> {
                self.catalog.search(query, limit)
            }

            fn load_state(&self) -> BTreeMap<String, Value> {
                self.state.clone()
            }

            fn save_state(&mut self, state: BTreeMap<String, Value>) {
                let bytes = serde_json::to_string(&state).map_or(usize::MAX, |s| s.len());
                if bytes > self.max_state_bytes {
                    self.state_limit_error = Some(format!(
                        "LIMIT_EXCEEDED: VM state ({bytes} bytes) exceeds limit ({})",
                        self.max_state_bytes
                    ));
                    return;
                }
                self.pending_state = Some(state);
            }

            fn elapsed_us(&self) -> u128 {
                self.started.elapsed().as_micros()
            }

            fn is_timed_out(&self, timeout: Duration) -> bool {
                if self.policy_error.is_some() || self.timed_out.get() {
                    return true;
                }
                if self.started.elapsed() >= timeout {
                    self.timed_out.set(true);
                    return true;
                }
                false
            }
        }

        let mut host = WasiVmHost {
            catalog: &self.catalog,
            state: &self.vm_state,
            pending_state: None,
            policy,
            callback: host_tool,
            started: Instant::now(),
            max_state_bytes,
            policy_error: None,
            state_limit_error: None,
            timed_out: Cell::new(false),
        };

        let report = match CodeModeVm::execute(script, &mut host, limits) {
            Ok(rep) => rep,
            Err(err) => {
                if let Some(msg) = host.policy_error.take() {
                    bail!(msg);
                }
                return Err(err);
            }
        };

        if let Some(msg) = host.state_limit_error.take() {
            bail!(msg);
        }
        let out_bytes = report_output_bytes(&report);
        if out_bytes > max_output_bytes {
            bail!(
                "LIMIT_EXCEEDED: VM output ({out_bytes} bytes) exceeds limit ({max_output_bytes})"
            );
        }
        if let Some(next_state) = host.pending_state.take() {
            self.vm_state = next_state;
        }
        Ok(report)
    }

    /// Runs an NDJSON-RPC 2.0 loop over `reader` / `writer`, supporting bidirectional
    /// `host.call_tool` callbacks during `execute_code`.
    pub fn run_stdio_loop<R: BufRead, W: Write>(
        &mut self,
        mut reader: R,
        mut writer: W,
    ) -> std::io::Result<()> {
        // Lines that came while a script waited for a tool
        let mut waiting = VecDeque::new();
        loop {
            let line = match waiting.pop_front() {
                Some(line) => line,
                None => match read_line(&mut reader)? {
                    None => break,
                    Some(Ok(line)) => line,
                    Some(Err(e)) => {
                        write_json_line(&mut writer, &parse_error(&e))?;
                        continue;
                    }
                },
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let req: Value = match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(e) => {
                    write_json_line(&mut writer, &parse_error(&e))?;
                    continue;
                }
            };
            let id = req.get("id").cloned().unwrap_or(Value::Null);
            let method = req
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

            let response =
                match self.dispatch_method(&method, params, &mut reader, &mut writer, &mut waiting)
                {
                    Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                    Err(err) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32000, "message": err.to_string() },
                    }),
                };
            write_json_line(&mut writer, &response)?;
        }
        Ok(())
    }

    fn dispatch_method<R: BufRead, W: Write>(
        &mut self,
        method: &str,
        params: Value,
        reader: &mut R,
        writer: &mut W,
        waiting: &mut VecDeque<String>,
    ) -> Result<Value> {
        match method {
            "wit" => Ok(json!({ "wit": WIT_CONTRACT })),
            "list_models" => {
                let provider = params.get("provider").and_then(Value::as_str);
                Ok(self.list_models(provider))
            }
            "add_custom_model" => {
                let alias = req_str(&params, "alias")?;
                let spec = req_str(&params, "spec")?;
                let ctx = params
                    .get("context_window")
                    .and_then(Value::as_u64)
                    .map(|v| v as usize);
                let notes = params
                    .get("notes")
                    .and_then(Value::as_str)
                    .map(String::from);
                self.add_custom_model(alias, spec, ctx, notes)
            }
            "inspect_model" => Ok(self.inspect_model(req_str(&params, "spec")?)),
            "estimate_cost" => {
                let spec = req_str(&params, "spec")?;
                let usage: TokenUsage = serde_json::from_value(
                    params.get("usage").cloned().unwrap_or_else(|| json!({})),
                )?;
                Ok(json!(self.estimate_cost(spec, usage)))
            }
            "register_tools" => {
                let defs: Vec<ToolDefinition> = serde_json::from_value(
                    params.get("tools").cloned().unwrap_or_else(|| json!([])),
                )?;
                Ok(json!(self.register_tools(defs)))
            }
            "upsert_tool" => {
                let def: ToolDefinition = serde_json::from_value(
                    params.get("tool").cloned().unwrap_or_else(|| json!({})),
                )?;
                Ok(json!(self.upsert_tool(def)))
            }
            "remove_tool" => Ok(json!(self.remove_tool(req_str(&params, "name")?))),
            "list_tools" => Ok(self.list_tools()),
            "search_tools" => {
                let query = req_str(&params, "query")?;
                let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(8) as usize;
                Ok(self.search_tools(query, limit))
            }
            "register_skill" => {
                let md = req_str(&params, "markdown")?;
                let fallback = params
                    .get("fallback_name")
                    .and_then(Value::as_str)
                    .unwrap_or("skill");
                self.register_skill(md, fallback)
            }
            "list_skills" => Ok(self.list_skills()),
            "remove_skill" => Ok(json!(self.remove_skill(req_str(&params, "name")?))),
            "render_skills_prompt_index" => Ok(json!(self.render_skills_prompt_index())),
            "match_skill_triggers" => {
                let prompt = req_str(&params, "prompt")?;
                let paths: Vec<String> = serde_json::from_value(
                    params.get("paths").cloned().unwrap_or_else(|| json!([])),
                )
                .unwrap_or_default();
                Ok(self.match_skill_triggers(prompt, &paths))
            }
            "search_skills" => {
                let query = req_str(&params, "query")?;
                let limit = params.get("limit").and_then(Value::as_u64).unwrap_or(8) as usize;
                Ok(self.search_skills(query, limit))
            }
            "normalize_request" => {
                let spec = req_str(&params, "spec")?;
                let req_val = params.get("request").cloned().unwrap_or_else(|| json!({}));
                let force_xml = params
                    .get("force_xml_tools")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.normalize_request(spec, req_val, force_xml)
            }
            "extract_xml" => {
                let raw = req_str(&params, "raw_text")?;
                let known: Option<Vec<String>> = params
                    .get("known_tools")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok());
                let parse_calls = params
                    .get("parse_tool_calls")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                Ok(self.extract_xml(raw, known, parse_calls))
            }
            "stream_filter_push" => Ok(self.stream_filter_push(req_str(&params, "chunk")?)),
            "stream_filter_finish" => Ok(self.stream_filter_finish()),
            "check_json" => {
                let schema = params
                    .get("schema")
                    .ok_or_else(|| anyhow!("missing schema"))?;
                let value = params.get("value").unwrap_or(&Value::Null);
                self.check_json(schema, value)
            }
            "export_markdown" => {
                let title = req_str(&params, "title")?;
                let messages: Vec<Message> = serde_json::from_value(
                    params.get("messages").cloned().unwrap_or_else(|| json!([])),
                )?;
                Ok(json!(self.export_markdown(title, &messages)))
            }
            "suggestion_request" => {
                let cursor: Cursor = serde_json::from_value(
                    params.get("cursor").cloned().unwrap_or_else(|| json!({})),
                )?;
                Ok(self.suggestion_request(cursor))
            }
            "read_suggestion" => {
                let cursor: Cursor = serde_json::from_value(
                    params.get("cursor").cloned().unwrap_or_else(|| json!({})),
                )?;
                let answer = req_str(&params, "answer")?;
                Ok(json!(self.read_suggestion(cursor, answer)))
            }
            "read_pdf" => {
                let b64 = req_str(&params, "bytes_base64")?;
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .map_err(|e| anyhow!("invalid base64 PDF payload: {e}"))?;
                self.read_pdf(&bytes)
            }
            "read_notebook" => self.read_notebook(req_str(&params, "notebook_json")?),
            "edit_notebook" => {
                let nb = params.get("notebook_json").and_then(Value::as_str);
                let cells = req_str(&params, "cells")?;
                Ok(json!(self.edit_notebook(nb, cells)?))
            }
            "get_state" => Ok(self.get_state()),
            "reset_state" => {
                self.reset_state();
                Ok(json!(true))
            }
            "execute_code" => {
                let code = req_str(&params, "code")?;
                let limits: WasiVmLimits = params
                    .get("limits")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                let policy: WasiToolPolicy = params
                    .get("policy")
                    .cloned()
                    .map(serde_json::from_value)
                    .transpose()?
                    .unwrap_or_default();
                let mut next_id = self.next_host_call_id;
                let report = self.execute_code(code, limits, &policy, |name, args| {
                    next_id += 1;
                    let call_id = format!("host_tool_{next_id}");
                    write_json_line(
                        writer,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": call_id,
                            "method": "host.call_tool",
                            "params": { "name": name, "args": args },
                        }),
                    )?;
                    let reply = loop {
                        let Some(line) = read_line(reader)? else {
                            bail!("host closed stdin while awaiting tool '{name}'");
                        };
                        let line = line?;
                        if line.trim().is_empty() {
                            continue;
                        }
                        let message: Value = serde_json::from_str(line.trim())?;
                        // A host may send its next requests without waiting for this one to end.
                        if message.get("method").is_some() {
                            waiting.push_back(line);
                            continue;
                        }
                        if message["id"] != call_id.as_str() {
                            bail!(
                                "expected the answer to {call_id}, but got one to {}",
                                message["id"]
                            );
                        }
                        break message;
                    };
                    if let Some(err) = reply.get("error") {
                        let msg = err
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("host tool error");
                        return Ok(VmToolOutput {
                            is_error: true,
                            content: msg.to_string(),
                        });
                    }
                    let result = reply.get("result").cloned().unwrap_or(Value::Null);
                    if let Ok(parsed) = serde_json::from_value::<VmToolOutput>(result.clone()) {
                        Ok(parsed)
                    } else if let Some(s) = result.as_str() {
                        Ok(VmToolOutput {
                            is_error: false,
                            content: s.to_string(),
                        })
                    } else {
                        Ok(VmToolOutput {
                            is_error: false,
                            content: result.to_string(),
                        })
                    }
                });
                self.next_host_call_id = next_id;
                Ok(serde_json::to_value(report?)?)
            }
            other => bail!("unknown method: {other}"),
        }
    }
}

fn req_str<'a>(params: &'a Value, key: &str) -> Result<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing string parameter '{key}'"))
}

/// The next line, which may not be text, or `None` at the end.
fn read_line<R: BufRead>(
    reader: &mut R,
) -> std::io::Result<Option<Result<String, std::string::FromUtf8Error>>> {
    let mut line = Vec::new();
    let read = reader.read_until(b'\n', &mut line)?;
    Ok((read > 0).then(|| String::from_utf8(line)))
}

fn parse_error(why: &dyn std::fmt::Display) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": Value::Null,
        "error": { "code": -32700, "message": format!("parse error: {why}") },
    })
}

fn write_json_line<W: Write>(writer: &mut W, value: &Value) -> std::io::Result<()> {
    serde_json::to_writer(&mut *writer, value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    writer.write_all(b"\n")?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn wasi_session_handles_catalog_tools_skills_and_sandbox_limits() {
        let mut s = WasiSession::new();
        assert!(!s.list_models(Some("gemini")).as_array().unwrap().is_empty());

        let count = s.upsert_tool(ToolDefinition {
            name: "lookup_ticket".into(),
            description: "Look up an internal customer support ticket".into(),
            parameters: json!({ "type": "object", "properties": { "id": { "type": "string" } } }),
        });
        assert_eq!(count, 1);
        let hits = s.search_tools("support ticket", 3);
        assert_eq!(hits[0]["name"], "lookup_ticket");

        let report = s
            .execute_code(
                r#"
                const res = tools.lookup_ticket({ id: "42" });
                state.last = res.content;
                return res.content;
                "#,
                WasiVmLimits::default(),
                &WasiToolPolicy {
                    allow_tools: Some(vec!["lookup_ticket".into()]),
                    deny_tools: Vec::new(),
                },
                |name, args| {
                    assert_eq!(name, "lookup_ticket");
                    Ok(VmToolOutput {
                        is_error: false,
                        content: format!("TICKET-{}", args["id"].as_str().unwrap_or("")),
                    })
                },
            )
            .unwrap();
        assert_eq!(report.return_value, json!("TICKET-42"));
        assert_eq!(s.get_state(), json!({ "last": "TICKET-42" }));

        // Policy denial aborts script and keeps state intact.
        let denied = s.execute_code(
            r#"state.last = "mutated"; tools.lookup_ticket({ id: "99" });"#,
            WasiVmLimits::default(),
            &WasiToolPolicy {
                allow_tools: None,
                deny_tools: vec!["lookup_ticket".into()],
            },
            |_n, _a| unreachable!("denied tool must not run"),
        );
        assert!(denied.unwrap_err().to_string().contains("POLICY_DENIED"));
        assert_eq!(s.get_state(), json!({ "last": "TICKET-42" }));

        // Output limit violation keeps state transactional.
        let too_big = s.execute_code(
            r#"state.last = "mutated"; let x = ""; for (let i = 0; i < 40; i++) { x = x + "aaaa"; } return x;"#,
            WasiVmLimits {
                max_output_bytes: Some(32),
                ..WasiVmLimits::default()
            },
            &WasiToolPolicy::default(),
            |_n, _a| unreachable!(),
        );
        assert!(too_big.unwrap_err().to_string().contains("LIMIT_EXCEEDED"));
        assert_eq!(s.get_state(), json!({ "last": "TICKET-42" }));

        s.reset_state();
        assert_eq!(s.get_state(), json!({}));
    }

    #[test]
    fn wasi_stdio_loop_supports_bidirectional_host_tool_callbacks() {
        let mut s = WasiSession::new();
        let mut input = [
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "register_tools",
                "params": {
                    "tools": [{
                        "name": "db_query",
                        "description": "Query host SQL database",
                        "parameters": { "type": "object" }
                    }]
                }
            })
            .to_string(),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "execute_code",
                "params": {
                    "code": "const rows = tools.db_query({ sql: 'SELECT 1' }); return rows.content;"
                }
            })
            .to_string(),
            // Simulated polyglot host reply to reverse `host.call_tool` RPC:
            json!({
                "jsonrpc": "2.0",
                "id": "host_tool_1",
                "result": { "is_error": false, "content": "[{\"one\":1}]" }
            })
            .to_string(),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "normalize_request",
                "params": {
                    "spec": "gemini/gemini-4-neon",
                    "request": {
                        "model": "gemini-4-neon",
                        "messages": [{ "role": "user", "parts": [{ "type": "text", "text": "hi" }] }],
                        "thinking_level": "max"
                    }
                }
            })
            .to_string(),
        ]
        .join("\n");
        input.push('\n');

        let mut output = Vec::new();
        s.run_stdio_loop(Cursor::new(input.as_bytes()), &mut output)
            .unwrap();

        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();

        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"], 1);
        // Reverse callback emitted to the polyglot host:
        assert_eq!(lines[1]["method"], "host.call_tool");
        assert_eq!(lines[1]["params"]["name"], "db_query");
        // Final completion report for request id 2:
        assert_eq!(lines[2]["id"], 2);
        assert_eq!(lines[2]["result"]["return_value"], "[{\"one\":1}]");
        // Normalized request for id 3:
        assert_eq!(lines[3]["id"], 3);
        assert_eq!(lines[3]["result"]["request"]["thinking_level"], "xhigh");
    }

    #[test]
    fn a_line_that_is_not_text_does_not_end_the_program() {
        let mut input = b"{\"id\": 1, \"method\": \"\xff\xfe\"}\n".to_vec();
        input.extend(b"{\"jsonrpc\": \"2.0\", \"id\": 2, \"method\": \"list_tools\"}\n");
        let mut output = Vec::new();
        WasiSession::new()
            .run_stdio_loop(Cursor::new(input), &mut output)
            .unwrap();
        let output = String::from_utf8(output).unwrap();
        let out: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(out.len(), 2, "{output}");
        assert_eq!(out[0]["error"]["code"], -32700);
        assert_eq!(out[1]["id"], 2);
        assert!(out[1].get("result").is_some(), "{output}");
    }

    #[test]
    fn requests_that_come_while_a_tool_runs_wait_for_their_turn() {
        let lines = [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "execute_code", "params": {
                "code": "state.a = tools.ask({}).content; return state.a;"
            }}),
            // Sent before the answer to the tool call
            json!({ "jsonrpc": "2.0", "id": 2, "method": "get_state" }),
            json!({ "jsonrpc": "2.0", "id": "host_tool_1", "result": { "is_error": false, "content": "51" } }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "list_tools" }),
        ];
        let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let mut output = Vec::new();
        let mut session = WasiSession::new();
        session
            .run_stdio_loop(std::io::Cursor::new(input), &mut output)
            .unwrap();
        let out: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let ids: Vec<&Value> = out.iter().map(|message| &message["id"]).collect();
        assert_eq!(
            ids,
            [&json!("host_tool_1"), &json!(1), &json!(2), &json!(3)]
        );
        assert_eq!(out[1]["result"]["return_value"], "51");
        assert_eq!(out[2]["result"]["a"], "51");
    }
}
