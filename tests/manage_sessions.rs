//! Pinning, archiving, deleting and moving saved sessions, and folders that a session keeps.

use kestrel::agent::{AgentConfig, AgentHarness, CollectingEventSink};
use kestrel::config::{HarnessConfig, ProjectFolder};
use kestrel::llm::thinking::ThinkingLevel;
use kestrel::llm::types::{Message, Role};
use kestrel::llm::LlmClient;
use kestrel::manage_sessions::SessionFolders;
use kestrel::paths::PathExt;
use kestrel::policy::{PermissionMode, WorkspacePolicy};
use kestrel::session::Session;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

fn dir() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let path = dir.path().canonical().unwrap();
    (dir, path)
}

/// Saves a session in which this was said, so many hours ago.
fn saved(root: &Path, text: &str, hours: u64) -> String {
    let mut session = Session::new("mock://echo", root.into());
    session.messages.push(Message::user(text));
    session.messages.push(Message::assistant_text("Done."));
    let path = session.save().unwrap();
    let file = std::fs::File::options().write(true).open(path).unwrap();
    let time = SystemTime::now() - Duration::from_secs(hours * 3600);
    file.set_modified(time).unwrap();
    session.id
}

fn titles(root: &Path) -> Vec<String> {
    let all = Session::overview(root).unwrap().into_iter();
    all.map(|session| session.title).collect()
}

fn agent(root: &Path, store: Option<&Path>) -> AgentHarness {
    let client = Arc::new(LlmClient::from_spec("mock://echo", Default::default()));
    let policy = WorkspacePolicy::new(root.into(), PermissionMode::WorkspaceWrite).unwrap();
    let mut agent = AgentHarness::new(client, policy, AgentConfig::default());
    agent.save_each_step = true;
    agent.folder_store = store.map(SessionFolders::in_file);
    agent
}

fn say(agent: &mut AgentHarness, text: &str) {
    let sink = CollectingEventSink::default();
    agent.run_prompt(text, Vec::new(), &sink).unwrap();
    agent.save_session().unwrap();
}

#[test]
fn pinned_sessions_come_first_and_archived_ones_are_gone_from_the_list() {
    let (_dir, root) = dir();
    let old = saved(&root, "old", 3);
    let middle = saved(&root, "middle", 2);
    saved(&root, "new", 1);
    assert_eq!(titles(&root), ["new", "middle", "old"]);

    Session::set_pinned(&root, &old, true).unwrap();
    Session::set_name(&root, &middle, "Middle one").unwrap();
    assert_eq!(titles(&root), ["old", "new", "Middle one"], "none moved up");
    assert_eq!(Session::find(&root, "1").unwrap().id, old);

    Session::set_archived(&root, &old, true).unwrap();
    assert_eq!(titles(&root), ["new", "Middle one"]);
    assert_eq!(Session::archived(&root).unwrap()[0].id, old);
    assert!(Session::search(&root, "old").unwrap().is_empty());
    Session::set_archived(&root, &old, false).unwrap();
    assert_eq!(titles(&root)[0], "old");

    // `--continue` does not go on with an archived one.
    let last = Session::latest(&root).unwrap().unwrap();
    Session::set_archived(&root, &last.id, true).unwrap();
    assert_ne!(Session::latest(&root).unwrap().unwrap().id, last.id);

    // The next message brings it back.
    let mut agent = agent(&root, None);
    agent.resume(Session::load(&root, &last.id).unwrap());
    assert_eq!(titles(&root).len(), 2);
    say(&mut agent, "go on");
    assert_eq!(titles(&root).len(), 3);
}

#[test]
fn a_deleted_session_is_gone_and_an_open_one_is_left_alone() {
    let (_dir, root) = dir();
    let (first, second) = (saved(&root, "first", 2), saved(&root, "second", 1));
    let mut agent = agent(&root, None);
    agent.resume(Session::load(&root, &first).unwrap());
    let elsewhere = tempfile::tempdir().unwrap();
    for result in [
        Session::delete(&root, &first),
        Session::set_archived(&root, &first, true),
        Session::move_to(&root, &first, elsewhere.path()).map(|_| ()),
        agent.delete_session(&first),
        agent.move_session(&first, elsewhere.path()).map(|_| ()),
    ] {
        assert!(result.unwrap_err().to_string().contains("is open"));
    }
    assert!(Session::is_open(&root, &first) && !Session::is_open(&root, &second));
    // The one that is open changes itself.
    agent.pin_session("", true).unwrap();
    assert!(Session::load(&root, &first).unwrap().pinned);
    agent.archive_session(&first, true).unwrap();
    assert_eq!(titles(&root), ["second"]);

    agent.delete_session("1").unwrap();
    assert!(titles(&root).is_empty());
    assert!(Session::delete(&root, &second).is_err());
    for bad in ["", "../x", "a/b"] {
        assert!(Session::delete(&root, bad).is_err(), "{bad}");
    }
    drop(agent);
    Session::delete(&root, &first).unwrap();
    let left = std::fs::read_dir(Session::sessions_dir(&root)).unwrap();
    let left = left.filter(|e| e.as_ref().unwrap().path().extension().is_some());
    assert_eq!(left.count(), 0);
}

#[cfg(unix)]
#[test]
fn nothing_outside_of_the_project_is_deleted_through_a_link() {
    let ((_dir, root), (_other, other)) = (dir(), dir());
    let id = saved(&other, "not yours", 1);
    std::fs::create_dir(root.join(".kestrel")).unwrap();
    let link = root.join(".kestrel/sessions");
    std::os::unix::fs::symlink(Session::sessions_dir(&other), link).unwrap();
    assert!(Session::delete(&root, &id).is_err());
    assert!(Session::move_to(&root, &id, &dir().1).is_err());
    assert_eq!(titles(&other), ["not yours"]);
}

#[test]
fn a_moved_session_goes_on_in_the_other_project_and_the_model_hears_of_it() {
    let ((_a, from), (_b, to)) = (dir(), dir());
    let id = saved(&from, "about the shop", 5);
    assert!(Session::move_to(&from, &id, &from).is_err());
    assert!(Session::move_to(&from, &id, &to.join("missing")).is_err());
    assert_eq!(titles(&from), ["about the shop"]);

    let there = Session::move_to(&from, &id, &to).unwrap();
    assert_eq!(there, id);
    assert!(titles(&from).is_empty());
    assert_eq!(titles(&to), ["about the shop"]);
    let hours = Session::overview(&to).unwrap()[0].modified.elapsed();
    assert!(hours.unwrap() > Duration::from_secs(4 * 3600));

    let mut agent = agent(&to, None);
    agent.resume(Session::load(&to, &there).unwrap());
    say(&mut agent, "go on");
    say(&mut agent, "and on");
    // The model of this test repeats what it is told.
    agent.session.messages.retain(|m| m.role == Role::User);
    let messages = serde_json::to_string(&agent.session.messages).unwrap();
    assert_eq!(messages.matches("moved this conversation").count(), 1);
    assert!(!agent.session.to_markdown().contains("moved this"));

    // One with the same ID is not written over.
    let same = Session::sessions_dir(&from).join(format!("{id}.json"));
    drop(agent);
    std::fs::copy(Session::sessions_dir(&to).join(format!("{id}.json")), same).unwrap();
    assert_ne!(Session::move_to(&from, &id, &to).unwrap(), id);
    assert_eq!(titles(&to).len(), 2);
}

#[test]
fn a_session_keeps_the_folders_that_the_user_added_and_how_much_it_thinks() {
    let ((_dir, root), (_a, api), (_b, web)) = (dir(), dir(), dir());
    let (_c, place) = dir();
    let store = place.join("folders.json");
    let mut first = agent(&root, Some(&store));
    say(&mut first, "first");
    first.add_folder(&api).unwrap();
    first.add_folder(&web).unwrap();
    assert!(first.remove_folder(&web) && !first.remove_folder(&web));
    first.set_thinking_level(Some(ThinkingLevel::High));
    first.save_session().unwrap();
    let (id, copy) = (first.session.id.clone(), first.fork().unwrap());
    drop(first);

    let other = saved(&root, "other", 1);
    let mut agent = agent(&root, Some(&store));
    for id in [&id, &copy] {
        agent.resume(Session::load(&root, id).unwrap());
        assert_eq!(agent.policy.folders, std::slice::from_ref(&api));
        assert_eq!(agent.config.thinking_level, Some(ThinkingLevel::High));
        assert!(agent.notes.is_empty(), "{:?}", agent.notes);
    }
    agent.change_session(&other).unwrap();
    assert!(agent.policy.folders.is_empty(), "they are of the other one");
    assert_eq!(agent.config.thinking_level, None);

    // What the file of a session says opens nothing, as it can come with a project.
    let mut foreign = Session::load(&root, &other).unwrap();
    foreign.folders = vec![web.clone()];
    agent.resume(foreign);
    assert!(agent.policy.folders.is_empty());
    assert!(agent.notes[0].contains("/add-dir"), "{:?}", agent.notes);
}

#[test]
fn a_folder_can_be_for_all_sessions_of_one_project() {
    let ((_dir, root), (_a, api), (_b, other)) = (dir(), dir(), dir());
    let (_c, place) = dir();
    let file = place.join("kestrel.toml");
    let added = ProjectFolder {
        project: root.clone(),
        folder: api.clone(),
    };
    let folders = |root: &Path| {
        let config = HarnessConfig::load(Some(&file), root).unwrap();
        let mut policy = WorkspacePolicy::new(root.into(), PermissionMode::ReadOnly).unwrap();
        policy.use_config(&config);
        policy.folders
    };
    for _ in 0..2 {
        HarnessConfig::add_project_folder(&file, &added).unwrap();
    }
    assert_eq!(folders(&root), [api]);
    assert!(folders(&other).is_empty());
    assert!(HarnessConfig::remove_project_folder(&file, &added).unwrap());
    assert!(!HarnessConfig::remove_project_folder(&file, &added).unwrap());
    assert!(folders(&root).is_empty());
}

#[test]
fn a_program_can_manage_the_sessions_of_the_server() {
    let ((_a, root), (_b, to)) = (dir(), dir());
    let ids = [saved(&root, "one", 1), saved(&root, "two", 2)];
    let mut agent = agent(&root, None);
    let mut ask = |method: &str, params: Value| -> Value {
        let line = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let reply = kestrel::server::handle_jsonrpc_line(&mut agent, &line.to_string());
        serde_json::from_str(&reply.unwrap()).unwrap()
    };
    let one = json!({ "session": ids[0] });
    ask("session.pin", json!({ "session": ids[1] }));
    let list = ask("session.list", json!({}));
    let list = &list["result"]["sessions"];
    assert_eq!(
        (&list[0]["title"], &list[0]["pinned"]),
        (&json!("two"), &json!(true))
    );
    assert_eq!(
        ask("session.archive", one.clone())["result"]["title"],
        "one"
    );
    let archived = ask("session.list", json!({ "archived": true }));
    assert_eq!(archived["result"]["sessions"][0]["session_id"], ids[0]);
    assert_eq!(ask("session.delete", one.clone())["result"], json!({}));
    assert!(ask("session.delete", one)["error"].is_object());
    let moved = ask("session.move", json!({ "session": ids[1], "folder": to }));
    assert_eq!(moved["result"]["session_id"], ids[1]);
    let folders = ask("session.add_folder", json!({ "folder": to }));
    assert_eq!(folders["result"]["folders"], json!([to]));
    let folders = ask("session.remove_folder", json!({ "folder": to }));
    assert_eq!(folders["result"]["folders"], json!([]));
}

#[cfg(unix)]
#[test]
fn the_command_line_manages_sessions() {
    let ((_a, root), (_b, to), (_c, home)) = (dir(), dir(), dir());
    let kestrel = |dir: &Path, args: &[&str]| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_kestrel"));
        let command = command.args(args).current_dir(dir).env_clear();
        let path = std::env::var_os("PATH").unwrap();
        let out = command.env("HOME", &home).env("PATH", path);
        let out = out.stdin(std::process::Stdio::null()).output().unwrap();
        let text = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8(text).unwrap())
    };
    saved(&root, "first", 2);
    saved(&root, "second", 1);
    let sessions = |args: &[&str]| kestrel(&root, &[&["sessions"], args].concat());
    assert!(sessions(&["pin", "2"]).0);
    assert!(
        sessions(&[]).1.contains("  1. 2 hours ago   pinned: first"),
        "{:?}",
        sessions(&[])
    );
    assert!(sessions(&["archive", "1"]).0);
    assert!(sessions(&["archived"]).1.contains("first"));
    assert!(!sessions(&[]).1.contains("first"));
    let (ok, said) = sessions(&["delete", "1"]);
    assert!(!ok && said.contains("--yes"), "{said}");
    assert!(sessions(&["delete", "--yes", "1"])
        .1
        .contains("Deleted: second"));

    // The folders of a session go along.
    let id = Session::archived(&root).unwrap()[0].id.clone();
    let (ok, said) = sessions(&["move", &id, to.to_str().unwrap()]);
    assert!(ok && said.contains("--resume"), "{said}");
    assert!(kestrel(&to, &["sessions", "archive", "--undo", &id]).0);
    assert_eq!(titles(&to), ["first"]);
}
