use crate::llm::transport::{DefaultHttpTransport, HttpTransport};
use crate::llm::types::ToolDefinition;
use crate::paths::PathExt;
use crate::policy::ActionKind;
use crate::process::run_captured;
use crate::tools::{truncate_keeping_all, Tool, ToolContext, ToolOutput};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Declarative user-defined tool registered in `harness.toml` (`[[custom_tools]]`)
/// or via `harness tools add`, backed by either a sandboxed shell command or an HTTP webhook.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CustomToolConfig {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub http_url: Option<String>,
    #[serde(default)]
    pub http_method: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default)]
    pub parameters: Option<Value>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub expose_directly: bool,
    /// Shell command timeout in seconds (default 120, max 600).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    /// Optional plugin root directory for resolving bundled script paths (set at load time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin_root: Option<PathBuf>,
}

impl CustomToolConfig {
    pub fn kind_label(&self) -> &'static str {
        if self.http_url.is_some() {
            "custom:http"
        } else {
            "custom:shell"
        }
    }

    pub fn build_tool(&self) -> Option<Arc<dyn Tool>> {
        if self.command.is_some() || self.http_url.is_some() {
            Some(Arc::new(DeclarativeUserTool {
                cfg: self.clone(),
                transport: Arc::new(DefaultHttpTransport),
            }))
        } else {
            None
        }
    }
}

pub struct DeclarativeUserTool {
    cfg: CustomToolConfig,
    transport: Arc<dyn HttpTransport>,
}

impl DeclarativeUserTool {
    pub fn with_transport(cfg: CustomToolConfig, transport: Arc<dyn HttpTransport>) -> Self {
        Self { cfg, transport }
    }
}

/// Puts the arguments in place of their `{{names}}`. In one go, so that a name inside of an argument
/// stays a part of that argument.
fn fill(template: &str, args: &Value, written: impl Fn(&str, &str) -> String) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(at) = rest.find("{{") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let name = rest[2..].find("}}").map(|end| &rest[2..2 + end]);
        match name.and_then(|name| Some((name, args.get(name)?))) {
            Some((name, value)) => {
                let value = match value {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                out.push_str(&written(&out, &value));
                rest = &rest[name.len() + 4..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn fill_command(template: &str, args: &Value) -> String {
    // Inside of these, quotes begin anew, so they are not looked at.
    let is_nested = ["$(", "`", "<<"]
        .iter()
        .any(|start| template.contains(start));
    fill(template, args, |before, value| {
        let value = shell_single_quote(value);
        match open_quote(before).filter(|_| !is_nested) {
            // `"{{name}}"` would otherwise have the quotes in it, and run what is in a `$(…)`.
            Some(quote) => format!("{quote}{value}{quote}"),
            None => value,
        }
    })
}

/// The quote that is still open at the end of this part of a command.
fn open_quote(command: &str) -> Option<char> {
    let mut open = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match (open, c) {
            (None | Some('"'), '\\') => {
                chars.next();
            }
            (None, '"' | '\'') => open = Some(c),
            (Some(quote), c) if quote == c => open = None,
            _ => {}
        }
    }
    open
}

/// The address with the arguments in it. They cannot lead to another place than the one that the
/// user wrote, unless the address begins with one.
fn fill_address(template: &str, args: &Value) -> Result<String, String> {
    let address = fill(template, args, |before, value| match before {
        "" => value.to_string(),
        _ => crate::mcp::oauth::percent_encode(value),
    });
    let goes_up = |address: &str| {
        let path = address.split(['?', '#']).next().unwrap_or_default();
        path.split('/')
            .filter(|part| matches!(*part, "." | ".."))
            .count()
    };
    if !template.starts_with("{{") && goes_up(&address) > goes_up(template) {
        return Err(
            "an argument may not be `.` or `..` here, as it leads to another address".into(),
        );
    }
    Ok(address)
}

pub(crate) fn shell_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// Resolves `{{plugin_root}}` placeholders and relative script paths bundled inside `plugin_root`
/// before argument interpolation, while strictly confining resolved paths within `plugin_root`.
pub(crate) fn resolve_plugin_command_template(cmd_tmpl: &str, plugin_root: &Path) -> String {
    let root_canon = plugin_root
        .canonical()
        .unwrap_or_else(|_| plugin_root.to_path_buf());
    let root_quoted = shell_single_quote(&root_canon.slashed());
    let with_root = cmd_tmpl.replace("{{plugin_root}}", &root_quoted);

    let mut out = String::with_capacity(with_root.len());
    let mut chars = with_root.char_indices().peekable();
    while let Some(&(start, ch)) = chars.peek() {
        if ch.is_whitespace() {
            out.push(ch);
            chars.next();
            continue;
        }
        // Resolve bundled relative script paths inside single- or double-quoted segments too,
        // preserving quotes verbatim when the quoted string is not a confined plugin file.
        if ch == '\'' || ch == '"' {
            let quote = ch;
            chars.next();
            let mut end = with_root.len();
            let mut closed = false;
            for (idx, c) in chars.by_ref() {
                if c == quote {
                    end = idx + c.len_utf8();
                    closed = true;
                    break;
                }
            }
            let raw_seg = &with_root[start..end];
            if closed && raw_seg.len() >= 2 {
                let inner = &raw_seg[1..raw_seg.len() - 1];
                let should_resolve_quoted = !inner.is_empty()
                    && !inner.starts_with('-')
                    && !inner.starts_with('$')
                    && !inner.contains("{{")
                    && (inner.starts_with("./") || inner.contains('/') || inner.contains('\\'))
                    && !Path::new(inner).is_absolute();
                if should_resolve_quoted {
                    if let Ok(canon) = root_canon.join(inner).canonical() {
                        if canon.starts_with(&root_canon) && canon.is_file() {
                            out.push_str(&shell_single_quote(&canon.slashed()));
                            continue;
                        }
                    }
                }
            }
            out.push_str(raw_seg);
            continue;
        }
        let mut end = with_root.len();
        while let Some(&(idx, c)) = chars.peek() {
            if c.is_whitespace() {
                end = idx;
                break;
            }
            chars.next();
        }
        let tok = &with_root[start..end];
        let should_resolve = !tok.is_empty()
            && !tok.starts_with('-')
            && !tok.starts_with('$')
            && !tok.contains("{{")
            && (tok.starts_with("./") || tok.contains('/') || tok.contains('\\'))
            && !Path::new(tok).is_absolute();
        if should_resolve {
            if let Ok(canon) = root_canon.join(tok).canonical() {
                if canon.starts_with(&root_canon) && canon.is_file() {
                    out.push_str(&shell_single_quote(&canon.slashed()));
                    continue;
                }
            }
        }
        out.push_str(tok);
    }
    out
}

impl Tool for DeclarativeUserTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.cfg.name.clone(),
            description: self.cfg.description.clone(),
            parameters: self.cfg.parameters.clone().unwrap_or_else(|| {
                json!({
                    "type": "object",
                    "additionalProperties": true
                })
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        self.cfg.read_only
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        if !self.cfg.read_only && ctx.policy.mode == crate::policy::PermissionMode::ReadOnly {
            return ToolOutput::err(format!(
                "custom tool '{}' is not marked read_only and is blocked in read-only mode",
                self.cfg.name
            ));
        }
        if let Some(ref url_tmpl) = self.cfg.http_url {
            if !self.cfg.read_only {
                if let Err(e) = ctx
                    .policy
                    .check_action(&ActionKind::ExternalTool(self.cfg.name.clone()))
                {
                    return ToolOutput::err(e.to_string());
                }
            }
            let url = match fill_address(url_tmpl, &args) {
                Ok(url) => url,
                Err(why) => return ToolOutput::err(why),
            };
            let method = self
                .cfg
                .http_method
                .as_deref()
                .unwrap_or("POST")
                .to_ascii_uppercase();
            let mut hdrs: Vec<(String, String)> =
                vec![("Content-Type".into(), "application/json".into())];
            for (k, v) in &self.cfg.headers {
                hdrs.push((k.clone(), fill(v, &args, |_, value| value.into())));
            }
            let hdr_refs: Vec<(&str, &str)> =
                hdrs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let body_bytes = if method == "GET" || method == "HEAD" {
                None
            } else {
                Some(serde_json::to_vec(&args).unwrap_or_default())
            };
            return match self
                .transport
                .send(&method, &url, &hdr_refs, body_bytes.as_deref(), 60)
            {
                Ok(resp) => {
                    let body = String::from_utf8_lossy(&resp.body).to_string();
                    if resp.status >= 400 {
                        ToolOutput::err(format!("HTTP {}: {}", resp.status, body))
                    } else {
                        ToolOutput::ok(body)
                    }
                }
                Err(e) => {
                    ToolOutput::err(format!("custom HTTP tool `{}` failed: {e}", self.cfg.name))
                }
            };
        }

        if let Some(ref cmd_tmpl) = self.cfg.command {
            let resolved_tmpl = match &self.cfg.plugin_root {
                Some(root) => resolve_plugin_command_template(cmd_tmpl, root),
                None => cmd_tmpl.clone(),
            };
            let cmd_str = fill_command(&resolved_tmpl, &args);
            // Tools the user declared `read_only` skip approval, like the built-in read tools.
            if !self.cfg.read_only {
                if let Err(e) = ctx
                    .policy
                    .check_action(&ActionKind::ShellCommand(cmd_str.clone()))
                {
                    return ToolOutput::err(e.to_string());
                }
            }
            let mut cmd = match ctx
                .policy
                .shell(&cmd_str, &ctx.policy.canonical_root, false)
            {
                Ok(c) => c,
                Err(e) => return ToolOutput::err(format!("sandbox setup failed: {e}")),
            };
            let args_json = serde_json::to_string(&args).unwrap_or_else(|_| "{}".into());
            cmd.env("KESTREL_TOOL_ARGS_JSON", &args_json);
            cmd.env("KESTREL_WORKSPACE_ROOT", &ctx.policy.canonical_root);
            if let Some(ref root) = self.cfg.plugin_root {
                cmd.env("KESTREL_PLUGIN_ROOT", root);
            }
            if let Some(obj) = args.as_object() {
                for (k, v) in obj {
                    let normalized = k
                        .chars()
                        .map(|c| {
                            if c.is_ascii_alphanumeric() {
                                c.to_ascii_uppercase()
                            } else {
                                '_'
                            }
                        })
                        .collect::<String>();
                    let env_v = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    cmd.env(format!("KESTREL_ARG_{normalized}"), &env_v);
                }
            }
            let timeout_secs = self.cfg.timeout_secs.unwrap_or(120).clamp(1, 600);
            let root = &ctx.policy.canonical_root;
            let before = (!self.cfg.read_only).then(|| ctx.checkpoints.project_state(&ctx.policy));
            let run = run_captured(cmd, None, Duration::from_secs(timeout_secs));
            if let Some(before) = before {
                let changes =
                    before.and_then(|b| ctx.checkpoints.mark_changed_since(&b, &ctx.policy));
                if changes.is_none() {
                    ctx.checkpoints.mark_unwatched_command();
                }
            }
            return match run {
                Ok(run) => {
                    let combined = if run.stderr.trim().is_empty() {
                        run.stdout.clone()
                    } else if run.stdout.trim().is_empty() {
                        run.stderr.clone()
                    } else {
                        format!("{}\n[stderr]\n{}", run.stdout, run.stderr)
                    };
                    let combined = truncate_keeping_all(&combined, 32_000, 600, root);
                    if run.success() {
                        ToolOutput::ok(combined)
                    } else if run.timed_out {
                        ToolOutput::err(format!("[timed out after {timeout_secs}s]\n{combined}"))
                    } else {
                        ToolOutput::err(format!("exit {}: {combined}", run.code()))
                    }
                }
                Err(e) => {
                    ToolOutput::err(format!("custom shell tool `{}` failed: {e}", self.cfg.name))
                }
            };
        }

        ToolOutput::err(format!(
            "custom tool `{}` has neither `command` nor `http_url` configured",
            self.cfg.name
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{fill_address, fill_command};
    use serde_json::json;

    #[test]
    fn arguments_stay_arguments() {
        let args = json!({ "a": "{{b}}", "b": "$(touch x)", "n": 3 });
        let filled = |template| fill_command(template, &args);
        assert_eq!(filled("grep {{a}} {{b}}"), "grep '{{b}}' '$(touch x)'");
        assert_eq!(filled("head -{{n}} {{other}}"), "head -'3' {{other}}");
        assert_eq!(
            filled("echo \"{{b}}\" '{{b}}'"),
            "echo \"\"'$(touch x)'\"\" '''$(touch x)'''"
        );
        assert_eq!(filled("echo \\\"{{b}}"), "echo \\\"'$(touch x)'");
        assert_eq!(filled("{{{b}}}"), "{'$(touch x)'}");
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_runs_nothing_that_is_in_an_argument() {
        let args = json!({ "a": "{{b}}", "b": "it's $(echo no) `echo no` \"x\"" });
        for template in ["{{a}}-{{b}}", "\"{{a}}-{{b}}\"", "'{{a}}-{{b}}'"] {
            let command = format!("printf %s {}", fill_command(template, &args));
            let out = std::process::Command::new("sh")
                .args(["-c", &command])
                .output();
            let out = String::from_utf8(out.unwrap().stdout).unwrap();
            assert_eq!(
                out,
                format!("{{{{b}}}}-{}", args["b"].as_str().unwrap()),
                "{template}"
            );
        }
    }

    #[test]
    fn arguments_do_not_lead_to_another_address() {
        let of = |key: &str| fill_address("https://x.test/issue/{{key}}", &json!({ "key": key }));
        assert_eq!(of("AB-1").unwrap(), "https://x.test/issue/AB-1");
        assert_eq!(
            of("../me?a#b").unwrap(),
            "https://x.test/issue/..%2Fme%3Fa%23b"
        );
        assert!(of("..").is_err());
        let whole = fill_address("{{url}}", &json!({ "url": "https://x.test/a/b?c" }));
        assert_eq!(whole.unwrap(), "https://x.test/a/b?c");
    }
}
