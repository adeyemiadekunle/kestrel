use crate::llm::types::ToolDefinition;
use crate::tools::{Tool, ToolContext, ToolOutput};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub struct ApplyPatchTool;

impl Tool for ApplyPatchTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "apply_patch".into(),
            description: "Apply a multi-file patch using `*** Begin Patch` (`*** Add File:`, `*** Update File:`, `*** Delete File:`) or standard unified diff (`--- a/...`, `+++ b/...`, `@@ ... @@`). All-or-nothing: no file is written unless every hunk matches.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "patch": { "type": "string", "description": "Patch content" }
                },
                "required": ["patch"]
            }),
        }
    }

    fn execute(&self, args: Value, ctx: &ToolContext) -> ToolOutput {
        let Some(patch) = args.get("patch").and_then(|v| v.as_str()) else {
            return ToolOutput::err("missing required argument: patch");
        };
        let ops = if patch.contains("*** Begin Patch") {
            parse_structured(patch)
        } else {
            parse_unified(patch)
        };
        match ops.and_then(|ops| apply_ops(ops, ctx)) {
            Ok(summary) => ToolOutput::ok(summary),
            Err(e) => ToolOutput::err(format!("{e:#}")),
        }
    }
}

/// The files that a call of `apply_patch` changes. None if the patch cannot be read.
pub(crate) fn touched_paths(args: &Value) -> Vec<String> {
    let patch = args["patch"].as_str().unwrap_or_default();
    let ops = if patch.contains("*** Begin Patch") {
        parse_structured(patch)
    } else {
        parse_unified(patch)
    };
    let path = |op| match op {
        FileOp::Add { path, .. } | FileOp::Delete { path } | FileOp::Update { path, .. } => path,
    };
    ops.unwrap_or_default().into_iter().map(path).collect()
}

#[derive(Debug, Default)]
struct Hunk {
    /// 0-indexed line the hunk header points at, when the format provides one.
    hint: Option<usize>,
    /// Optional symbol/context anchor from `@@ <anchor>` or `@@ -1,2 +1,2 @@ <anchor>` (`1b`).
    anchor: Option<String>,
    old: Vec<String>,
    new: Vec<String>,
}

impl Hunk {
    fn is_empty(&self) -> bool {
        self.old.is_empty() && self.new.is_empty()
    }

    fn push(&mut self, line: &str) {
        if let Some(rest) = line.strip_prefix('-') {
            self.old.push(rest.to_string());
        } else if let Some(rest) = line.strip_prefix('+') {
            self.new.push(rest.to_string());
        } else {
            // Models often emit blank context lines without the leading space.
            let rest = line.strip_prefix(' ').unwrap_or(line);
            self.old.push(rest.to_string());
            self.new.push(rest.to_string());
        }
    }
}

#[derive(Debug)]
enum FileOp {
    Add { path: String, content: String },
    Delete { path: String },
    Update { path: String, hunks: Vec<Hunk> },
}

/// Parses hunk bodies until `is_end` matches, returning the index of the first unconsumed line.
fn parse_hunks(
    lines: &[&str],
    mut i: usize,
    is_end: impl Fn(usize) -> bool,
) -> Result<(Vec<Hunk>, usize)> {
    let mut hunks: Vec<Hunk> = Vec::new();
    while i < lines.len() && !is_end(i) {
        let line = lines[i];
        if line.starts_with("@@") {
            hunks.push(Hunk {
                hint: parse_hunk_hint(line),
                anchor: parse_hunk_anchor(line),
                ..Default::default()
            });
        } else if line.is_empty() {
            // Blank separators before the next header are not context.
            let next = (i..lines.len()).find(|&j| !lines[j].is_empty() || is_end(j));
            let trailing = next.is_none_or(|j| is_end(j) || lines[j].starts_with("@@"));
            if !trailing {
                if let Some(h) = hunks.last_mut() {
                    h.push(line);
                }
            }
        } else if line.starts_with([' ', '+', '-']) {
            if hunks.is_empty() {
                hunks.push(Hunk::default());
            }
            hunks.last_mut().unwrap().push(line);
        } else if !line.starts_with('\\') {
            bail!("unexpected line in patch hunk (expected ' ', '+', '-' or '@@'): {line}");
        }
        i += 1;
    }
    hunks.retain(|h| !h.is_empty());
    Ok((hunks, i))
}

/// Reads the original start line from `@@ -12,3 +12,4 @@`.
fn parse_hunk_hint(header: &str) -> Option<usize> {
    let old = header.strip_prefix("@@ -")?.split_whitespace().next()?;
    let mut parts = old.split(',');
    let start: usize = parts.next()?.parse().ok()?;
    let count: usize = parts.next().map_or(Some(1), |c| c.parse().ok())?;
    // With a zero count the header names the line *before* the insertion point.
    Some(if count == 0 {
        start
    } else {
        start.saturating_sub(1)
    })
}

/// Reads the optional context header after `@@ -12,3 +12,4 @@ <context>` or `@@ <context>`.
fn parse_hunk_anchor(header: &str) -> Option<String> {
    let rest = header.strip_prefix("@@")?;
    let anchor = if rest.starts_with(" -") {
        // Unified diff header: take context after the closing `@@`.
        rest.split_once("@@")?.1.trim()
    } else {
        // Structured `apply_patch` context header (`@@ def b():` or `@@ class Foo @@`).
        rest.trim().trim_end_matches("@@").trim()
    };
    (!anchor.is_empty()).then(|| anchor.to_string())
}

fn parse_structured(patch: &str) -> Result<Vec<FileOp>> {
    let lines: Vec<&str> = patch.lines().collect();
    let mut ops = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if let Some(path) = line.strip_prefix("*** Add File: ") {
            let mut content = String::new();
            while i < lines.len() && !lines[i].starts_with("*** ") {
                content.push_str(lines[i].strip_prefix('+').unwrap_or(lines[i]));
                content.push('\n');
                i += 1;
            }
            ops.push(FileOp::Add {
                path: path.trim().to_string(),
                content,
            });
        } else if let Some(path) = line.strip_prefix("*** Delete File: ") {
            ops.push(FileOp::Delete {
                path: path.trim().to_string(),
            });
        } else if let Some(path) = line.strip_prefix("*** Update File: ") {
            let (hunks, next) = parse_hunks(&lines, i, |j| lines[j].starts_with("*** "))?;
            i = next;
            ops.push(FileOp::Update {
                path: path.trim().to_string(),
                hunks,
            });
        } else if line.starts_with("*** Move to:") {
            bail!("`*** Move to:` is not supported; add the new file and delete the old one");
        }
    }
    if ops.is_empty() {
        bail!("no file operations found in patch");
    }
    Ok(ops)
}

fn parse_unified(patch: &str) -> Result<Vec<FileOp>> {
    let lines: Vec<&str> = patch.lines().collect();
    // `--- ` alone is ambiguous: removing the line `-- note` is also spelled `--- note`.
    let is_file_header = |j: usize| {
        lines[j].starts_with("--- ") && lines.get(j + 1).is_some_and(|l| l.starts_with("+++ "))
    };
    let ends_file = |j: usize| {
        is_file_header(j) || lines[j].starts_with("diff --git ") || lines[j].starts_with("Index: ")
    };
    let clean = |raw: &str, prefix: &str| {
        // Drop the optional tab-separated timestamp, then git's a/ or b/ prefix.
        let path = raw.split('\t').next().unwrap_or("").trim();
        path.strip_prefix(prefix).unwrap_or(path).to_string()
    };

    let mut ops = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !is_file_header(i) {
            i += 1;
            continue;
        }
        let old_path = clean(&lines[i][4..], "a/");
        let new_path = clean(&lines[i + 1][4..], "b/");
        let (hunks, next) = parse_hunks(&lines, i + 2, ends_file)?;
        i = next;
        if new_path == "/dev/null" {
            ops.push(FileOp::Delete { path: old_path });
        } else if old_path == "/dev/null" {
            let mut content = String::new();
            for line in hunks.iter().flat_map(|h| &h.new) {
                content.push_str(line);
                content.push('\n');
            }
            ops.push(FileOp::Add {
                path: new_path,
                content,
            });
        } else if old_path != new_path {
            bail!("renames are not supported in unified diffs ({old_path} -> {new_path})");
        } else {
            ops.push(FileOp::Update {
                path: new_path,
                hunks,
            });
        }
    }
    if ops.is_empty() {
        bail!("no unified diff headers (`---` / `+++`) found");
    }
    Ok(ops)
}

/// Applies hunks by whole-line comparison, preserving line endings and the final newline.
fn apply_hunks(original: &str, hunks: &[Hunk]) -> Result<String> {
    let ends_with_newline = original.is_empty() || original.ends_with('\n');
    // Each line with its own ending, as a file can have both kinds.
    let mut lines: Vec<(String, &str)> = original
        .split_inclusive('\n')
        .map(|line| {
            let text = line.strip_suffix('\n').unwrap_or(line);
            match text.strip_suffix('\r') {
                Some(text) if line.ends_with('\n') => (text.to_string(), "\r\n"),
                _ => (text.to_string(), "\n"),
            }
        })
        .collect();
    let mut cursor = 0usize;
    let mut shift = 0isize;

    for hunk in hunks {
        let hint = hunk
            .hint
            .map(|h| (h as isize + shift).clamp(0, lines.len() as isize) as usize);
        let anchor_line = if let Some(anchor) = &hunk.anchor {
            let exact: Vec<usize> = lines
                .iter()
                .enumerate()
                .filter(|(_, (text, _))| text.trim() == anchor)
                .map(|(idx, _)| idx)
                .collect();
            let candidates = if !exact.is_empty() {
                exact
            } else {
                lines
                    .iter()
                    .enumerate()
                    .filter(|(_, (text, _))| text.contains(anchor.as_str()))
                    .map(|(idx, _)| idx)
                    .collect()
            };
            if candidates.is_empty() {
                bail!("patch hunk anchor '@@ {anchor}' not found");
            }
            let after_cursor: Vec<usize> = candidates
                .iter()
                .copied()
                .filter(|&idx| idx >= cursor)
                .collect();
            let pool = if !after_cursor.is_empty() {
                after_cursor
            } else {
                candidates
            };
            let picked = match hint {
                Some(h) => *pool.iter().min_by_key(|idx| idx.abs_diff(h)).unwrap(),
                None if pool.len() == 1 => pool[0],
                None => bail!(
                    "patch hunk anchor '@@ {anchor}' matched {} locations; provide more specific context",
                    pool.len()
                ),
            };
            Some(picked)
        } else {
            None
        };
        let at = if hunk.old.is_empty() {
            hint.or_else(|| anchor_line.map(|a| a + 1))
                .unwrap_or(lines.len())
        } else {
            let mut matches: Vec<usize> = lines
                .windows(hunk.old.len())
                .enumerate()
                .filter(|(_, w)| w.iter().map(|(text, _)| text).eq(&hunk.old))
                .map(|(idx, _)| idx)
                .collect();
            if let Some(a) = anchor_line {
                matches.retain(|&idx| idx >= a);
            }
            if matches.is_empty() {
                bail!("patch hunk did not match:\n{}", hunk.old.join("\n"));
            }
            match (hint, anchor_line) {
                (Some(h), _) => *matches.iter().min_by_key(|m| m.abs_diff(h)).unwrap(),
                (None, Some(_)) => matches[0],
                (None, None) if matches.len() == 1 => matches[0],
                (None, None) => bail!(
                    "patch hunk is ambiguous (matched {} locations); include more context or an `@@ <symbol>` header:\n{}",
                    matches.len(),
                    hunk.old.join("\n")
                ),
            }
        };
        // A line that stays keeps its ending, and a new one gets that of the line before it.
        let mut old = lines[at..at + hunk.old.len()].iter();
        let mut ending = match at.checked_sub(1).or(Some(at)).and_then(|n| lines.get(n)) {
            Some((_, ending)) => *ending,
            None => "\n",
        };
        if let Some((_, first)) = old.as_slice().first() {
            ending = first;
        }
        let new: Vec<(String, &str)> = hunk
            .new
            .iter()
            .map(|text| {
                if let Some(n) = old.as_slice().iter().position(|(known, _)| known == text) {
                    ending = old.nth(n).map_or(ending, |(_, own)| own);
                }
                (text.clone(), ending)
            })
            .collect();
        lines.splice(at..at + hunk.old.len(), new);
        cursor = at + hunk.new.len();
        shift += hunk.new.len() as isize - hunk.old.len() as isize;
    }

    let last = lines.len().saturating_sub(1);
    let mut out = String::new();
    for (n, (text, ending)) in lines.iter().enumerate() {
        out.push_str(text);
        if n < last || ends_with_newline {
            out.push_str(ending);
        }
    }
    Ok(out)
}

/// Resolves, authorises and computes every change before writing any of them.
fn apply_ops(ops: Vec<FileOp>, ctx: &ToolContext) -> Result<String> {
    // `None` marks a deletion. Later operations on the same path see earlier results.
    let mut staged: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
    let mut summary = Vec::new();

    for op in ops {
        let raw = match &op {
            FileOp::Add { path, .. } | FileOp::Delete { path } | FileOp::Update { path, .. } => {
                path.clone()
            }
        };
        let path = ctx.policy.resolve_workspace_path(&raw)?;
        if !staged.contains_key(&path) {
            ctx.policy.may_write(&path)?;
        }
        let exists = match staged.get(&path) {
            Some(state) => state.is_some(),
            None => path.is_file(),
        };
        match op {
            FileOp::Add { content, .. } => {
                if exists {
                    bail!("cannot add {raw}: it exists already; use *** Update File to change it");
                }
                let cells = crate::notebooks::written_as_cells(&path, &content);
                let content = match cells {
                    Some(json) => json.map_err(|why| anyhow!("in {raw}: {why}"))?,
                    None => content,
                };
                staged.insert(path, Some(content));
                summary.push(format!("Added {raw}"));
            }
            FileOp::Delete { .. } => {
                if !exists {
                    bail!("cannot delete {raw}: file does not exist");
                }
                staged.insert(path, None);
                summary.push(format!("Deleted {raw}"));
            }
            FileOp::Update { hunks, .. } => {
                if hunks.is_empty() {
                    bail!("no hunks found for {raw}");
                }
                if !exists {
                    bail!("cannot update {raw}: file does not exist");
                }
                let current = match staged.get(&path) {
                    Some(Some(text)) => text.clone(),
                    _ => std::fs::read_to_string(&path)
                        .with_context(|| format!("failed reading {raw}"))?,
                };
                let notebook = crate::notebooks::parse(&path, &current);
                let in_cells = notebook
                    .as_ref()
                    .map(|all| apply_hunks(&all.shown().text, &hunks));
                let updated = match (notebook, in_cells) {
                    (Some(notebook), Some(Ok(cells))) => notebook
                        .with_text(&cells)
                        .map_err(|why| anyhow!("in {raw}: {why}"))?,
                    // It may be a patch for the JSON.
                    (_, in_cells) => apply_hunks(&current, &hunks)
                        .or_else(|e| in_cells.unwrap_or(Err(e)))
                        .with_context(|| format!("in {raw}"))?,
                };
                staged.insert(path, Some(updated));
                summary.push(format!("Updated {raw}"));
            }
        }
    }

    for (path, content) in &staged {
        if let Some(text) = content {
            crate::secrets::check_overwrite(path, text).map_err(anyhow::Error::msg)?;
        }
    }
    let pre_approval: Vec<(PathBuf, Option<Vec<u8>>)> = staged
        .keys()
        .map(|path| (path.clone(), std::fs::read(path).ok()))
        .collect();
    for (path, content) in &staged {
        ctx.policy.ask_to_write(path, content.as_deref())?;
    }
    for (path, expected) in &pre_approval {
        if std::fs::read(path).ok() != *expected {
            bail!(
                "file changed on disk while waiting for approval: {}; re-read before patching",
                path.display()
            );
        }
    }
    for path in staged.keys() {
        ctx.checkpoints.record_before_write(path)?;
    }
    let current: Vec<bool> = staged
        .keys()
        .map(|path| !ctx.checkpoints.changed_since_seen(path))
        .collect();
    write_all(&staged, &pre_approval)?;
    for ((path, content), was_current) in staged.iter().zip(current) {
        let known = content.as_ref().filter(|_| was_current);
        ctx.opened(path);
        ctx.checkpoints
            .mark_edited(path, known.map(|text| text.as_bytes()));
    }
    let mut diag_budget = 10usize;
    for (path, content) in &staged {
        if content.is_some() && diag_budget > 0 {
            if let Some(diag) = ctx.lsp.post_edit_diagnostics(path, diag_budget) {
                let count = diag.lines().count().saturating_sub(2);
                diag_budget = diag_budget.saturating_sub(count.max(1));
                summary.push(diag.trim_start_matches('\n').to_string());
            }
        }
    }
    Ok(summary.join("\n"))
}

/// Writes all files of a patch, or puts back what was there before. `None` stands for no file.
fn write_all(
    staged: &BTreeMap<PathBuf, Option<String>>,
    before: &[(PathBuf, Option<Vec<u8>>)],
) -> Result<()> {
    let mut done: Vec<(&PathBuf, Option<std::fs::Permissions>)> = Vec::new();
    // What is deleted is harder to put back, so that comes last.
    let (written, deleted): (Vec<_>, Vec<_>) = staged.iter().partition(|(_, new)| new.is_some());
    for (path, content) in written.into_iter().chain(deleted) {
        let mode = std::fs::metadata(path).ok().map(|file| file.permissions());
        let result = match content {
            Some(text) => crate::writes::write_checked(path, text.as_bytes())
                .with_context(|| format!("failed writing {}", path.display())),
            None if path.exists() => std::fs::remove_file(path)
                .with_context(|| format!("failed deleting {}", path.display())),
            None => Ok(()),
        };
        let Err(why) = result else {
            done.push((path, mode));
            continue;
        };
        let mut lost = Vec::new();
        for (path, mode) in done.into_iter().rev() {
            let old = before.iter().find(|(file, _)| file == path);
            let result = match old.and_then(|(_, old)| old.as_ref()) {
                Some(old) => crate::writes::write_checked(path, old).and_then(|()| match mode {
                    Some(mode) => std::fs::set_permissions(path, mode),
                    None => Ok(()),
                }),
                None => std::fs::remove_file(path),
            };
            if result.is_err() {
                lost.push(path.display().to_string());
            }
        }
        return Err(why.context(if lost.is_empty() {
            "nothing was changed".to_string()
        } else {
            format!(
                "these files are changed and could not be put back: {}",
                lost.join(", ")
            )
        }));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(original: &str, diff: &str) -> Result<String> {
        match parse_unified(diff)?.remove(0) {
            FileOp::Update { hunks, .. } => apply_hunks(original, &hunks),
            other => bail!("unexpected {other:?}"),
        }
    }

    #[test]
    fn removes_lines_that_look_like_diff_headers() {
        let out = update(
            "SELECT 1;\n-- old note\nSELECT 2;\n",
            "--- a/q.sql\n+++ b/q.sql\n@@ -1,3 +1,2 @@\n SELECT 1;\n--- old note\n-SELECT 2;\n+SELECT 22;\n",
        );
        assert_eq!(out.unwrap(), "SELECT 1;\nSELECT 22;\n");
    }

    #[test]
    fn uses_line_hint_and_shift_for_repeated_blocks() {
        let out = update(
            "x\na\nx\nb\nx\n",
            "--- a/f\n+++ b/f\n@@ -1 +1,2 @@\n x\n+first\n@@ -5 +6 @@\n-x\n+last\n",
        );
        assert_eq!(out.unwrap(), "x\nfirst\na\nx\nb\nlast\n");
    }

    #[test]
    fn preserves_crlf_and_missing_final_newline() {
        let diff = "--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n a\n-b\n+B\n";
        assert_eq!(update("a\r\nb\r\n", diff).unwrap(), "a\r\nB\r\n");
        assert_eq!(update("a\nb", diff).unwrap(), "a\nB");
    }

    #[test]
    fn lines_keep_their_own_endings() {
        let diff = "--- a/f\n+++ b/f\n@@ -1,3 +1,4 @@\n a\n-b\n+B\n+B2\n c\n";
        let out = update("a\nb\nc\r\nd\n", diff).unwrap();
        assert_eq!(out, "a\nB\nB2\nc\r\nd\n");
        let out = update("a\r\nb\r\nc", diff).unwrap();
        assert_eq!(out, "a\r\nB\r\nB2\r\nc");
        let add = "--- a/f\n+++ b/f\n@@ -1 +1,2 @@\n a\n+b\n";
        assert_eq!(update("a", add).unwrap(), "a\nb");
    }

    #[test]
    fn never_matches_partial_lines_and_reports_garbage() {
        let diff = "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-foo\n+bar\n";
        assert!(update("xfoo\n", diff).is_err());
        assert!(parse_unified("--- a/f\n+++ b/f\n@@ -1 +1 @@\nfoo\n").is_err());
    }

    #[test]
    fn parses_git_create_and_delete() {
        let ops = parse_unified(
            "diff --git a/n b/n\nnew file mode 100644\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+hi\ndiff --git a/o b/o\n--- a/o\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n",
        )
        .unwrap();
        assert!(
            matches!(&ops[0], FileOp::Add { path, content } if path == "n" && content == "hi\n")
        );
        assert!(matches!(&ops[1], FileOp::Delete { path } if path == "o"));
    }

    #[test]
    fn structured_patch_respects_context_anchor_and_rejects_ambiguity() {
        let source = "def a():\n    return 1\n\ndef b():\n    return 1\n";
        let anchored = "*** Begin Patch\n*** Update File: f.py\n@@ def b():\n-    return 1\n+    return 2\n*** End Patch\n";
        let ops = parse_structured(anchored).unwrap();
        let FileOp::Update { hunks, .. } = &ops[0] else {
            panic!("expected update");
        };
        assert_eq!(
            apply_hunks(source, hunks).unwrap(),
            "def a():\n    return 1\n\ndef b():\n    return 2\n"
        );

        let ambiguous = "*** Begin Patch\n*** Update File: f.py\n@@\n-    return 1\n+    return 2\n*** End Patch\n";
        let ops = parse_structured(ambiguous).unwrap();
        let FileOp::Update { hunks, .. } = &ops[0] else {
            panic!("expected update");
        };
        let err = apply_hunks(source, hunks).unwrap_err().to_string();
        assert!(err.contains("ambiguous"), "{err}");

        let missing_anchor = "*** Begin Patch\n*** Update File: f.py\n@@ def missing():\n-    return 1\n+    return 2\n*** End Patch\n";
        let ops = parse_structured(missing_anchor).unwrap();
        let FileOp::Update { hunks, .. } = &ops[0] else {
            panic!("expected update");
        };
        let err = apply_hunks(source, hunks).unwrap_err().to_string();
        assert!(err.contains("anchor"), "{err}");
    }
}
