//! One-command ACP editor registration for Zed (`settings.json`) and JetBrains IDEs (`acp.json`).

use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

const SERVERS_KEY: &str = "agent_servers";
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
    let entry = json!({ "type": "custom", "command": command, "args": ["acp"] });
    install_entry(path, entry)
}

pub fn install_jetbrains_at(path: &Path, command: &str, use_idea_mcp: bool) -> Result<()> {
    let entry = json!({ "command": command, "args": ["acp"], "use_idea_mcp": use_idea_mcp });
    install_entry(path, entry)
}

/// Adds Kestrel, or updates its entry. What the user added to the entry, such as `env`, stays.
fn install_entry(path: &Path, entry: Value) -> Result<()> {
    let text = read_text(path)?;
    let mut root = parse_object(&text, path)?;
    let servers = root
        .entry(SERVERS_KEY)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("`{SERVERS_KEY}` in {} is not an object", path.display()))?;
    let mut merged = match servers.get(AGENT_KEY) {
        Some(Value::Object(old)) => old.clone(),
        _ => Map::new(),
    };
    merged.extend(entry.as_object().cloned().unwrap_or_default());
    let merged = Value::Object(merged);
    servers.insert(AGENT_KEY.into(), merged.clone());

    let edited = with_entry(&text, &merged);
    write_checked(path, &text, edited, &root)
}

pub fn uninstall_at(path: &Path) -> Result<bool> {
    let text = read_text(path)?;
    let mut root = parse_object(&text, path)?;
    let removed = root
        .get_mut(SERVERS_KEY)
        .and_then(Value::as_object_mut)
        .and_then(|servers| servers.remove(AGENT_KEY))
        .is_some();
    if removed {
        write_checked(path, &text, without_entry(&text), &root)?;
    }
    Ok(removed)
}

pub fn status_at(editor: &'static str, path: &Path) -> EditorStatus {
    let root = read_text(path).and_then(|text| parse_object(&text, path));
    let entry = root.ok().and_then(|root| {
        root.get(SERVERS_KEY)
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
        dir.join(cmd).is_file() || (cfg!(windows) && dir.join(format!("{cmd}.exe")).is_file())
    })
}

fn read_text(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn parse_object(text: &str, path: &Path) -> Result<Map<String, Value>> {
    let cleaned = strip_jsonc(text);
    if cleaned.trim().is_empty() {
        return Ok(Map::new());
    }
    let parsed: Value = serde_json::from_str(&cleaned)
        .with_context(|| format!("failed to parse JSON in {}", path.display()))?;
    match parsed {
        Value::Object(map) => Ok(map),
        _ => anyhow::bail!("expected a top-level JSON object in {}", path.display()),
    }
}

/// Writes the settings only if the edited text says exactly what it should, so that a file which
/// is written in an unexpected way is left alone instead of damaged.
fn write_checked(
    path: &Path,
    before: &str,
    edited: Option<String>,
    expected: &Map<String, Value>,
) -> Result<()> {
    let edited = edited
        .filter(|text| parse_object(text, path).is_ok_and(|now| now == *expected))
        .with_context(|| {
            format!(
                "could not edit {} safely, so it was not changed; edit `{SERVERS_KEY}` by hand",
                path.display()
            )
        })?;
    if edited == before {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    // Where a link leads, as many keep their settings in another folder and link to them.
    let place = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    crate::session::write_atomically(&place, &edited)
        .with_context(|| format!("failed to write {}", path.display()))
}

/// One `"key": value` of an object, as places in the text.
struct Member {
    key: String,
    start: usize,
    value: usize,
    end: usize,
    comma: Option<usize>,
}

/// The members of the object that opens at `open`, and the place of its `}`.
fn members(text: &str, open: usize) -> Option<(Vec<Member>, usize)> {
    let bytes = text.as_bytes();
    let mut found: Vec<Member> = Vec::new();
    let mut at = skip_blank(bytes, open + 1);
    loop {
        match bytes.get(at)? {
            b'}' => return Some((found, at)),
            b',' => {
                let last = found.last_mut()?;
                last.comma = Some(at);
                at = skip_blank(bytes, at + 1);
            }
            b'"' => {
                let start = at;
                let key_end = skip_string(bytes, at)?;
                let key = serde_json::from_str(&text[start..key_end]).ok()?;
                at = skip_blank(bytes, key_end);
                if bytes.get(at)? != &b':' {
                    return None;
                }
                let value = skip_blank(bytes, at + 1);
                let end = skip_value(bytes, value)?;
                found.push(Member {
                    key,
                    start,
                    value,
                    end,
                    comma: None,
                });
                at = skip_blank(bytes, end);
            }
            _ => return None,
        }
    }
}

/// The next place that is neither white space nor in a comment.
fn skip_blank(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() {
        if bytes[at].is_ascii_whitespace() {
            at += 1;
        } else if bytes[at..].starts_with(b"//") {
            while at < bytes.len() && bytes[at] != b'\n' {
                at += 1;
            }
        } else if bytes[at..].starts_with(b"/*") {
            let rest = &bytes[at + 2..];
            let end = rest.windows(2).position(|pair| pair == b"*/");
            at = end.map_or(bytes.len(), |end| at + 2 + end + 2);
        } else {
            break;
        }
    }
    at
}

fn skip_string(bytes: &[u8], open: usize) -> Option<usize> {
    let mut at = open + 1;
    loop {
        match bytes.get(at)? {
            b'\\' => at += 2,
            b'"' => return Some(at + 1),
            _ => at += 1,
        }
    }
}

fn skip_value(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = start;
    loop {
        match bytes.get(at)? {
            b'"' => at = skip_string(bytes, at)?,
            b'{' | b'[' => {
                depth += 1;
                at += 1;
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                at += 1;
            }
            _ if depth > 0 => at = skip_blank(bytes, at + 1),
            // A number, `true`, `false` or `null`
            _ => {
                while !matches!(bytes.get(at)?, b',' | b'}' | b']' | b'/')
                    && !bytes[at].is_ascii_whitespace()
                {
                    at += 1;
                }
            }
        }
        if depth == 0 {
            return Some(at);
        }
        at = skip_blank(bytes, at);
    }
}

/// The white space that the line of `at` begins with.
fn indent_of(text: &str, at: usize) -> &str {
    let line = &text[text[..at].rfind('\n').map_or(0, |n| n + 1)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn newline_of(text: &str) -> &'static str {
    if text.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// `value` as text whose lines after the first begin with `indent`.
fn pretty(value: &Value, indent: &str, newline: &str) -> String {
    let text = serde_json::to_string_pretty(value).unwrap_or_default();
    text.replace('\n', &format!("{newline}{indent}"))
}

/// `text` with one more member at the end of the object that opens at `open`.
fn with_member(text: &str, open: usize, key: &str, value: &Value) -> Option<String> {
    let (all, close) = members(text, open)?;
    let newline = newline_of(text);
    let outer = indent_of(text, open);
    let indent = match all.last() {
        Some(last) if text[open..last.start].contains('\n') => indent_of(text, last.start).into(),
        _ => format!("{outer}  "),
    };
    // After everything in the object, so that each comment stays with what it is about.
    let end = open + text[open..close].trim_end().len();
    let mut edited = String::from(&text[..end]);
    if let Some(last) = all.last().filter(|last| last.comma.is_none()) {
        edited.insert(last.end, ',');
    }
    let value = pretty(value, &indent, newline);
    edited.push_str(&format!("{newline}{indent}\"{key}\": {value}"));
    if text[end..close].contains('\n') {
        edited.push_str(&text[end..]);
    } else {
        edited.push_str(&format!("{newline}{outer}{}", &text[close..]));
    }
    Some(edited)
}

/// `text` with this entry for Kestrel. All else in it stays as it is, also comments.
fn with_entry(text: &str, entry: &Value) -> Option<String> {
    let bytes = text.as_bytes();
    let root = skip_blank(bytes, 0);
    if root == bytes.len() {
        let servers = json!({ SERVERS_KEY: { AGENT_KEY: entry } });
        let gap = if text.is_empty() || text.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        return Some(format!("{text}{gap}{}\n", pretty(&servers, "", "\n")));
    }
    // Of two members with the same name, the last one counts.
    let (all, _) = members(text, root)?;
    let Some(servers) = all.iter().rfind(|member| member.key == SERVERS_KEY) else {
        return with_member(text, root, SERVERS_KEY, &json!({ AGENT_KEY: entry }));
    };
    let (agents, _) = members(text, servers.value)?;
    let Some(old) = agents.iter().rfind(|member| member.key == AGENT_KEY) else {
        return with_member(text, servers.value, AGENT_KEY, entry);
    };
    let new = pretty(entry, indent_of(text, old.start), newline_of(text));
    Some(format!("{}{new}{}", &text[..old.value], &text[old.end..]))
}

/// `text` without the entry of Kestrel.
fn without_entry(text: &str) -> Option<String> {
    let (all, _) = members(text, skip_blank(text.as_bytes(), 0))?;
    let servers = all.iter().rfind(|member| member.key == SERVERS_KEY)?;
    let (agents, _) = members(text, servers.value)?;
    let at = agents.iter().rposition(|member| member.key == AGENT_KEY)?;
    let old = &agents[at];
    let end = old.comma.map_or(old.end, |comma| comma + 1);
    // The line it began on goes too, if nothing else is on it.
    let before = text[..old.start].trim_end_matches([' ', '\t']);
    let start = if before.ends_with('\n')
        && text[end..]
            .trim_start_matches([' ', '\t', '\r'])
            .starts_with('\n')
    {
        before.trim_end_matches('\n').trim_end_matches('\r').len()
    } else {
        old.start
    };
    let mut edited = String::from(&text[..start]);
    // The one before it is the last one now, and not every editor allows a comma after that.
    if old.comma.is_none() && at > 0 {
        edited.remove(agents[at - 1].comma?);
    }
    edited.push_str(&text[end..]);
    Some(edited)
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

        let read = |file: &Path| -> Value {
            let text = std::fs::read_to_string(file).unwrap();
            assert!(text.contains("  // keep me\n"), "{text}");
            serde_json::from_str(&strip_jsonc(&text)).unwrap()
        };

        install_zed_at(&file, "/usr/local/bin/kestrel").unwrap();
        let saved: Value = read(&file);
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
        let after: Value = read(&file);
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

    /// Installs in a file with this text, takes it back, and returns both texts.
    fn round_trip(text: &str) -> (String, String) {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(&file, text).unwrap();
        install_zed_at(&file, "/bin/kestrel").unwrap();
        let installed = std::fs::read_to_string(&file).unwrap();
        assert!(status_at("Zed", &file).configured, "{installed}");
        // Once more changes nothing.
        install_zed_at(&file, "/bin/kestrel").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), installed);
        assert!(uninstall_at(&file).unwrap());
        (installed, std::fs::read_to_string(&file).unwrap())
    }

    #[test]
    fn everything_else_in_the_settings_stays_as_the_user_wrote_it() {
        let text = "// Zed settings\n{\n  \"theme\": \"One\", // mine, \"quoted\" {\n  /* fonts */\n  \"buffer_font_size\": 14,\n  \"agent_servers\": {\n    // another agent\n    \"Other\": { \"command\": \"x\" } // keep\n  },\n  \"a\": [1, 2,],\n}\n";
        let (installed, removed) = round_trip(text);
        for line in text.lines().filter(|line| !line.contains("Other")) {
            assert!(
                installed.lines().any(|now| now == line),
                "{line}\n{installed}"
            );
        }
        assert!(
            installed.contains("\"Other\": { \"command\": \"x\" }, // keep\n    \"Kestrel\": {\n")
        );
        assert_eq!(removed, text);
    }

    #[test]
    fn settings_of_every_shape_can_be_edited() {
        for text in [
            "{}",
            "{ }\n",
            "{\"a\":1}",
            "{\n\t\"a\": -1.5e3\n}",
            "{\r\n  \"a\": null,\r\n}\r\n",
            "{\"agent_servers\":{}}",
            "{\"agent_servers\": {\"O\": {\"env\": {\"K\": \"}\\\"\"}}}}",
            "{\n  \"a\": true // last\n  // end\n}",
            "{\"\u{e9}\": \"\u{1f985}\"}",
            "// only a comment",
            "",
        ] {
            let (installed, _) = round_trip(text);
            assert_eq!(text.contains("\r\n"), installed.contains("\r\n"));
        }
    }

    #[test]
    fn what_the_user_added_to_the_entry_stays() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("settings.json");
        std::fs::write(
            &file,
            r#"{"agent_servers":{"Kestrel":{"command":"old","env":{"A":"1"}},"Z":{}}}"#,
        )
        .unwrap();
        install_zed_at(&file, "new").unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(saved["agent_servers"]["Kestrel"]["command"], "new");
        assert_eq!(saved["agent_servers"]["Kestrel"]["env"]["A"], "1");
        assert!(saved["agent_servers"]["Z"].is_object());
    }

    #[test]
    fn settings_that_cannot_be_edited_are_left_alone() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("settings.json");
        for text in ["{ \"agent_servers\": [1] }", "{ \"a\": ", "[1]"] {
            std::fs::write(&file, text).unwrap();
            assert!(install_zed_at(&file, "k").is_err());
            assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        }
    }
}
