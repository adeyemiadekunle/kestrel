use kestrel_core::capabilities::{
    builtin_model_catalog, estimate_cost_usd, ModelCapabilities, ModelSpec, ProviderKind,
};
use kestrel_core::export::to_markdown;
use kestrel_core::normalize::prepare_request;
use kestrel_core::notebook::Notebook;
use kestrel_core::pdf;
use kestrel_core::react_xml::{extract_thinking_and_tool_calls, XmlStreamFilter};
use kestrel_core::schema::{check, check_schema};
use kestrel_core::shown::ShownFile;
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
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use wasm_bindgen::prelude::*;

const SUSPEND_SENTINEL: &str = "\0KESTREL_SUSPEND\0";
const DEFAULT_WASM_MAX_OUTPUT_BYTES: usize = 262_144;
const DEFAULT_WASM_MAX_STATE_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct WasmVmLimits {
    max_steps: Option<usize>,
    max_tool_calls: Option<usize>,
    max_output_bytes: Option<usize>,
    timeout_ms: Option<u64>,
    max_state_bytes: Option<usize>,
}

#[cfg(target_arch = "wasm32")]
fn now_ms() -> f64 {
    js_sys::Date::now()
}

#[cfg(not(target_arch = "wasm32"))]
fn now_ms() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

fn parse_wasm_limits(limits_json: Option<&str>) -> Result<(VmLimits, usize, usize), String> {
    let parsed: WasmVmLimits = match limits_json {
        Some(raw) if !raw.trim().is_empty() => {
            serde_json::from_str(raw).map_err(|e| format!("invalid limits JSON: {e}"))?
        }
        _ => WasmVmLimits::default(),
    };
    let mut limits = VmLimits::default();
    if let Some(v) = parsed.max_steps {
        limits.max_steps = v;
    }
    if let Some(v) = parsed.max_tool_calls {
        limits.max_tool_calls = v;
    }
    let max_output_bytes = parsed
        .max_output_bytes
        .unwrap_or(DEFAULT_WASM_MAX_OUTPUT_BYTES);
    limits.max_output_bytes = max_output_bytes;
    if let Some(ms) = parsed.timeout_ms {
        limits.timeout = Duration::from_millis(ms);
    }
    let max_state_bytes = parsed
        .max_state_bytes
        .unwrap_or(DEFAULT_WASM_MAX_STATE_BYTES);
    Ok((limits, max_output_bytes, max_state_bytes))
}

fn report_output_bytes(report: &VmExecutionReport) -> usize {
    let ret_bytes = serde_json::to_string(&report.return_value).map_or(0, |s| s.len());
    let log_bytes: usize = report.logs.iter().map(String::len).sum();
    ret_bytes.saturating_add(log_bytes)
}

fn classify_vm_error(message: &str) -> &'static str {
    if message.contains("fuel exhausted")
        || message.contains("exceeded max tool calls")
        || message.contains("exceeds ")
        || message.contains("nested too deeply")
        || message.contains("too large")
    {
        "LIMIT_EXCEEDED"
    } else if message.contains("timed out") {
        "TIMEOUT"
    } else {
        "EXECUTION_ERROR"
    }
}

fn parse_tool_output(raw: String) -> VmToolOutput {
    if let Ok(parsed) = serde_json::from_str::<VmToolOutput>(&raw) {
        parsed
    } else {
        VmToolOutput {
            is_error: false,
            content: raw,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CustomWasmModel {
    alias: String,
    spec: String,
    provider: ProviderKind,
    context_window: usize,
    notes: String,
}

fn read_cursor(json: &str) -> Result<Cursor, JsValue> {
    serde_json::from_str(json).map_err(|e| JsValue::from_str(&e.to_string()))
}

fn shown_json(shown: &ShownFile) -> String {
    serde_json::to_string(shown).unwrap_or_else(|_| "{}".into())
}

/// `StreamEvent` cannot be serialized itself: its text variants hold a bare string, which has no
/// place for the `type` tag. The filter only produces text and thinking.
fn stream_events_json(events: Vec<StreamEvent>) -> String {
    let events: Vec<Value> = events
        .into_iter()
        .filter_map(|event| match event {
            StreamEvent::TextDelta(text) => Some(json!({"type": "text_delta", "text": text})),
            StreamEvent::ThinkingDelta(text) => {
                Some(json!({"type": "thinking_delta", "text": text}))
            }
            _ => None,
        })
        .collect();
    Value::Array(events).to_string()
}

/// WebAssembly coding-agent harness instance for browser, Edge, and JS/TS apps.
///
/// Exposes:
/// - Curated 7-provider model catalog + user custom model registration
/// - Request normalization (`normalize_request`) for Gemini/OpenAI/Anthropic/Grok/NVIDIA/Meta/DeepSeek/OpenRouter
/// - Live `<think>` / `<tool_call>` / `<code_mode>` XML stream filtering & extraction
/// - Inverted-index Okapi BM25 + Regex tool discovery (`register_tools`, `search_tools`)
/// - Full TypeScript-tolerant `CodeModeVm` sandbox with JS callback tool execution (`execute_code`)
#[wasm_bindgen]
pub struct WasmHarness {
    tool_defs: Vec<ToolDefinition>,
    catalog: PortableToolCatalog,
    vm_state: BTreeMap<String, Value>,
    custom_models: Vec<CustomWasmModel>,
    skills: Vec<ParsedSkill>,
    skill_catalog: PortableSkillCatalog,
    xml_filter: XmlStreamFilter,
}

impl Default for WasmHarness {
    fn default() -> Self {
        Self::new()
    }
}

#[wasm_bindgen]
impl WasmHarness {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            tool_defs: Vec::new(),
            catalog: PortableToolCatalog::default(),
            vm_state: BTreeMap::new(),
            custom_models: Vec::new(),
            skills: Vec::new(),
            skill_catalog: PortableSkillCatalog::default(),
            xml_filter: XmlStreamFilter::default(),
        }
    }

    /// Returns JSON array of all curated + user-added models, optionally filtered by provider name.
    pub fn list_models(&self, provider_filter: Option<String>) -> String {
        let fk = provider_filter
            .as_deref()
            .and_then(ProviderKind::from_prefix);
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
        serde_json::to_string(&out).unwrap_or_else(|_| "[]".into())
    }

    /// Registers a custom user model alias in this WASM harness session.
    pub fn add_custom_model(
        &mut self,
        alias: &str,
        spec: &str,
        context_window: Option<usize>,
        notes: Option<String>,
    ) -> Result<String, JsValue> {
        let parsed = self.parse_spec(spec);
        let caps = ModelCapabilities::infer(&parsed);
        self.custom_models.retain(|m| m.alias != alias);
        let entry = CustomWasmModel {
            alias: alias.to_string(),
            spec: parsed.canonical_id(),
            provider: parsed.provider,
            context_window: context_window.unwrap_or(caps.context_window),
            notes: notes.unwrap_or_else(|| "User-added custom model".into()),
        };
        let rendered =
            serde_json::to_string(&entry).map_err(|e| JsValue::from_str(&e.to_string()))?;
        self.custom_models.push(entry);
        Ok(rendered)
    }

    fn parse_spec(&self, spec: &str) -> ModelSpec {
        let custom = self.custom_models.iter().find(|c| c.alias == spec);
        ModelSpec::parse(custom.map_or(spec, |c| c.spec.as_str()))
    }

    /// Estimates what one reply cost in US dollars, from list prices, for example to stop an agent
    /// at a spending limit. `usage_json` has `input_tokens` and `output_tokens`, and can have
    /// `cached_tokens`, `cache_write_tokens` and `cost_usd`, which is returned if the provider said
    /// it. Local models cost 0.
    pub fn estimate_cost(&self, spec: &str, usage_json: &str) -> Result<f64, JsValue> {
        let usage: TokenUsage =
            serde_json::from_str(usage_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
        Ok(estimate_cost_usd(&self.parse_spec(spec), &usage))
    }

    /// Checks a value against a JSON Schema, such as the arguments of a tool or an answer that has to
    /// have a certain shape. Returns what is wrong, one problem in each line, or nothing if it fits.
    pub fn check_json(
        &self,
        schema_json: &str,
        value_json: &str,
    ) -> Result<Option<String>, JsValue> {
        let read = |text: &str| {
            serde_json::from_str::<Value>(text).map_err(|e| JsValue::from_str(&e.to_string()))
        };
        let schema = read(schema_json)?;
        check_schema(&schema).map_err(|e| JsValue::from_str(&e))?;
        Ok(check(&schema, &read(value_json)?).err())
    }

    /// A conversation as a Markdown document, for people to read. `messages_json` has the messages of
    /// a request, as for `normalize_request`. It has all that the model read and ran, so it can hold
    /// keys if your messages do.
    pub fn export_markdown(&self, title: &str, messages_json: &str) -> Result<String, JsValue> {
        let messages: Vec<Message> =
            serde_json::from_str(messages_json).map_err(|e| JsValue::from_str(&e.to_string()))?;
        let user = |message: &Message| Some(message.text_content());
        Ok(to_markdown(title, &[], &messages, user))
    }

    /// What to ask a model for a suggestion at the cursor of an editor, as JSON. `cursor_json` has
    /// `before` and `after`, and can have a `path` and `others`, a list of `{"path", "text"}`. Send
    /// `prompt` and `suffix` to a model that fills gaps, or `instructions` and `question` to any
    /// other. Leave out files with keys yourself.
    pub fn suggestion_request(&self, cursor_json: &str) -> Result<String, JsValue> {
        let cursor = read_cursor(cursor_json)?.shortened();
        let request = json!({
            "prompt": cursor.prefix(),
            "suffix": cursor.after,
            "instructions": INSTRUCTIONS,
            "question": cursor.question(),
        });
        Ok(request.to_string())
    }

    /// What to insert at the cursor, of the answer of the model. Nothing if there is no use in it.
    pub fn read_suggestion(
        &self,
        cursor_json: &str,
        answer: &str,
    ) -> Result<Option<String>, JsValue> {
        Ok(read_cursor(cursor_json)?.suggestion(answer))
    }

    /// The text of a PDF file, as JSON: `{"text", "pictures": [{"line", "data"}]}`. Each page starts
    /// with a line such as `# Page 1 of 3`. A page that is only a picture, such as a scan, has a line
    /// that says so, and is in `pictures` with the number of that line and the picture as base64.
    pub fn read_pdf(&self, bytes: &[u8]) -> Result<String, JsValue> {
        let shown = pdf::read(bytes).map_err(|e| JsValue::from_str(&e))?;
        Ok(shown_json(&shown))
    }

    /// A Jupyter notebook with what its cells put out, for a model to read. The JSON is like that of
    /// `read_pdf`, and `edit_notebook` takes a changed version of the text.
    pub fn read_notebook(&self, notebook_json: &str) -> Result<String, JsValue> {
        let notebook = Notebook::parse(notebook_json).map_err(|e| JsValue::from_str(&e))?;
        Ok(shown_json(&notebook.shown()))
    }

    /// The JSON of a notebook with other cells. What did not change stays exactly as it was, and
    /// code that changed loses its outputs, which cannot be changed themselves. Without `notebook_json` it makes a new notebook. Each cell
    /// starts with a line `# %% cell 1 [code]`, or `# %% cell [markdown]` if it is new.
    pub fn edit_notebook(
        &self,
        notebook_json: Option<String>,
        cells: &str,
    ) -> Result<String, JsValue> {
        let notebook = match &notebook_json {
            Some(json) => Notebook::parse(json),
            None => Ok(Notebook::empty()),
        };
        let changed = notebook.and_then(|notebook| notebook.with_text(cells));
        changed.map_err(|e| JsValue::from_str(&e))
    }

    /// Inspects inferred behavioral capabilities for any `provider/model` spec.
    pub fn inspect_model(&self, spec: &str) -> String {
        let parsed = self.parse_spec(spec);
        let caps = ModelCapabilities::infer(&parsed);
        serde_json::to_string(&json!({
            "spec": parsed.canonical_id(),
            "provider": parsed.provider.as_str(),
            "base_url": parsed.provider.default_base_url(),
            "capabilities": caps,
            "thinking_levels": ThinkingLevel::of_model(&parsed),
        }))
        .unwrap_or_else(|_| "{}".into())
    }

    /// Replaces the registered tool catalog from a JSON array of `ToolDefinition` objects.
    pub fn register_tools(&mut self, tools_json: &str) -> Result<usize, JsValue> {
        let defs: Vec<ToolDefinition> = serde_json::from_str(tools_json)
            .map_err(|e| JsValue::from_str(&format!("invalid tools JSON: {e}")))?;
        let count = defs.len();
        self.tool_defs = defs.clone();
        self.catalog = PortableToolCatalog::build(defs);
        Ok(count)
    }

    /// Adds or updates a single `ToolDefinition` in the tool catalog, returning total tool count.
    pub fn upsert_tool(&mut self, tool_json: &str) -> Result<usize, JsValue> {
        let def: ToolDefinition = serde_json::from_str(tool_json)
            .map_err(|e| JsValue::from_str(&format!("invalid tool JSON: {e}")))?;
        if let Some(slot) = self.tool_defs.iter_mut().find(|t| t.name == def.name) {
            *slot = def;
        } else {
            self.tool_defs.push(def);
        }
        self.catalog = PortableToolCatalog::build(self.tool_defs.clone());
        Ok(self.tool_defs.len())
    }

    /// Removes a tool by name from the catalog, returning `true` if a tool was removed.
    pub fn remove_tool(&mut self, name: &str) -> bool {
        let before = self.tool_defs.len();
        self.tool_defs.retain(|t| t.name != name);
        let removed = self.tool_defs.len() < before;
        if removed {
            self.catalog = PortableToolCatalog::build(self.tool_defs.clone());
        }
        removed
    }

    /// Returns JSON array of all registered `ToolDefinition` objects.
    pub fn list_tools(&self) -> String {
        serde_json::to_string(&self.tool_defs).unwrap_or_else(|_| "[]".into())
    }

    /// Searches registered tools using Okapi BM25 or `regex:<pattern>`.
    pub fn search_tools(&self, query: &str, limit: usize) -> String {
        let hits = self.catalog.search(query, limit);
        serde_json::to_string(&hits).unwrap_or_else(|_| "[]".into())
    }

    /// Parses and registers a `SKILL.md` document in browser/Edge memory, returning JSON `ParsedSkill`.
    pub fn register_skill_markdown(
        &mut self,
        raw_markdown: &str,
        fallback_name: &str,
    ) -> Result<String, JsValue> {
        let parsed = parse_skill_markdown(raw_markdown, fallback_name);
        let key = parsed.frontmatter.name.to_ascii_lowercase();
        self.skills
            .retain(|s| s.frontmatter.name.to_ascii_lowercase() != key);
        let rendered =
            serde_json::to_string(&parsed).map_err(|e| JsValue::from_str(&e.to_string()))?;
        self.skills.push(parsed);
        let summaries = self
            .skills
            .iter()
            .map(|s| SkillSummary::from(&s.frontmatter))
            .collect();
        self.skill_catalog = PortableSkillCatalog::from_summaries(summaries);
        Ok(rendered)
    }

    /// Removes a registered skill by name (case-insensitive), returning `true` if removed.
    pub fn remove_skill(&mut self, name: &str) -> bool {
        let key = name.to_ascii_lowercase();
        let before = self.skills.len();
        self.skills
            .retain(|s| s.frontmatter.name.to_ascii_lowercase() != key);
        let removed = self.skills.len() < before;
        if removed {
            let summaries = self
                .skills
                .iter()
                .map(|s| SkillSummary::from(&s.frontmatter))
                .collect();
            self.skill_catalog = PortableSkillCatalog::from_summaries(summaries);
        }
        removed
    }

    /// Returns JSON array of all registered skill summaries.
    pub fn list_skills(&self) -> String {
        serde_json::to_string(self.skill_catalog.entries()).unwrap_or_else(|_| "[]".into())
    }

    /// Renders the compact `<available_skills>` progressive-disclosure prompt section.
    pub fn render_skills_prompt_index(&self) -> String {
        self.skill_catalog.render_prompt_index().unwrap_or_default()
    }

    /// Matches registered skill triggers and globs against a prompt and JSON array of paths.
    pub fn match_skill_triggers(&self, prompt: &str, paths_json: &str) -> String {
        let paths: Vec<String> = serde_json::from_str(paths_json).unwrap_or_default();
        let hits = self.skill_catalog.match_triggers(prompt, &paths);
        serde_json::to_string(&hits).unwrap_or_else(|_| "[]".into())
    }

    /// Searches registered skills by query string, returning JSON summaries.
    pub fn search_skills(&self, query: &str, limit: usize) -> String {
        let hits = self.skill_catalog.search(query, limit);
        serde_json::to_string(&hits).unwrap_or_else(|_| "[]".into())
    }

    /// Normalizes a `CompletionRequest` JSON payload for any target `provider/model` spec.
    pub fn normalize_request(
        &self,
        spec: &str,
        request_json: &str,
        force_xml_tools: bool,
    ) -> Result<String, JsValue> {
        let mut req: CompletionRequest = serde_json::from_str(request_json)
            .map_err(|e| JsValue::from_str(&format!("invalid CompletionRequest JSON: {e}")))?;
        let parsed = self.parse_spec(spec);
        // The nearest level that this model has.
        req.thinking_level = req
            .thinking_level
            .and_then(|level| level.for_model(&parsed));
        let caps = ModelCapabilities::infer(&parsed);
        let prep = prepare_request(&req, &caps, force_xml_tools);
        serde_json::to_string(&json!({
            "system_prompt": prep.system_prompt,
            "using_xml_tools": prep.using_xml_tools,
            "request": prep.request,
        }))
        .map_err(|e| JsValue::from_str(&e.to_string()))
    }

    /// Extracts `<think>`, `<tool_call>`, and `<code_mode>` blocks from raw model text.
    pub fn extract_xml(
        &self,
        raw_text: &str,
        known_tools_json: Option<String>,
        parse_tool_calls: bool,
    ) -> String {
        let known: Option<BTreeSet<String>> = known_tools_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
            .map(|v| v.into_iter().collect());
        let out = extract_thinking_and_tool_calls(raw_text, known.as_ref(), parse_tool_calls);
        serde_json::to_string(&json!({
            "visible_text": out.visible_text,
            "thinking_blocks": out.thinking_blocks,
            "tool_calls": out.tool_calls,
        }))
        .unwrap_or_else(|_| "{}".into())
    }

    /// Feeds a streamed text delta through the live XML tag filter and returns a JSON array of
    /// `{"type": "text_delta" | "thinking_delta", "text": string}`. Tool calls are left out; get
    /// them from the whole reply with `extract_xml`.
    pub fn stream_filter_push(&mut self, chunk: &str) -> String {
        stream_events_json(self.xml_filter.push(chunk))
    }

    /// Flushes buffered state from the live XML stream filter and resets it.
    pub fn stream_filter_finish(&mut self) -> String {
        let events = self.xml_filter.finish();
        self.xml_filter = XmlStreamFilter::default();
        stream_events_json(events)
    }

    /// Executes a TypeScript/JS Code Mode script in-browser inside `CodeModeVm`.
    ///
    /// `host_callback` is an optional JS function `(toolName: string, argsJson: string) => string`
    /// returning either a raw string or JSON `{"is_error": bool, "content": string}`.
    pub fn execute_code(
        &mut self,
        script: &str,
        host_callback: Option<js_sys::Function>,
        max_steps: Option<usize>,
    ) -> Result<String, JsValue> {
        struct JsVmHost<'a> {
            catalog: &'a PortableToolCatalog,
            state: &'a mut BTreeMap<String, Value>,
            cb: Option<js_sys::Function>,
        }

        impl<'a> VmHost for JsVmHost<'a> {
            fn call_tool(&mut self, name: &str, args: Value) -> anyhow::Result<VmToolOutput> {
                let Some(ref func) = self.cb else {
                    anyhow::bail!("no JS host_callback provided to handle tool '{name}'");
                };
                let args_str = serde_json::to_string(&args)?;
                let res = func
                    .call2(
                        &JsValue::NULL,
                        &JsValue::from_str(name),
                        &JsValue::from_str(&args_str),
                    )
                    .map_err(|e| anyhow::anyhow!("JS tool callback error: {e:?}"))?;
                let raw = res.as_string().unwrap_or_default();
                if let Ok(parsed) = serde_json::from_str::<VmToolOutput>(&raw) {
                    Ok(parsed)
                } else {
                    Ok(VmToolOutput {
                        is_error: false,
                        content: raw,
                    })
                }
            }

            fn search_tools(&self, query: &str, limit: usize) -> Vec<VmToolSearchHit> {
                self.catalog.search(query, limit)
            }

            fn load_state(&self) -> BTreeMap<String, Value> {
                self.state.clone()
            }

            fn save_state(&mut self, state: BTreeMap<String, Value>) {
                *self.state = state;
            }
        }

        let mut limits = VmLimits::default();
        if let Some(ms) = max_steps {
            limits.max_steps = ms;
        }
        let mut host = JsVmHost {
            catalog: &self.catalog,
            state: &mut self.vm_state,
            cb: host_callback,
        };
        let report = CodeModeVm::execute(script, &mut host, limits)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;
        serde_json::to_string(&report).map_err(|e| JsValue::from_str(&e.to_string()))
    }

    /// Executes a TypeScript/JS Code Mode script in `CodeModeVm` with full sandbox limits,
    /// wall-clock timeout, cancellation checks, and async suspend/replay support.
    ///
    /// `state_json` is the `state` that the script begins with, instead of that of the session. The
    /// rounds of one replayed script have to begin alike, also if another script ends in between.
    ///
    /// Returns a JSON envelope with one of three statuses:
    /// - `{"status": "completed", "report": VmExecutionReport}`
    /// - `{"status": "suspended", "calls": [{"name": string, "args": any}]}`
    /// - `{"status": "error", "code": string, "message": string}`
    pub fn execute_code_with_options(
        &mut self,
        script: &str,
        host_callback: Option<js_sys::Function>,
        parallel_callback: Option<js_sys::Function>,
        limits_json: Option<String>,
        cancel_check: Option<js_sys::Function>,
        state_json: Option<String>,
    ) -> Result<String, JsValue> {
        let (limits, max_output_bytes, max_state_bytes) =
            match parse_wasm_limits(limits_json.as_deref()) {
                Ok(v) => v,
                Err(message) => {
                    return Ok(json!({
                        "status": "error",
                        "code": "VALIDATION_ERROR",
                        "message": message,
                    })
                    .to_string());
                }
            };

        let given_state: Option<BTreeMap<String, Value>> =
            match state_json.as_deref().map(serde_json::from_str).transpose() {
                Ok(state) => state,
                Err(e) => {
                    return Ok(json!({
                        "status": "error",
                        "code": "VALIDATION_ERROR",
                        "message": format!("invalid state JSON: {e}"),
                    })
                    .to_string());
                }
            };

        if let Some(ref check) = cancel_check {
            if check
                .call0(&JsValue::NULL)
                .ok()
                .is_some_and(|v| v.is_truthy())
            {
                return Ok(json!({
                    "status": "error",
                    "code": "ABORTED",
                    "message": "CodeMode VM execution was aborted",
                })
                .to_string());
            }
        }

        struct OptionsVmHost<'a> {
            catalog: &'a PortableToolCatalog,
            state: &'a BTreeMap<String, Value>,
            pending_state: Option<BTreeMap<String, Value>>,
            cb: Option<js_sys::Function>,
            parallel_cb: Option<js_sys::Function>,
            cancel_check: Option<js_sys::Function>,
            started_ms: f64,
            timeout_ms: f64,
            max_state_bytes: usize,
            suspended: Option<Vec<(String, Value)>>,
            cancelled: Cell<bool>,
            timed_out: Cell<bool>,
            state_limit_error: Option<String>,
        }

        impl OptionsVmHost<'_> {
            fn check_cancel_or_timeout(&self) -> bool {
                if self.suspended.is_some() || self.cancelled.get() || self.timed_out.get() {
                    return true;
                }
                if let Some(ref check) = self.cancel_check {
                    if check
                        .call0(&JsValue::NULL)
                        .ok()
                        .is_some_and(|v| v.is_truthy())
                    {
                        self.cancelled.set(true);
                        return true;
                    }
                }
                if (now_ms() - self.started_ms) >= self.timeout_ms {
                    self.timed_out.set(true);
                    return true;
                }
                false
            }
        }

        impl VmHost for OptionsVmHost<'_> {
            fn call_tool(&mut self, name: &str, args: Value) -> anyhow::Result<VmToolOutput> {
                if self.check_cancel_or_timeout() {
                    return Err(vm_abort("CodeMode VM execution interrupted"));
                }
                let Some(ref func) = self.cb else {
                    anyhow::bail!("no JS host_callback provided to handle tool '{name}'");
                };
                let args_str = serde_json::to_string(&args)?;
                let res = func
                    .call2(
                        &JsValue::NULL,
                        &JsValue::from_str(name),
                        &JsValue::from_str(&args_str),
                    )
                    .map_err(|e| anyhow::anyhow!("JS tool callback error: {e:?}"))?;
                let raw = res.as_string().unwrap_or_default();
                if raw == SUSPEND_SENTINEL {
                    self.suspended = Some(vec![(name.to_string(), args)]);
                    return Err(vm_abort("CodeMode VM suspended for async tool call"));
                }
                Ok(parse_tool_output(raw))
            }

            fn call_tools_parallel(&mut self, specs: Vec<(String, Value)>) -> Vec<VmToolOutput> {
                if self.check_cancel_or_timeout() {
                    return Vec::new();
                }
                if let Some(ref func) = self.parallel_cb {
                    let payload: Vec<Value> = specs
                        .iter()
                        .map(|(name, args)| json!({ "name": name, "args": args }))
                        .collect();
                    let specs_json =
                        serde_json::to_string(&payload).unwrap_or_else(|_| "[]".into());
                    match func.call1(&JsValue::NULL, &JsValue::from_str(&specs_json)) {
                        Ok(res) => {
                            let raw = res.as_string().unwrap_or_default();
                            if raw == SUSPEND_SENTINEL {
                                self.suspended = Some(specs);
                                return Vec::new();
                            }
                            if let Ok(parsed) = serde_json::from_str::<Vec<VmToolOutput>>(&raw) {
                                return parsed;
                            }
                            return specs
                                .into_iter()
                                .map(|_| VmToolOutput {
                                    is_error: true,
                                    content: "invalid JSON from JS parallel_callback".into(),
                                })
                                .collect();
                        }
                        Err(e) => {
                            let msg = format!("JS parallel callback error: {e:?}");
                            return specs
                                .into_iter()
                                .map(|_| VmToolOutput {
                                    is_error: true,
                                    content: msg.clone(),
                                })
                                .collect();
                        }
                    }
                }
                let mut out = Vec::with_capacity(specs.len());
                for (name, args) in specs {
                    match self.call_tool(&name, args) {
                        Ok(res) => out.push(res),
                        Err(e) => {
                            if self.suspended.is_some()
                                || self.cancelled.get()
                                || self.timed_out.get()
                            {
                                return Vec::new();
                            }
                            out.push(VmToolOutput {
                                is_error: true,
                                content: e.to_string(),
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
                        "CodeMode VM state size ({bytes} bytes) exceeds max_state_bytes ({})",
                        self.max_state_bytes
                    ));
                    return;
                }
                self.pending_state = Some(state);
            }

            fn elapsed_us(&self) -> u128 {
                ((now_ms() - self.started_ms).max(0.0) * 1000.0) as u128
            }

            fn is_timed_out(&self, _timeout: Duration) -> bool {
                self.check_cancel_or_timeout()
            }
        }

        let timeout_ms = limits.timeout.as_secs_f64() * 1000.0;
        let mut host = OptionsVmHost {
            catalog: &self.catalog,
            state: given_state.as_ref().unwrap_or(&self.vm_state),
            pending_state: None,
            cb: host_callback,
            parallel_cb: parallel_callback,
            cancel_check,
            started_ms: now_ms(),
            timeout_ms,
            max_state_bytes,
            suspended: None,
            cancelled: Cell::new(false),
            timed_out: Cell::new(false),
            state_limit_error: None,
        };

        match CodeModeVm::execute(script, &mut host, limits) {
            Ok(report) => {
                if let Some(message) = host.state_limit_error.take() {
                    return Ok(json!({
                        "status": "error",
                        "code": "LIMIT_EXCEEDED",
                        "message": message,
                    })
                    .to_string());
                }
                let out_bytes = report_output_bytes(&report);
                if out_bytes > max_output_bytes {
                    let message = format!(
                        "CodeMode VM output ({out_bytes} bytes) exceeds limit ({max_output_bytes})"
                    );
                    return Ok(json!({
                        "status": "error",
                        "code": "LIMIT_EXCEEDED",
                        "message": message,
                    })
                    .to_string());
                }
                if let Some(next_state) = host.pending_state.take() {
                    self.vm_state = next_state;
                }
                serde_json::to_string(&json!({
                    "status": "completed",
                    "report": report,
                }))
                .map_err(|e| JsValue::from_str(&e.to_string()))
            }
            Err(err) => {
                if let Some(calls) = host.suspended.take() {
                    let calls_json: Vec<Value> = calls
                        .into_iter()
                        .map(|(name, args)| json!({ "name": name, "args": args }))
                        .collect();
                    return Ok(json!({
                        "status": "suspended",
                        "calls": calls_json,
                    })
                    .to_string());
                }
                if host.cancelled.get() {
                    return Ok(json!({
                        "status": "error",
                        "code": "ABORTED",
                        "message": "CodeMode VM execution was aborted",
                    })
                    .to_string());
                }
                if host.timed_out.get() {
                    let message = format!("CodeMode VM timed out after {}ms", timeout_ms as u64);
                    return Ok(json!({
                        "status": "error",
                        "code": "TIMEOUT",
                        "message": message,
                    })
                    .to_string());
                }
                let message = err.to_string();
                let code = classify_vm_error(&message);
                Ok(json!({
                    "status": "error",
                    "code": code,
                    "message": message,
                })
                .to_string())
            }
        }
    }

    /// Returns the persistent VM `state` object as JSON.
    pub fn get_vm_state(&self) -> String {
        serde_json::to_string(&self.vm_state).unwrap_or_else(|_| "{}".into())
    }

    /// Clears the persistent VM `state` object for this harness session.
    pub fn reset_vm_state(&mut self) {
        self.vm_state.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_is_suggested_at_the_cursor() {
        let h = WasmHarness::new();
        let cursor = r#"{"path": "a.js", "before": "const x = ", "after": ";\n"}"#;
        let asked = h.suggestion_request(cursor).unwrap();
        let asked: Value = serde_json::from_str(&asked).unwrap();
        assert_eq!(
            (&asked["prompt"], &asked["suffix"]),
            (&json!("const x = "), &json!(";\n"))
        );
        assert!(asked["question"]
            .as_str()
            .unwrap()
            .contains("const x = <cursor/>;"));
        let found = h.read_suggestion(cursor, "```js\nb();\n```").unwrap();
        assert_eq!(found.as_deref(), Some("b()"));
        assert_eq!(h.read_suggestion(cursor, " ").unwrap(), None);
    }

    #[test]
    fn wasm_harness_lists_curated_models_and_adds_custom_model() {
        let mut h = WasmHarness::new();
        let all: Value = serde_json::from_str(&h.list_models(None)).unwrap();
        assert!(all.as_array().unwrap().len() >= 20);

        let gem: Value = serde_json::from_str(&h.list_models(Some("gemini".into()))).unwrap();
        assert!(gem
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["provider"] == "gemini"));

        let added = h
            .add_custom_model("my-web-llm", "compatible/qwen3-32b", Some(65_536), None)
            .unwrap();
        assert!(added.contains("my-web-llm"));
        let inspected: Value = serde_json::from_str(&h.inspect_model("my-web-llm")).unwrap();
        assert_eq!(inspected["provider"], "compatible");
        assert_eq!(
            inspected["thinking_levels"],
            json!(["low", "medium", "high"])
        );

        let mut request = serde_json::to_value(CompletionRequest::new("m", Vec::new())).unwrap();
        request["thinking_level"] = json!("max");
        let level = |request: &Value| {
            let done = h.normalize_request("gemini/gemini-4-neon", &request.to_string(), false);
            let done: Value = serde_json::from_str(&done.unwrap()).unwrap();
            done["request"]["thinking_level"].clone()
        };
        assert_eq!(level(&request), "xhigh");
        // Requests of older pages do not have it.
        request.as_object_mut().unwrap().remove("thinking_level");
        assert_eq!(level(&request), Value::Null);

        let said = json!([
            { "role": "user", "parts": [{ "type": "text", "text": "Hi" }] },
            { "role": "assistant", "parts": [{ "type": "text", "text": "Hello." }] },
        ]);
        assert_eq!(
            h.export_markdown("Hi", &said.to_string()).unwrap(),
            "# Hi\n\n## You\n\nHi\n\n## Kestrel\n\nHello.\n"
        );

        let schema = r#"{ "type": "object", "required": ["title"] }"#;
        assert_eq!(h.check_json(schema, r#"{ "title": 1 }"#).unwrap(), None);
        let wrong = h.check_json(schema, "{}").unwrap().unwrap();
        assert_eq!(wrong, r#"the value needs "title""#);

        let cost = |spec: &str, usage: Value| h.estimate_cost(spec, &usage.to_string()).unwrap();
        let usage = json!({ "input_tokens": 1000, "output_tokens": 1000 });
        assert!(cost("openai/gpt-6.2-sol", usage.clone()) > 0.0);
        assert_eq!(
            cost("azure/gpt-6.2-sol@ours", usage.clone()),
            cost("openai/gpt-6.2-sol", usage)
        );
        for cloud in ["bedrock", "vertex", "azure"] {
            let models: Value = serde_json::from_str(&h.list_models(Some(cloud.into()))).unwrap();
            assert!(models[0]["context_window"].as_u64().unwrap() > 900_000);
        }
        let told = json!({ "input_tokens": 1, "output_tokens": 1, "cost_usd": 0.5 });
        assert_eq!(cost("my-web-llm", told), 0.5);
    }

    #[test]
    fn notebooks_can_be_read_and_changed() {
        let h = WasmHarness::new();
        let cells = "# %% cell [code]\nprint(1)\n";
        let made = h.edit_notebook(None, cells).unwrap();
        let shown = "# %% cell 1 [code]\nprint(1)\n";
        let read: Value = serde_json::from_str(&h.read_notebook(&made).unwrap()).unwrap();
        assert_eq!(read, json!({ "text": shown, "pictures": [] }));
        let same = h.edit_notebook(Some(made.clone()), shown).unwrap();
        assert_eq!(same, made);
    }

    #[test]
    fn wasm_harness_executes_codemode_and_bm25_search() {
        let mut h = WasmHarness::new();
        let tools_json = json!([
            {
                "name": "read_buffer",
                "description": "Read active editor buffer in browser",
                "parameters": {"type": "object", "properties": {"path": {"type": "string"}}}
            },
            {
                "name": "search_docs",
                "description": "Search API documentation",
                "parameters": {"type": "object", "properties": {"query": {"type": "string"}}}
            }
        ])
        .to_string();
        assert_eq!(h.register_tools(&tools_json).unwrap(), 2);
        let hits: Value = serde_json::from_str(&h.search_tools("editor buffer", 3)).unwrap();
        assert_eq!(hits[0]["name"], "read_buffer");

        let rep_json = h
            .execute_code(
                r#"
let found = search_tools("editor buffer", 2);
state.lastFound = found[0].name;
return { top: found[0].name, count: [1, 2, 3].reduce((a, b) => a + b, 0) };
"#,
                None,
                None,
            )
            .unwrap();
        let rep: Value = serde_json::from_str(&rep_json).unwrap();
        assert_eq!(rep["return_value"]["top"], "read_buffer");
        assert_eq!(rep["return_value"]["count"], 6);
        assert!(h.get_vm_state().contains("read_buffer"));
    }

    #[test]
    fn stream_filter_returns_the_text_it_filtered() {
        let mut h = WasmHarness::new();
        let mut events = Vec::new();
        for chunk in [
            "Hi <thi",
            "nk>hm</think>there <tool_call>{\"name\":",
            "\"x\"}</tool_call> bye",
        ] {
            let out: Vec<Value> = serde_json::from_str(&h.stream_filter_push(chunk)).unwrap();
            events.extend(out);
        }
        let rest: Vec<Value> = serde_json::from_str(&h.stream_filter_finish()).unwrap();
        events.extend(rest);
        let joined = |kind: &str| -> String {
            events
                .iter()
                .filter(|e| e["type"] == kind)
                .map(|e| e["text"].as_str().unwrap())
                .collect()
        };
        assert_eq!(joined("text_delta"), "Hi there  bye");
        assert_eq!(joined("thinking_delta"), "hm");
    }

    #[test]
    fn wasm_harness_registers_and_matches_portable_skills() {
        let mut h = WasmHarness::new();
        let raw = "---\nname: web-perf\ndescription: Audit browser bundle performance\nglobs: [\"**/*.ts\"]\ntriggers: [lighthouse]\ntags: [perf, web]\n---\nAvoid layout thrashing.\n";
        let reg = h.register_skill_markdown(raw, "fallback").unwrap();
        assert!(reg.contains("web-perf"));
        assert!(h.list_skills().contains("web-perf"));
        assert!(h
            .render_skills_prompt_index()
            .contains("<available_skills>"));
        assert!(h
            .match_skill_triggers("check app", r#"["src/index.ts"]"#)
            .contains("web-perf"));
        assert!(h.search_skills("bundle", 5).contains("web-perf"));
        assert!(h.remove_skill("WEB-PERF"));
        assert!(!h.remove_skill("web-perf"));
        assert_eq!(h.list_skills(), "[]");

        let tool_json = json!({
            "name": "ping_service",
            "description": "Ping an external HTTP service",
            "parameters": { "type": "object", "properties": {} }
        })
        .to_string();
        assert_eq!(h.upsert_tool(&tool_json).unwrap(), 1);
        assert!(h.list_tools().contains("ping_service"));
        assert!(h.remove_tool("ping_service"));
        assert!(!h.remove_tool("ping_service"));
        assert_eq!(h.list_tools(), "[]");
    }

    #[test]
    fn execute_code_with_options_enforces_limits_and_resets_state() {
        let mut h = WasmHarness::new();

        let ok_raw = h
            .execute_code_with_options(
                r#"state.count = 42; return { ok: true, n: state.count };"#,
                None,
                None,
                Some(r#"{"max_steps": 5000, "max_state_bytes": 1024}"#.into()),
                None,
                None,
            )
            .unwrap();
        let ok: Value = serde_json::from_str(&ok_raw).unwrap();
        assert_eq!(ok["status"], "completed");
        assert_eq!(ok["report"]["return_value"], json!({ "ok": true, "n": 42 }));
        assert_eq!(h.get_vm_state(), r#"{"count":42}"#);

        let fuel_raw = h
            .execute_code_with_options(
                r#"let x = 0; while (true) { x += 1; }"#,
                None,
                None,
                Some(r#"{"max_steps": 200}"#.into()),
                None,
                None,
            )
            .unwrap();
        let fuel: Value = serde_json::from_str(&fuel_raw).unwrap();
        assert_eq!(fuel["status"], "error");
        assert_eq!(fuel["code"], "LIMIT_EXCEEDED");

        let out_raw = h
            .execute_code_with_options(
                r#"state.count = 99; let s = ""; for (let i = 0; i < 40; i++) { s = s + "aaaa"; } return s;"#,
                None,
                None,
                Some(r#"{"max_output_bytes": 64}"#.into()),
                None,
                None,
            )
            .unwrap();
        let out: Value = serde_json::from_str(&out_raw).unwrap();
        assert_eq!(out["status"], "error");
        assert_eq!(out["code"], "LIMIT_EXCEEDED");
        // State stays transactional when output exceeds limit.
        assert_eq!(h.get_vm_state(), r#"{"count":42}"#);

        let state_raw = h
            .execute_code_with_options(
                r#"let s = ""; for (let i = 0; i < 40; i++) { s = s + "xxxx"; } state.big = s; return true;"#,
                None,
                None,
                Some(r#"{"max_state_bytes": 64}"#.into()),
                None,
                None,
            )
            .unwrap();
        let state_err: Value = serde_json::from_str(&state_raw).unwrap();
        assert_eq!(state_err["status"], "error");
        assert_eq!(state_err["code"], "LIMIT_EXCEEDED");
        assert_eq!(h.get_vm_state(), r#"{"count":42}"#);

        let bad_limits_raw = h
            .execute_code_with_options("return 1;", None, None, Some("{bad".into()), None, None)
            .unwrap();
        let bad_limits: Value = serde_json::from_str(&bad_limits_raw).unwrap();
        assert_eq!(bad_limits["status"], "error");
        assert_eq!(bad_limits["code"], "VALIDATION_ERROR");

        // A script that is replayed begins with the state it is given, and not with the newest.
        let given_raw = h
            .execute_code_with_options(
                "state.count += 1; return state.count;",
                None,
                None,
                None,
                None,
                Some(r#"{"count":7}"#.into()),
            )
            .unwrap();
        let given: Value = serde_json::from_str(&given_raw).unwrap();
        assert_eq!(given["report"]["return_value"], 8);
        assert_eq!(h.get_vm_state(), r#"{"count":8}"#);

        h.reset_vm_state();
        assert_eq!(h.get_vm_state(), "{}");
    }
}
