//! Files of a project that Kestrel has to leave alone, as the user, the project or an administrator
//! wants it. These rules can only forbid. The tools for files keep to them through
//! [`crate::policy::WorkspacePolicy`], and commands through the sandbox.

use anyhow::{ensure, Context, Result};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

/// What Kestrel may still do with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum FileAccess {
    /// Neither read nor change it.
    #[default]
    None,
    /// Read it, but not change it.
    ReadOnly,
}

/// Which files to leave alone, such as `secrets/` or `*.pem`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FileRule {
    /// As a line in a `.gitignore`.
    #[serde(deserialize_with = "checked")]
    pub files: String,
    #[serde(default)]
    pub access: FileAccess,
}

fn checked<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<String, D::Error> {
    let rule = FileRule::new(&String::deserialize(from)?, FileAccess::None);
    rule.map(|rule| rule.files)
        .map_err(|e| serde::de::Error::custom(format!("{e:#}")))
}

impl FileRule {
    /// Fails if the rule could never do what its author wants.
    pub fn new(files: &str, access: FileAccess) -> Result<Self> {
        let files = files.trim();
        let wrong = |why: &str| format!("the rule for the files `{files}` does not work: {why}");
        ensure!(
            !matches!(files, "" | "." | "./" | "/"),
            wrong("name some files")
        );
        ensure!(
            !files.starts_with(['!', '#']),
            wrong("it cannot start with ! or #")
        );
        ensure!(
            !files.contains(['\\', '\n']),
            wrong("use / between folders, also on Windows")
        );
        ensure!(
            !files.starts_with('~') && !files.split('/').any(|part| part == ".."),
            wrong("it is for files of the project")
        );
        let rule = Self {
            files: files.strip_prefix("./").unwrap_or(files).into(),
            access,
        };
        rule.matcher().with_context(|| wrong("see the reason"))?;
        Ok(rule)
    }

    pub fn describe(&self) -> String {
        let access = match self.access {
            FileAccess::None => "neither read nor change",
            FileAccess::ReadOnly => "read, but not change",
        };
        format!("{}  ({access})", self.files)
    }

    fn matcher(&self) -> Result<Gitignore> {
        let mut builder = GitignoreBuilder::new("");
        // As macOS and Windows do. Elsewhere it is better to leave one file too many alone.
        builder.case_insensitive(true)?;
        builder.add_line(None, &self.files)?;
        Ok(builder.build()?)
    }
}

#[derive(Debug, Clone)]
struct Known {
    rule: FileRule,
    matcher: Gitignore,
    /// Whether an administrator has set it.
    is_managed: bool,
}

/// All rules of a session.
#[derive(Debug, Clone, Default)]
pub(crate) struct FileRules(Vec<Arc<Known>>);

/// The files that rules are about, for the sandbox.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LeftAlone {
    /// Files and folders that a command can neither read nor change.
    pub hidden: Vec<PathBuf>,
    /// Those that it can only read.
    pub read_only: Vec<PathBuf>,
    /// Whether Git knows a hidden one. On Linux it looks deleted to a command, which could then
    /// commit that.
    pub is_in_git: bool,
}

impl FileRules {
    /// Those of the administrator of this computer.
    pub fn managed() -> Self {
        let mut rules = Self::default();
        for rule in &crate::managed::rules().file_rules {
            rules.put(rule, true);
        }
        rules
    }

    pub fn add(&mut self, rule: &FileRule) {
        self.put(rule, false);
    }

    fn put(&mut self, rule: &FileRule, is_managed: bool) {
        // Every rule was tried when it was made.
        if let Ok(matcher) = rule.matcher() {
            let rule = rule.clone();
            self.0.push(Arc::new(Known {
                rule,
                matcher,
                is_managed,
            }));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &FileRule> {
        self.0.iter().map(|known| &known.rule)
    }

    /// The strictest rule for a file, by its path in the folder that is worked in.
    fn find(&self, inside: &Path, is_dir: bool) -> Option<&Known> {
        let parts: Vec<_> = inside.components().collect();
        if self.0.is_empty()
            || !parts
                .iter()
                .all(|part| matches!(part, Component::Normal(_)))
        {
            return None;
        }
        // What is in a worktree is a copy of the project, or of a repository around it.
        let is_copy = inside.starts_with(".kestrel/worktrees") && parts.len() > 3;
        let copies = is_copy.then(|| (3..parts.len()).map(|at| parts[at..].iter().collect()));
        let names: Vec<PathBuf> = std::iter::once(inside.to_path_buf())
            .chain(copies.into_iter().flatten())
            .collect();
        let is_about = |known: &&Arc<Known>| {
            names
                .iter()
                .filter(|name| !name.as_os_str().is_empty())
                .any(|name| {
                    known
                        .matcher
                        .matched_path_or_any_parents(name, is_dir)
                        .is_ignore()
                })
        };
        let about = || self.0.iter().filter(is_about);
        about()
            .find(|known| known.rule.access == FileAccess::None)
            .or_else(|| about().next())
            .map(|known| &**known)
    }

    /// What may still be done with a file, if not everything.
    pub fn access(&self, inside: &Path, is_dir: bool) -> Option<FileAccess> {
        self.find(inside, is_dir).map(|known| known.rule.access)
    }

    /// Why a file cannot be read, or changed with `to_change`.
    pub fn refusal(&self, inside: &Path, is_dir: bool, to_change: bool) -> Option<String> {
        let known = self.find(inside, is_dir)?;
        let what = match known.rule.access {
            FileAccess::None => "read or change",
            FileAccess::ReadOnly if to_change => "change",
            FileAccess::ReadOnly => return None,
        };
        let what = format!(
            "you to {what} {}, by the rule `{}`",
            crate::paths::PathExt::slashed(inside),
            known.rule.files
        );
        Some(match known.is_managed {
            true => crate::managed::rules().refuse(&what),
            false => format!(
                "the user does not allow {what}. Go on without that, or tell the user what you need"
            ),
        })
    }

    /// For the model, so that it does not have to find out one by one.
    pub fn note(&self) -> Option<String> {
        let of = |access| {
            let rules = self.iter().filter(|rule| rule.access == access);
            let names: Vec<String> = rules.map(|rule| format!("`{}`", rule.files)).collect();
            (!names.is_empty()).then(|| names.join(", "))
        };
        let mut note = String::new();
        if let Some(names) = of(FileAccess::None) {
            note.push_str(&format!(
                "Files you may neither read nor change, as in a .gitignore: {names}\n"
            ));
        }
        if let Some(names) = of(FileAccess::ReadOnly) {
            note.push_str(&format!("Files you may read, but not change: {names}\n"));
        }
        (!note.is_empty()).then_some(note)
    }

    /// Looks for all files that the rules are about, as a sandbox needs to know each.
    pub fn look<'a>(&self, roots: impl Iterator<Item = &'a Path>) -> LeftAlone {
        if self.is_empty() {
            return LeftAlone::default();
        }
        let found: Arc<Mutex<LeftAlone>> = Default::default();
        for root in roots {
            let (rules, top, seen) = (self.clone(), root.to_path_buf(), found.clone());
            let walk = ignore::WalkBuilder::new(root)
                .standard_filters(false)
                .follow_links(false)
                .filter_entry(move |entry| {
                    let path = entry.path();
                    let inside = path.strip_prefix(&top).unwrap_or(path);
                    // Downloads and build output can be huge, and have no files of the user, unless
                    // a rule says so.
                    let name = entry.file_name().to_string_lossy();
                    let is_left_out = matches!(&*name, "node_modules" | "target")
                        && !rules.iter().any(|rule| rule.files.contains(&*name));
                    if entry.depth() == 0 {
                        return true;
                    }
                    if name == ".git" || is_left_out {
                        return false;
                    }
                    let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
                    let Some(access) = rules.access(inside, is_dir) else {
                        return true;
                    };
                    // The sandbox looks at where a link leads.
                    let real = match entry.path_is_symlink() {
                        true => path.canonicalize().ok(),
                        false => Some(path.to_path_buf()),
                    };
                    let mut seen = seen.lock().unwrap();
                    match access {
                        FileAccess::None => seen.hidden.extend(real),
                        FileAccess::ReadOnly => {
                            let known = |path: &PathBuf| {
                                seen.read_only
                                    .last()
                                    .is_some_and(|dir| path.starts_with(dir))
                            };
                            let new = real.filter(|path| !known(path));
                            seen.read_only.extend(new);
                        }
                    }
                    access != FileAccess::None
                })
                .build();
            walk.for_each(drop);
        }
        let mut found = std::mem::take(&mut *found.lock().unwrap());
        found.hidden.sort();
        found.read_only.sort();
        found.is_in_git =
            cfg!(target_os = "linux") && found.hidden.iter().any(|path| crate::git::knows(path));
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(of: &[(&str, FileAccess)]) -> FileRules {
        let mut rules = FileRules::default();
        for (files, access) in of {
            rules.add(&FileRule::new(files, *access).unwrap());
        }
        rules
    }

    #[test]
    fn rules_mean_the_same_as_in_a_gitignore() {
        use FileAccess::{None as Hidden, ReadOnly};
        let rules = rules(&[
            ("*.lock", ReadOnly),
            ("secrets/", Hidden),
            ("/config/prod.*", Hidden),
            ("db/", ReadOnly),
            ("*.pem", Hidden),
        ]);
        for (path, wanted) in [
            ("src/main.rs", None),
            ("secrets/key", Some(Hidden)),
            ("api/Secrets/deep/key", Some(Hidden)),
            ("my-secrets/key", None),
            ("config/prod.yml", Some(Hidden)),
            ("api/config/prod.yml", None),
            ("config/dev.yml", None),
            ("Cargo.lock", Some(ReadOnly)),
            ("db/new/1.sql", Some(ReadOnly)),
            // The strictest one counts, wherever it stands.
            ("db/server.pem", Some(Hidden)),
            (".kestrel/worktrees/one/config/prod.yml", Some(Hidden)),
            (".kestrel/worktrees/one/app/config/prod.yml", Some(Hidden)),
            (".kestrel/worktrees/one/config/dev.yml", None),
            ("", None),
        ] {
            assert_eq!(rules.access(Path::new(path), false), wanted, "{path}");
        }
        assert_eq!(rules.access(Path::new("secrets"), true), Some(Hidden));
        assert_eq!(rules.access(Path::new("secrets"), false), None);
    }

    #[test]
    fn rules_that_cannot_work_are_refused() {
        for files in [
            "", " ", ".", "/", "!a", "# a", "a\\b", "~/.ssh", "../a", "a/../b", "a[z-a]",
        ] {
            assert!(FileRule::new(files, FileAccess::None).is_err(), "{files}");
            let text = format!("files = '{files}'");
            assert!(toml::from_str::<FileRule>(&text).is_err(), "{files}");
        }
        let rule: FileRule = toml::from_str("files = './a/'\naccess = 'read-only'").unwrap();
        assert_eq!(
            (rule.files.as_str(), rule.access),
            ("a/", FileAccess::ReadOnly)
        );
        let rule: FileRule = toml::from_str("files = 'a'").unwrap();
        assert_eq!(rule.access, FileAccess::None);
        assert!(toml::from_str::<FileRule>("files = 'a'\naccess = 'all'").is_err());
    }

    #[test]
    fn a_sandbox_gets_the_outermost_of_each() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for file in [
            "secrets/a/b",
            "db/one/1.sql",
            "db/x.pem",
            "src/x.pem",
            "node_modules/x.pem",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let rules = rules(&[
            ("secrets/", FileAccess::None),
            ("*.pem", FileAccess::None),
            ("db/", FileAccess::ReadOnly),
        ]);
        let found = rules.look([root.as_path()].into_iter());
        let hidden = ["db/x.pem", "secrets", "src/x.pem"].map(|name| root.join(name));
        assert_eq!(found.hidden, hidden);
        assert_eq!(found.read_only, [root.join("db")]);
    }
}
