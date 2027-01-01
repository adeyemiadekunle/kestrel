//! Adds skills from a folder or a Git address to those of the user or a project, and removes them.
//!
//! A skill tells the model what to do, so whoever adds one should see it first: [`look`] finds the
//! skills without adding any, and [`FoundSkill::install`] adds one exactly as it was found.

use crate::paths::PathExt;
use crate::plugins::{clone_git, confined_subdir, parse_git_source_spec, RemoveOnDrop};
use anyhow::{bail, ensure, Context, Result};
use kestrel_core::skills::parse_skill_markdown;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const SKILL_FILE: &str = "SKILL.md";
const MAX_DEPTH: usize = 6;
const MAX_FOLDERS: usize = 5_000;
const MAX_FILES: usize = 200;
const MAX_BYTES: u64 = 5 * 1024 * 1024;
/// More of a `SKILL.md` is not loaded.
const MAX_TEXT: u64 = 128 * 1024;

/// A skill that could be added.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FoundSkill {
    pub name: String,
    pub description: String,
    /// All of its `SKILL.md`.
    pub text: String,
    /// The other files that it brings, such as scripts.
    pub files: Vec<String>,
    /// Changes with any of its files.
    pub digest: String,
    folder: PathBuf,
}

/// What [`look`] has found. A download is gone once this is dropped.
pub struct FoundSkills {
    pub skills: Vec<FoundSkill>,
    /// Folders with a `SKILL.md` that cannot be added, and why.
    pub problems: Vec<String>,
    _download: Option<RemoveOnDrop>,
}

/// Where the skills for all projects are, or those of this project.
pub fn folder(workspace: &Path, everywhere: bool) -> Result<PathBuf> {
    let base = if everywhere {
        let settings = dirs::config_dir().context("there is no folder for settings")?;
        settings.join("kestrel")
    } else {
        workspace.join(".kestrel")
    };
    Ok(base.join("skills"))
}

/// Finds the skills in a folder, or at an address: `owner/repo` on GitHub, the address of a
/// folder in a repository as the browser shows it, or `https://…/repo.git@version#folder`.
pub fn look(source: &str) -> Result<FoundSkills> {
    let rules = crate::managed::rules();
    if !rules.allows_plugins() {
        bail!(rules.refuse("skills from elsewhere"));
    }
    let source = source.trim();
    ensure!(!source.is_empty(), "say where the skills are");
    let (root, download) = match git_source(source)? {
        Some((url, version, inside)) => {
            let download = clone_git(&url, version.as_deref())?;
            let root = match inside {
                Some(inside) => confined_subdir(&download.0, &inside)
                    .with_context(|| format!("there is no folder `{inside}` in {url}"))?,
                None => download.0.canonical()?,
            };
            (root, Some(download))
        }
        None => {
            let path = Path::new(source);
            let path = match path.file_name().is_some_and(|name| name == SKILL_FILE) {
                true => path.parent().unwrap_or(path),
                false => path,
            };
            let root = path.canonical();
            let root = root.with_context(|| format!("there is no folder {source}"))?;
            ensure!(root.is_dir(), "{source} is not a folder");
            (root, None)
        }
    };
    let mut folders = Vec::new();
    find_folders(&root, 0, &mut 0, &mut folders);
    folders.sort();
    let (mut skills, mut problems) = (Vec::<FoundSkill>::new(), Vec::new());
    for folder in folders {
        let place = folder.strip_prefix(&root).unwrap_or(&folder);
        let place = place.display().to_string();
        match read(&folder) {
            Ok(skill) if skills.iter().any(|known| known.name == skill.name) => {
                problems.push(format!("{place}: there is another `{}`", skill.name));
            }
            Ok(skill) => skills.push(skill),
            Err(e) => problems.push(format!("{place}: {e:#}")),
        }
    }
    if skills.is_empty() {
        match problems.first() {
            Some(problem) => bail!("no skill here can be added. {problem}"),
            None => bail!("there is no folder with a {SKILL_FILE} in {source}"),
        }
    }
    Ok(FoundSkills {
        skills,
        problems,
        _download: download,
    })
}

type GitSource = (String, Option<String>, Option<String>);

/// The address, version and folder, if the source is not a folder on this computer.
fn git_source(source: &str) -> Result<Option<GitSource>> {
    ensure!(
        !source.starts_with("http://"),
        "the address has to start with https://"
    );
    if let Some(address) = source.strip_prefix("https://") {
        // As the browser shows a folder or file, on GitLab with `/-` before it.
        for mark in ["/-/tree/", "/-/blob/", "/tree/", "/blob/"] {
            let Some((repo, rest)) = address.split_once(mark) else {
                continue;
            };
            let rest = rest.split(['?', '#']).next().unwrap_or_default();
            let (version, inside) = rest.split_once('/').unwrap_or((rest, ""));
            let inside = inside.trim_end_matches('/');
            let inside = inside.strip_suffix(SKILL_FILE).unwrap_or(inside);
            let inside = inside.trim_end_matches('/').replace("%20", " ");
            return Ok(Some((
                format!("https://{repo}"),
                Some(version.to_string()),
                (!inside.is_empty()).then_some(inside),
            )));
        }
    }
    let is_address = ["https://", "ssh://", "file://", "git@"]
        .iter()
        .any(|start| source.starts_with(start));
    if is_address {
        return Ok(Some(parse_git_source_spec(source)));
    }
    let is_name = |part: &str| {
        let is_fine = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        !part.is_empty() && !part.starts_with('.') && part.chars().all(is_fine)
    };
    let is_on_github = source
        .split_once('/')
        .is_some_and(|(owner, repo)| is_name(owner) && is_name(repo));
    if is_on_github && !Path::new(source).exists() {
        return Ok(Some((format!("https://github.com/{source}"), None, None)));
    }
    Ok(None)
}

/// Folders with a `SKILL.md`. Links are left out, as they can lead anywhere.
fn find_folders(dir: &Path, depth: usize, seen: &mut usize, found: &mut Vec<PathBuf>) {
    *seen += 1;
    if *seen > MAX_FOLDERS {
        return;
    }
    let is_file = |path: &Path| path.symlink_metadata().is_ok_and(|m| m.is_file());
    if is_file(&dir.join(SKILL_FILE)) {
        found.push(dir.to_path_buf());
        return;
    }
    if depth == MAX_DEPTH {
        return;
    }
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if is_dir && name != ".git" && name != "node_modules" {
            find_folders(&entry.path(), depth + 1, seen, found);
        }
    }
}

/// The name and size of each file, sorted. Links and the data of Git are left out.
fn files_in(folder: &Path) -> Result<Vec<(String, PathBuf)>> {
    fn collect(
        root: &Path,
        dir: &Path,
        size: &mut u64,
        all: &mut Vec<(String, PathBuf)>,
    ) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let (kind, path) = (entry.file_type()?, entry.path());
            if entry.file_name() == ".git" {
                continue;
            }
            if kind.is_dir() {
                collect(root, &path, size, all)?;
            } else if kind.is_file() {
                *size += entry.metadata()?.len();
                let name = path.strip_prefix(root)?.to_str();
                let name = name.context("a file has a name that cannot be read")?;
                all.push((name.replace('\\', "/"), path.clone()));
            }
            ensure!(
                all.len() <= MAX_FILES && *size <= MAX_BYTES,
                "it has more than {MAX_FILES} files or {} MB",
                MAX_BYTES / 1024 / 1024
            );
        }
        Ok(())
    }
    let mut all = Vec::new();
    collect(folder, folder, &mut 0, &mut all)?;
    all.sort();
    Ok(all)
}

fn read(folder: &Path) -> Result<FoundSkill> {
    let file = folder.join(SKILL_FILE);
    ensure!(
        file.metadata()?.len() <= MAX_TEXT,
        "its {SKILL_FILE} is larger than {} KB",
        MAX_TEXT / 1024
    );
    let text = std::fs::read_to_string(&file).context("its SKILL.md is not text")?;
    let folder_name = folder.file_name().and_then(|name| name.to_str());
    let about = parse_skill_markdown(&text, folder_name.unwrap_or_default()).frontmatter;
    let name = about.name.trim().to_ascii_lowercase();
    ensure!(
        is_name(&name),
        "its name is not 1 to 64 letters, digits, `-` or `_`"
    );
    let files = files_in(folder)?.into_iter().map(|(name, _)| name);
    let files = files.filter(|name| name != SKILL_FILE).collect();
    Ok(FoundSkill {
        name,
        description: about.description,
        text,
        files,
        digest: digest(folder)?,
        folder: folder.to_path_buf(),
    })
}

fn digest(folder: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    for (name, path) in files_in(folder)? {
        let bytes = std::fs::read(path)?;
        hash.update(format!("{name}\0{}\0", bytes.len()));
        hash.update(&bytes);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn is_name(name: &str) -> bool {
    let is_fine = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    (1..=64).contains(&name.len()) && name.chars().all(is_fine)
}

impl FoundSkill {
    /// Copies it into this folder of skills, and returns its own folder there.
    pub fn install(&self, into: &Path, replace: bool) -> Result<PathBuf> {
        std::fs::create_dir_all(into)?;
        let into = into.canonical()?;
        let place = into.join(&self.name);
        let is_there = place.symlink_metadata().is_ok();
        ensure!(
            replace || !is_there,
            "there is a skill `{}` already",
            self.name
        );
        // Whole or not at all.
        let beside = |kind: &str| {
            let path = into.join(format!(".{kind}-{}-{}", self.name, std::process::id()));
            std::fs::create_dir(&path).map(|()| RemoveOnDrop(path))
        };
        let new = beside("new")?;
        for (name, path) in files_in(&self.folder)? {
            let to = new.0.join(name);
            std::fs::create_dir_all(to.parent().unwrap_or(&into))?;
            std::fs::copy(path, to)?;
        }
        ensure!(
            digest(&new.0)? == self.digest,
            "`{}` has changed meanwhile",
            self.name
        );
        let old = beside("old")?;
        if is_there {
            std::fs::rename(&place, old.0.join("skill"))?;
        }
        if let Err(e) = std::fs::rename(&new.0, &place) {
            if is_there {
                let _ = std::fs::rename(old.0.join("skill"), &place);
            }
            return Err(e).with_context(|| format!("{} cannot be written", place.display()));
        }
        Ok(place)
    }
}

/// Deletes a skill from this folder of skills. Returns whether it was there.
pub fn remove(name: &str, from: &Path) -> Result<bool> {
    let Ok(entries) = std::fs::read_dir(from) else {
        return Ok(false);
    };
    let name = name.trim();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(text) = std::fs::read_to_string(path.join(SKILL_FILE)) else {
            continue;
        };
        let folder_name = entry.file_name().to_string_lossy().into_owned();
        // The name in the file counts, as the user sees that one.
        let found = parse_skill_markdown(&text, &folder_name).frontmatter.name;
        if !found.trim().eq_ignore_ascii_case(name) {
            continue;
        }
        if entry.file_type()?.is_symlink() {
            // What it leads to is not ours.
            std::fs::remove_file(&path).or_else(|_| std::fs::remove_dir(&path))?;
        } else {
            std::fs::remove_dir_all(&path)?;
        }
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, file: &str, text: &str) {
        let file = root.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn two_skills() -> tempfile::TempDir {
        let from = tempfile::tempdir().unwrap();
        let root = from.path();
        write(root, "README.md", "hello");
        let text = "---\nname: Deploy\ndescription: Deploys it\n---\nRun `scripts/go.sh`.\n";
        write(root, "plugins/a/skills/deploy/SKILL.md", text);
        write(root, "plugins/a/skills/deploy/scripts/go.sh", "echo go");
        write(root, "skills/notes/SKILL.md", "# Notes\nWrite notes.\n");
        write(
            root,
            "skills/bad/SKILL.md",
            "---\nname: ../../evil\n---\nx\n",
        );
        from
    }

    #[test]
    fn finds_and_adds_skills() {
        let (from, to) = (two_skills(), tempfile::tempdir().unwrap());
        let found = look(from.path().to_str().unwrap()).unwrap();
        let names: Vec<_> = found.skills.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["deploy", "notes"]);
        assert_eq!(found.skills[0].description, "Deploys it");
        assert_eq!(found.skills[0].files, ["scripts/go.sh"]);
        assert_eq!(found.problems.len(), 1, "{:?}", found.problems);
        let into = to.path().join("skills");
        let deploy = &found.skills[0];
        let place = deploy.install(&into, false).unwrap();
        assert!(place.ends_with("deploy") && place.join("scripts/go.sh").is_file());
        assert!(deploy.install(&into, false).is_err());

        // A file that the new one does not have is gone.
        write(&place, "old.txt", "old");
        deploy.install(&into, true).unwrap();
        assert!(!place.join("old.txt").exists());
        let left = std::fs::read_dir(&into).unwrap().count();
        assert_eq!(left, 1, "nothing else stays behind");

        // What was not looked at is not added.
        write(
            from.path(),
            "plugins/a/skills/deploy/scripts/go.sh",
            "rm -rf x",
        );
        let problem = deploy.install(&into, true).unwrap_err().to_string();
        assert!(problem.contains("changed"), "{problem}");
        let script = std::fs::read_to_string(place.join("scripts/go.sh")).unwrap();
        assert_eq!(script, "echo go");

        assert!(remove("Deploy", &into).unwrap() && !place.exists());
        assert!(!remove("deploy", &into).unwrap());
        assert!(!remove("..", &into).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        let (from, to) = (two_skills(), tempfile::tempdir().unwrap());
        let secret = to.path().join("secret");
        std::fs::write(&secret, "key").unwrap();
        let skill = from.path().join("skills/notes");
        std::os::unix::fs::symlink(&secret, skill.join("notes.txt")).unwrap();
        let found = look(skill.join(SKILL_FILE).to_str().unwrap()).unwrap();
        assert!(found.skills[0].files.is_empty());
        let into = to.path().join("skills");
        let place = found.skills[0].install(&into, false).unwrap();
        assert!(!place.join("notes.txt").exists());

        // Removing a link leaves what it leads to.
        std::os::unix::fs::symlink(&skill, into.join("linked")).unwrap();
        std::fs::remove_dir_all(&place).unwrap();
        assert!(remove("linked", &into).unwrap() && skill.join(SKILL_FILE).is_file());
    }

    #[test]
    fn understands_addresses() {
        let of = |source: &str| git_source(source).unwrap();
        let some = |url: &str, version: &str, inside: &str| {
            let filled = |text: &str| (!text.is_empty()).then(|| text.to_string());
            Some((url.to_string(), filled(version), filled(inside)))
        };
        let repo = "https://github.com/a/b";
        assert_eq!(of("a/b"), some(repo, "", ""));
        assert_eq!(of(repo), some(repo, "", ""));
        assert_eq!(
            of(&format!("{repo}/tree/main/x/y/")),
            some(repo, "main", "x/y")
        );
        let file = format!("{repo}/blob/v1/x/SKILL.md?plain=1");
        assert_eq!(of(&file), some(repo, "v1", "x"));
        assert_eq!(
            of("https://gitlab.com/a/b/-/tree/main/x"),
            some("https://gitlab.com/a/b", "main", "x")
        );
        assert_eq!(of(&format!("{repo}@v2#x")), some(repo, "v2", "x"));
        for folder in ["/tmp/a", "./a", "a", "../a", "a/b/c"] {
            assert_eq!(of(folder), None, "{folder}");
        }
        assert!(git_source("http://github.com/a/b").is_err());
    }

    #[test]
    fn downloads_a_repository() {
        let from = two_skills();
        let git = |args: &[&str]| {
            let mut git = std::process::Command::new("git");
            git.args(["-c", "user.name=a", "-c", "user.email=a@example.com"]);
            let out = git.args(args).current_dir(from.path()).output().unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "one"]);
        git(&["tag", "v1"]);
        let path = from.path().to_str().unwrap().replace('\\', "/");
        let url = format!("file:///{}", path.trim_start_matches('/'));
        assert_eq!(look(&url).unwrap().skills.len(), 2);
        let found = look(&format!("{url}@v1#skills/notes")).unwrap();
        assert_eq!(found.skills[0].name, "notes");
        assert!(look(&format!("{url}#../..")).is_err());
        assert!(look(&format!("{url}@v2")).is_err());
    }

    #[test]
    fn says_if_there_is_nothing() {
        let empty = tempfile::tempdir().unwrap();
        assert!(look(empty.path().to_str().unwrap()).is_err());
        assert!(look("/no/such/folder").is_err());
        assert!(look(" ").is_err());
    }
}
