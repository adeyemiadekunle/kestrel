//! Pinning, archiving, deleting and moving saved sessions, and the folders the user added to one.

use crate::agent::AgentHarness;
use crate::paths::PathExt;
use crate::session::{write_atomically, OpenSession, Session};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Said if a session cannot be changed, as whoever has it open would write over that.
pub(crate) const IS_OPEN: &str = "this session is open, here or in another Kestrel. Close it first";

impl Session {
    /// Changes a saved session that nobody has open. It keeps its place in the list, which goes by
    /// the time it was used last.
    fn change(root: &Path, id: &str, act: impl FnOnce(&mut Self) -> Result<()>) -> Result<Self> {
        let _claim = Self::claim_unused(root, id)?;
        let mut session = Self::load(root, id)?;
        let time = Self::path_of(root, id)?.metadata()?.modified();
        act(&mut session)?;
        let path = session.save()?;
        keep_time(&path, time);
        Ok(session)
    }

    /// Whether somebody has a session open, here or in another Kestrel. It can be changed by them
    /// alone then.
    pub fn is_open(root: &Path, id: &str) -> bool {
        OpenSession::claim_unused(root, id).is_none()
    }

    fn claim_unused(root: &Path, id: &str) -> Result<Arc<OpenSession>> {
        if !Self::path_of(root, id)?.is_file() {
            bail!("there is no session {id} in this project");
        }
        OpenSession::claim_unused(root, id).context(IS_OPEN)
    }

    /// Gives a saved session a name, or takes it away. Returns its title.
    pub fn set_name(root: &Path, id: &str, name: &str) -> Result<Option<String>> {
        Ok(Self::change(root, id, |session| session.rename(name))?.title())
    }

    /// Puts a saved session at the top of the list, or no longer.
    pub fn set_pinned(root: &Path, id: &str, on: bool) -> Result<()> {
        Self::change(root, id, |session| {
            session.pinned = on;
            Ok(())
        })
        .map(|_| ())
    }

    /// Takes a saved session out of the list, or brings it back. The next message in it does that
    /// too.
    pub fn set_archived(root: &Path, id: &str, on: bool) -> Result<()> {
        Self::change(root, id, |session| {
            session.archived = on;
            Ok(())
        })
        .map(|_| ())
    }

    /// Deletes a saved session for good, with what `/undo` had for it.
    pub fn delete(root: &Path, id: &str) -> Result<()> {
        let _claim = Self::claim_unused(root, id)?;
        Self::remove_files(root, id)?;
        forget(root, id);
        SessionFolders::default().set(root, id, &[]);
        Ok(())
    }

    /// Moves a saved session to another project, and returns its ID there. The files of the project
    /// stay where they are, so `/undo` cannot take back what was done to them before.
    pub fn move_to(root: &Path, id: &str, folder: &Path) -> Result<String> {
        let shown = folder.display();
        let to = folder
            .canonical()
            .with_context(|| format!("there is no folder {shown}"))?;
        if !to.is_dir() {
            bail!("{shown} is not a folder");
        }
        let from = root.canonical().unwrap_or_else(|_| root.into());
        if to == from {
            bail!("the session is in this project already");
        }
        let _claim = Self::claim_unused(root, id)?;
        let mut session = Self::load(root, id)?;
        let time = Self::path_of(root, id)?.metadata()?.modified();
        if Self::path_of(&to, id)?.is_file() {
            session.id = Self::new("", to.clone()).id;
        }
        session.workspace_root.clone_from(&to);
        session.moved_from = Some(from);
        let path = session.save()?;
        keep_time(&path, time);
        if let Err(e) = Self::remove_files(root, id) {
            // It would be in both projects.
            let _ = std::fs::remove_file(&path);
            return Err(e);
        }
        forget(root, id);
        let folders = SessionFolders::default();
        folders.set(&to, &session.id, &folders.of(root, id));
        folders.set(root, id, &[]);
        Ok(session.id)
    }

    fn remove_files(root: &Path, id: &str) -> Result<()> {
        // An older version may have left one in its own folder.
        loop {
            let path = Self::path_of(root, id)?;
            if !path.is_file() {
                return Ok(());
            }
            let dir = path.parent().unwrap_or(root);
            crate::policy::inside(root, dir)
                .with_context(|| format!("{} is a link out of the project", dir.display()))?;
            std::fs::remove_file(&path)
                .with_context(|| format!("failed deleting {}", path.display()))?;
        }
    }
}

fn keep_time(path: &Path, time: std::io::Result<std::time::SystemTime>) {
    let file = std::fs::File::options().write(true).open(path);
    // Without it, the session is only at another place in the list.
    if let (Ok(file), Ok(time)) = (file, time) {
        let _ = file.set_modified(time);
    }
}

fn forget(root: &Path, id: &str) {
    let root = root.canonical().unwrap_or_else(|_| root.into());
    let base = crate::undo_store::default_dir();
    if let Some(place) = base.and_then(|base| crate::undo_store::place(&base, &root, id)) {
        let _ = std::fs::remove_dir_all(place);
    }
}

/// The folders that the user added to single sessions. Not in the project, as the file of a session
/// may come with that, and would open folders by itself.
#[derive(Debug, Clone)]
pub struct SessionFolders(Option<PathBuf>);

impl Default for SessionFolders {
    fn default() -> Self {
        let dir = crate::config::local_data_dir();
        Self(dir.map(|dir| dir.join("kestrel").join("session-folders.json")))
    }
}

#[derive(Serialize, Deserialize)]
struct Added {
    project: PathBuf,
    session: String,
    folders: Vec<PathBuf>,
}

impl SessionFolders {
    pub fn in_file(path: impl Into<PathBuf>) -> Self {
        Self(Some(path.into()))
    }

    fn all(&self) -> Vec<Added> {
        let text = self
            .0
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok());
        text.and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub(crate) fn of(&self, root: &Path, id: &str) -> Vec<PathBuf> {
        let root = root.canonical().unwrap_or_else(|_| root.into());
        let mut all = self.all().into_iter();
        let found = all.find(|added| added.project == root && added.session == id);
        found.map(|added| added.folders).unwrap_or_default()
    }

    /// If this fails, only the next start does not know of them.
    pub(crate) fn set(&self, root: &Path, id: &str, folders: &[PathBuf]) {
        const MOST: usize = 500;
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(path) = &self.0 else { return };
        let root = root.canonical().unwrap_or_else(|_| root.into());
        let mut all = self.all();
        let before = all.len();
        all.retain(|added| added.project != root || added.session != id);
        if folders.is_empty() && all.len() == before {
            return;
        }
        if !folders.is_empty() {
            all.push(Added {
                project: root,
                session: id.into(),
                folders: folders.to_vec(),
            });
        }
        let old = all.len().saturating_sub(MOST);
        all.drain(..old);
        let _ = path.parent().map(std::fs::create_dir_all);
        if let Ok(text) = serde_json::to_string_pretty(&all) {
            let _ = write_atomically(path, &text);
        }
    }
}

impl AgentHarness {
    /// Lets this session work in another folder too. The session has it again when it goes on
    /// later. Returns where the folder really is.
    pub fn add_folder(&mut self, folder: &Path) -> Result<PathBuf> {
        let before = self.policy.folders.len();
        let real = self.policy.add_folder(folder)?;
        if self.policy.folders.len() > before {
            self.session_folders.push(real.clone());
            self.keep_folders(&self.session.id);
        }
        Ok(real)
    }

    /// Leaves a folder that was added, until the next start if the settings name it. Returns
    /// whether it was there.
    pub fn remove_folder(&mut self, folder: &Path) -> bool {
        let real = self.policy.workspace_root.join(folder).canonical();
        let is_it = |dir: &PathBuf| dir == folder || real.as_ref().is_ok_and(|real| real == dir);
        let before = self.policy.folders.len();
        self.policy.folders.retain(|dir| !is_it(dir));
        self.session_folders.retain(|dir| !is_it(dir));
        self.keep_folders(&self.session.id);
        self.policy.folders.len() < before
    }

    /// The folders that the user added to this session, and not with the settings.
    pub fn session_folders(&self) -> &[PathBuf] {
        &self.session_folders
    }

    /// The settings name this folder now, so it no longer belongs to this session alone.
    pub fn leave_folder_to_settings(&mut self, folder: &Path) {
        self.session_folders.retain(|dir| dir != folder);
        self.keep_folders(&self.session.id);
    }

    /// Notes the folders of this session for the one with this ID.
    pub(crate) fn keep_folders(&self, id: &str) {
        if let Some(store) = &self.folder_store {
            store.set(&self.policy.canonical_root, id, &self.session_folders);
        }
    }

    /// Puts the folders of another session in place of those of this one.
    pub(crate) fn change_folders(&mut self, id: &str) {
        let old = std::mem::take(&mut self.session_folders);
        self.policy.folders.retain(|dir| !old.contains(dir));
        let Some(store) = &self.folder_store else {
            return;
        };
        for folder in store.of(&self.policy.canonical_root, id) {
            let before = self.policy.folders.len();
            match self.policy.add_folder(&folder) {
                Ok(real) if self.policy.folders.len() > before => self.session_folders.push(real),
                Ok(_) => {}
                Err(e) => self.notes.push(format!("a folder of this session: {e:#}")),
            }
        }
    }

    /// Puts a saved session at the top of the list, or no longer: this one, or another one by its
    /// number, name or ID. Returns what it is about.
    pub fn pin_session(&mut self, choice: &str, on: bool) -> Result<String> {
        let root = self.policy.workspace_root.clone();
        self.change_saved(
            choice,
            |session| session.pinned = on,
            |id| Session::set_pinned(&root, id, on),
        )
    }

    /// Takes a saved session out of the list, or brings it back.
    pub fn archive_session(&mut self, choice: &str, on: bool) -> Result<String> {
        let root = self.policy.workspace_root.clone();
        self.change_saved(
            choice,
            |session| session.archived = on,
            |id| Session::set_archived(&root, id, on),
        )
    }

    fn change_saved(
        &mut self,
        choice: &str,
        here: impl FnOnce(&mut Session),
        there: impl FnOnce(&str) -> Result<()>,
    ) -> Result<String> {
        if !choice.is_empty() && choice != self.session.id {
            let other = Session::find(&self.policy.workspace_root, choice)?;
            if other.id != self.session.id {
                there(&other.id)?;
                return Ok(other.title().unwrap_or_default());
            }
        }
        if !self.session.has_messages() {
            bail!("there is nothing in this conversation yet");
        }
        here(&mut self.session);
        self.save_session()?;
        Ok(self.session.title().unwrap_or_default())
    }

    /// Deletes another saved session for good, by its number, name or ID.
    pub fn delete_session(&mut self, choice: &str) -> Result<()> {
        let id = self.other_session(choice)?;
        Session::delete(&self.policy.workspace_root, &id)
    }

    /// Moves another saved session to another project, and returns its ID there.
    pub fn move_session(&mut self, choice: &str, folder: &Path) -> Result<String> {
        let id = self.other_session(choice)?;
        let folder = self.policy.workspace_root.join(folder);
        Session::move_to(&self.policy.workspace_root, &id, &folder)
    }

    fn other_session(&self, choice: &str) -> Result<String> {
        let other = Session::find(&self.policy.workspace_root, choice)?;
        if other.id == self.session.id {
            bail!(IS_OPEN);
        }
        Ok(other.id)
    }
}
