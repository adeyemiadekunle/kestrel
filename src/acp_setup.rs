//! One-command ACP editor registration for Zed (`settings.json`) and JetBrains IDEs (`acp.json`).

use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

const AGENT_KEY: &str = "Kestrel";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorTarget {
    Zed,
    JetBrains,
    All,
}

#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    pub command: Option<String>,
    pub use_idea_mcp: bool,
}

#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub editor: &'static str,
    pub path: PathBuf,
    pub command: String,
    pub note: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct UninstallOutcome {
    pub editor: &'static str,
    pub path: PathBuf,
    pub removed: bool,
}

#[derive(Debug, Clone)]
pub struct EditorStatus {
    pub editor: &'static str,
    pub path: PathBuf,
    pub configured: bool,
    pub command: Option<String>,
    pub command_exists: bool,
    pub use_idea_mcp: Option<bool>,
}

/// Default location of Zed's user `settings.json`.
pub fn zed_settings_path() -> Result<PathBuf> {
    if cfg!(windows) {
        if let Some(dir) = dirs::config_dir() {
            return Ok(dir.join("Zed").join("settings.json"));
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return Ok(PathBuf::from(xdg).join("zed").join("settings.json"));
        }
    }
    let home = dirs::home_dir().context("could not find your home directory")?;
    Ok(home.join(".config").join("zed").join("settings.json"))
}

/// Default location of JetBrains IDEs' `~/.jetbrains/acp.json`.
pub fn jetbrains_acp_path() -> Result<PathBuf> {
    let home = dirs::home_dir().context("could not find your home directory")?;
    Ok(home.join(".jetbrains").join("acp.json"))
}

/// Resolves the command written into editor config files (absolute path of this `kestrel` binary).
pub fn default_command() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.into_os_string().into_string().ok())
        .unwrap_or_else(|| "kestrel".to_string())
}

pub fn install(target: EditorTarget, opts: &InstallOptions) -> Result<Vec<InstallOutcome>> {
    let cmd = opts
        .command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(default_command);

    let mut outcomes = Vec::new();
    if matches!(target, EditorTarget::Zed | EditorTarget::All) {
        let path = zed_settings_path()?;
        install_zed_at(&path, &cmd)?;
        outcomes.push(InstallOutcome {
            editor: "Zed",
            path,
            command: cmd.clone(),
            note: Some("Restart or reload Zed, then pick Kestrel in the Agent Panel."),
        });
    }
    if matches!(target, EditorTarget::JetBrains | EditorTarget::All) {
        let path = jetbrains_acp_path()?;
        install_jetbrains_at(&path, &cmd, opts.use_idea_mcp)?;
        outcomes.push(InstallOutcome {
            editor: "JetBrains IDEs",
            path,
            command: cmd,
            note: Some("Reopen AI Chat and pick Kestrel from the agent dropdown."),
        });
    }
    Ok(outcomes)
}

pub fn uninstall(target: EditorTarget) -> Result<Vec<UninstallOutcome>> {
    let mut outcomes = Vec::new();
    if matches!(target, EditorTarget::Zed | EditorTarget::All) {
        let path = zed_settings_path()?;
        let removed = uninstall_at(&path)?;
        outcomes.push(UninstallOutcome {
            editor: "Zed",
            path,
            removed,
        });
    }
    if matches!(target, EditorTarget::JetBrains | EditorTarget::All) {
        let path = jetbrains_acp_path()?;
        let removed = uninstall_at(&path)?;
        outcomes.push(UninstallOutcome {
            editor: "JetBrains IDEs",
            path,
            removed,
        });
    }
    Ok(outcomes)
}

pub fn status() -> Result<Vec<EditorStatus>> {
    Ok(vec![
        status_at("Zed", &zed_settings_path()?),
        status_at("JetBrains IDEs", &jetbrains_acp_path()?),
    ])
}

pub fn install_zed_at(path: &Path, command: &str) -> Result<()> {
    let mut root = read_json_object(path)?;
    let servers = ensure_object(&mut root, "agent_servers");
    servers.insert(
        AGENT_KEY.into(),
        json!({
            "type": "custom",
            "command": command,
            "args": ["acp"],
        }),
    );
    write_json_object(path, &root)
}

pub fn install_jetbrains_at(path: &Path, command: &str, use_idea_mcp: bool) -> Result<()> {
    let mut root = read_json_object(path)?;
    let servers = ensure_object(&mut root, "agent_servers");
    servers.insert(
        AGENT_KEY.into(),
        json!({
            "command": command,
            "args": ["acp"],
            "use_idea_mcp": use_idea_mcp,
        }),
    );
    write_json_object(path, &root)
}

pub fn uninstall_at(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let mut root = read_json_object(path)?;
    let removed = root
        .get_mut("agent_servers")
        .and_then(Value::as_object_mut)
        .and_then(|servers| servers.remove(AGENT_KEY))
        .is_some();
    if removed {
        write_json_object(path, &root)?;
    }
    Ok(removed)
}

pub fn status_at(editor: &'static str, path: &Path) -> EditorStatus {
    let entry = read_json_object(path).ok().and_then(|root| {
        root.get("agent_servers")
            .and_then(Value::as_object)
            .and_then(|servers| servers.get(AGENT_KEY))
            .cloned()
    });
    let command = entry
        .as_ref()
        .and_then(|v| v.get("command"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let command_exists = command.as_deref().is_some_and(command_is_available);
    let use_idea_mcp = entry
        .as_ref()
        .and_then(|v| v.get("use_idea_mcp"))
        .and_then(Value::as_bool);
    EditorStatus {
        editor,
        path: path.to_path_buf(),
        configured: entry.is_some(),
        command,
        command_exists,
        use_idea_mcp,
    }
}

fn command_is_available(cmd: &str) -> bool {
    let p = Path::new(cmd);
    if p.components().count() > 1 || p.is_absolute() {
        return p.is_file();
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| {
        let candidate = dir.join(cmd);
        if candidate.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            if dir.join(format!("{cmd}.exe")).is_file() {
                return true;
            }
        }
        false
    })
}

fn ensure_object<'a>(root: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let entry = root
        .entry(key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    entry.as_object_mut().expect("object inserted above")
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    let cleaned = strip_jsonc(&raw);
    let parsed: Value = serde_json::from_str(&cleaned)
        .with_context(|| format!("failed to parse JSON in {}", path.display()))?;
    match parsed {
        Value::Object(map) => Ok(map),
        _ => anyhow::bail!("expected a top-level JSON object in {}", path.display()),
    }
}

fn write_json_object(path: &Path, root: &Map<String, Value>) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(root.clone()))?;
    text.push('\n');
    std::fs::write(path, text).with_context(|| format!("failed to write {}", path.display()))
}

/// Strips JSONC `//` line comments, `/* */` block comments, and trailing commas while keeping
/// string literals intact (so URLs like `"https://..."` are never truncated).
pub(crate) fn strip_jsonc(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut no_comments = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_string {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            no_comments.push(ch);
            i += 1;
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            continue;
        }
        no_comments.push(ch);
        i += 1;
    }

    // Second pass: drop trailing commas immediately before `}` or `]` outside strings.
    let c2: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(no_comments.len());
    let mut j = 0;
    let mut in_str = false;
    let mut esc = false;
    while j < c2.len() {
        let ch = c2[j];
        if in_str {
            out.push(ch);
            if esc {
                esc = false;
            } else if ch == '\\' {
                esc = true;
            } else if ch == '"' {
                in_str = false;
            }
            j += 1;
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            j += 1;
            continue;
        }
        if ch == ',' {
            let mut k = j + 1;
            while k < c2.len() && c2[k].is_whitespace() {
                k += 1;
            }
            if k < c2.len() && matches!(c2[k], '}' | ']') {
                j += 1;
                continue;
            }
        }
        out.push(ch);
        j += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn strips_jsonc_comments_and_trailing_commas() {
        let raw = r#"{
            // Zed user settings
            "theme": "One Dark", /* block comment */
            "url": "https://example.com/a//b",
            "list": [1, 2,],
        }"#;
        let parsed: Value = serde_json::from_str(&strip_jsonc(raw)).unwrap();
        assert_eq!(parsed["theme"], "One Dark");
        assert_eq!(parsed["url"], "https://example.com/a//b");
        assert_eq!(parsed["list"], json!([1, 2]));
    }

    #[test]
    fn installs_and_uninstalls_zed_preserving_other_settings() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("zed").join("settings.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{\n  // keep me\n  \"buffer_font_size\": 14,\n}\n").unwrap();

        install_zed_at(&file, "/usr/local/bin/kestrel").unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(saved["buffer_font_size"], 14);
        assert_eq!(saved["agent_servers"]["Kestrel"]["type"], "custom");
        assert_eq!(
            saved["agent_servers"]["Kestrel"]["command"],
            "/usr/local/bin/kestrel"
        );
        assert_eq!(saved["agent_servers"]["Kestrel"]["args"], json!(["acp"]));

        let st = status_at("Zed", &file);
        assert!(st.configured);
        assert_eq!(st.command.as_deref(), Some("/usr/local/bin/kestrel"));

        assert!(uninstall_at(&file).unwrap());
        assert!(!uninstall_at(&file).unwrap());
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(after["buffer_font_size"], 14);
        assert!(after["agent_servers"].get("Kestrel").is_none());
    }

    #[test]
    fn installs_and_uninstalls_jetbrains_with_idea_mcp_flag() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join(".jetbrains").join("acp.json");

        install_jetbrains_at(&file, "/opt/kestrel/kestrel", true).unwrap();
        let st = status_at("JetBrains IDEs", &file);
        assert!(st.configured);
        assert_eq!(st.command.as_deref(), Some("/opt/kestrel/kestrel"));
        assert_eq!(st.use_idea_mcp, Some(true));

        assert!(uninstall_at(&file).unwrap());
        assert!(!status_at("JetBrains IDEs", &file).configured);
    }
}
