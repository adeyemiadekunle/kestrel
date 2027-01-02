//! Network access and rules for commands, images in the terminal app, and editors.

use kestrel::agent::{AgentConfig, AgentHarness};
use kestrel::config::HarnessConfig;
use kestrel::llm::capabilities::{ModelCapabilities, ModelSpec};
use kestrel::llm::normalize::PreparedRequest;
use kestrel::llm::transport::LlmError;
use kestrel::llm::types::*;
use kestrel::llm::{LlmClient, LlmProvider};
use kestrel::policy::{ApprovalDecision, ApprovalHandler, PermissionMode, WorkspacePolicy};
use kestrel::rules::{CommandRule, RuleAction};
use serde_json::{json, Value};
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex};
use tempfile::TempDir;

// ---- Commands ----

/// Answers all questions in the same way, and remembers them.
struct Answers(ApprovalDecision, Mutex<Vec<String>>);

impl Answers {
    fn new(decision: ApprovalDecision) -> Arc<Self> {
        Arc::new(Self(decision, Mutex::default()))
    }

    fn asked(&self) -> usize {
        self.1.lock().unwrap().len()
    }
}

impl ApprovalHandler for Answers {
    fn confirm(&self, summary: &str) -> bool {
        self.decide(summary).is_allowed()
    }

    fn decide(&self, summary: &str) -> ApprovalDecision {
        self.1.lock().unwrap().push(summary.into());
        self.0.clone()
    }
}

/// Allows the first question, and no other.
#[cfg(target_os = "macos")]
struct Once(Mutex<Vec<String>>);

#[cfg(target_os = "macos")]
impl ApprovalHandler for Once {
    fn confirm(&self, summary: &str) -> bool {
        let mut asked = self.0.lock().unwrap();
        asked.push(summary.into());
        asked.len() == 1
    }
}

fn harness(dir: &Path, mode: PermissionMode, approval: Arc<dyn ApprovalHandler>) -> AgentHarness {
    let client = Arc::new(LlmClient::from_spec("mock://echo", Default::default()));
    let mut policy = WorkspacePolicy::new(dir.into(), mode).unwrap();
    policy.approval = approval;
    AgentHarness::new(client, policy, AgentConfig::default())
}

#[test]
fn accept_edits_changes_files_but_asks_before_all_else() {
    let dir = TempDir::new().unwrap();
    let no = Answers::new(ApprovalDecision::Deny);
    let h = harness(dir.path(), PermissionMode::AcceptEdits, no.clone());
    let write = |path: &str| {
        let args = json!({ "path": path, "content": "text\n" });
        h.execute_tool("write_file", args)
    };
    let out = write("a.txt");
    assert!(!out.is_error, "{}", out.content);
    let edit = json!({ "path": "a.txt", "old_string": "text", "new_string": "other" });
    let out = h.execute_tool("edit_file", edit);
    assert!(!out.is_error, "{}", out.content);
    let now = || std::fs::read_to_string(dir.path().join("a.txt")).unwrap();
    assert_eq!(now(), "other\n");
    assert_eq!(no.asked(), 0, "an edit needs no question");

    // Commands, the tools of servers, and files that decide what Kestrel may do.
    let out = h.execute_tool("bash", json!({ "command": "echo x > a.txt" }));
    assert!(out.is_error && now() == "other\n", "{}", out.content);
    assert_eq!(no.asked(), 1);
    assert!(h.policy.may_ask_about("ls", false));
    assert!(h.policy.check_mcp_tool("docs", false).is_err());
    assert_eq!(no.asked(), 2);
    assert!(write("kestrel.toml").is_error);
    assert!(!dir.path().join("kestrel.toml").exists());
    assert!(write("../b.txt").is_error);
    assert!(!dir.path().join("../b.txt").exists());

    // What the user allowed for good needs no question here either.
    h.policy.rules.write().unwrap().push(CommandRule {
        command: "ls".into(),
        ..Default::default()
    });
    let asked = no.asked();
    assert!(h.policy.check_command("ls", false).is_ok());
    assert_eq!(no.asked(), asked);

    // Nobody to ask.
    let nobody = Arc::new(kestrel::policy::AutoApprovalHandler { allow: false });
    let h = harness(dir.path(), PermissionMode::AcceptEdits, nobody);
    let refused = h.policy.check_command("make", false).unwrap_err();
    assert!(
        refused.to_string().contains("kestrel rules add"),
        "{refused}"
    );
}

#[test]
fn modes_have_the_names_that_the_apps_show() {
    use PermissionMode::*;
    for (name, mode) in [
        ("read-only", ReadOnly),
        ("interactive", Interactive),
        ("manual", Interactive),
        ("accept-edits", AcceptEdits),
        ("workspace-write", WorkspaceWrite),
        ("auto", WorkspaceWrite),
    ] {
        assert_eq!(PermissionMode::named(name), Some(mode));
        // In the settings too.
        assert_eq!(
            serde_json::from_value::<PermissionMode>(json!(name)).unwrap(),
            mode
        );
        // Older versions have to understand what is saved.
        assert_eq!(serde_json::to_value(mode).unwrap(), mode.as_str());
    }
    assert_eq!(PermissionMode::named("anything"), None);
    let labels = [Interactive, AcceptEdits, WorkspaceWrite].map(|mode| mode.label());
    assert_eq!(labels, ["Manual", "Accept edits", "Auto"]);
    assert!(Interactive.is_stricter_than(AcceptEdits));
    assert!(AcceptEdits.is_stricter_than(WorkspaceWrite));
}

fn sandboxed() -> bool {
    kestrel::sandbox::use_helper(Path::new(env!("CARGO_BIN_EXE_kestrel")));
    kestrel::sandbox::os_sandbox_available()
}

#[cfg(unix)]
#[test]
fn a_command_gets_the_network_only_if_the_user_allows_it() {
    if !sandboxed() {
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = (&stream).write_all(b"hello\n");
        }
    });
    let command = format!("bash -c 'exec 3<>/dev/tcp/127.0.0.1/{port} && head -1 <&3'");
    let run = |h: &AgentHarness, network: bool| {
        h.execute_tool("bash", json!({ "command": command, "network": network }))
    };
    let dir = TempDir::new().unwrap();

    let yes = Answers::new(ApprovalDecision::AllowOnce);
    let nobody = Arc::new(kestrel::policy::AutoApprovalHandler { allow: false });
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, nobody);
    let out = run(&h, false);
    assert!(
        out.is_error && !out.content.contains("hello"),
        "{}",
        out.content
    );
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, yes.clone());
    h.execute_tool("bash", json!({ "command": "echo fine" }));
    assert_eq!(yes.asked(), 0, "a usual command runs without a question");
    let out = run(&h, true);
    assert!(out.content.contains("hello"), "{}", out.content);
    assert!(yes.1.lock().unwrap()[0].contains("with network access"));

    let no = Answers::new(ApprovalDecision::Deny);
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, no.clone());
    assert!(!run(&h, true).content.contains("hello"));
    assert_eq!(no.asked(), 1);

    // Nobody to ask.
    // A program that waits for the network without a word.
    let slow = json!({ "command": "npm() { sleep 5; }; npm install", "timeout_secs": 1 });
    let out = h.execute_tool("bash", slow).content;
    assert!(out.contains("had no network"), "{out}");
    // Another slow one, which only needs more time.
    let slow = json!({ "command": "echo compiling; sleep 5", "timeout_secs": 1 });
    let out = h.execute_tool("bash", slow).content;
    assert!(!out.contains("network"), "{out}");
    assert!(
        out.contains("timeout_secs") && out.contains("task_start"),
        "{out}"
    );

    let nobody = Arc::new(kestrel::policy::AutoApprovalHandler { allow: false });
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, nobody);
    let out = run(&h, true).content;
    assert!(out.contains("kestrel rules add"), "{out}");
    // Read-only stays read-only, whatever the rules say.
    let h = harness(dir.path(), PermissionMode::ReadOnly, yes);
    h.policy.rules.write().unwrap().push(CommandRule {
        command: "*".into(),
        network: true,
        ..Default::default()
    });
    assert!(h.policy.check_command(&command, true).is_err());
}

#[cfg(unix)]
#[test]
fn kestrel_asks_to_run_a_command_again_that_had_no_network() {
    if !sandboxed() {
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = (&stream).write_all(b"hello\n");
        }
    });
    let command = format!(
        "bash -c 'exec 3<>/dev/tcp/127.0.0.1/{port} && head -1 <&3' 2>&1 | grep hello \
         || {{ echo 'getaddrinfo ENOTFOUND example.com'; exit 1; }}"
    );
    let dir = TempDir::new().unwrap();
    let start = |decision| {
        let user = Answers::new(decision);
        let h = harness(dir.path(), PermissionMode::WorkspaceWrite, user.clone());
        (user, h)
    };
    // The model does not ask for the network.
    let run =
        |h: &AgentHarness, command: &str| h.execute_tool("bash", json!({ "command": command }));

    let (user, h) = start(ApprovalDecision::AllowOnce);
    let out = run(&h, &command);
    assert!(
        !out.is_error && out.content.contains("hello"),
        "{}",
        out.content
    );
    assert!(out.content.contains("second run"), "{}", out.content);
    {
        let asked = user.1.lock().unwrap();
        assert_eq!(asked.len(), 1);
        assert!(asked[0].contains("with network access"), "{}", asked[0]);
        assert!(asked[0].contains("failed without"), "{}", asked[0]);
        // "Always" in this session also counts if the model asks for the network itself.
        let category = kestrel::policy::ChannelApprovalHandler::category_for_summary;
        let by_model = asked[0].lines().take(2).collect::<Vec<_>>().join("\n");
        assert_eq!(category(&asked[0]), category(&by_model));
    }

    // No stays no, without a second question.
    let (user, h) = start(ApprovalDecision::Deny);
    for _ in 0..2 {
        let out = run(&h, &command);
        assert!(
            out.is_error && !out.content.contains("hello"),
            "{}",
            out.content
        );
        assert!(out.content.contains("does not want"), "{}", out.content);
        assert!(!out.content.contains("`network: true`"), "{}", out.content);
        assert_eq!(user.asked(), 1);
    }

    // What is saved has the network from the start.
    let (user, h) = start(ApprovalDecision::AlwaysSave);
    assert!(run(&h, &command).content.contains("second run"));
    let out = run(&h, &command).content;
    assert!(
        out.contains("hello") && !out.contains("second run"),
        "{out}"
    );
    assert_eq!(user.asked(), 1);

    // A rule from the settings does the same, and one that forbids it is not asked about.
    for (action, works) in [(RuleAction::Allow, true), (RuleAction::Deny, false)] {
        let (user, h) = start(ApprovalDecision::AllowOnce);
        h.policy.rules.write().unwrap().push(CommandRule {
            command: "bash *".into(),
            action,
            network: true,
            ..Default::default()
        });
        let script = format!("exec 3<>/dev/tcp/127.0.0.1/{port}\nhead -1 <&3\n");
        std::fs::write(dir.path().join("ask.sh"), script).unwrap();
        let out = run(&h, "bash ask.sh").content;
        assert_eq!(out.contains("hello"), works, "{out}");
        assert_eq!(user.asked(), 0);
    }

    // What changed something would change it twice. The model can run the rest.
    let (user, h) = start(ApprovalDecision::AllowOnce);
    for start in ["echo x > made.txt", "echo x >> more.txt"] {
        let out = run(&h, &format!("{start}; {command}")).content;
        assert!(out.contains("`network: true`"), "{out}");
    }
    assert_eq!(user.asked(), 0);
    // Another mistake is no reason to ask.
    run(&h, "echo 'expected 1, got 2'; exit 1");
    assert_eq!(user.asked(), 0);
}

#[cfg(target_os = "macos")]
#[test]
fn a_command_can_get_only_the_ports_of_this_computer() {
    if !sandboxed() {
        return;
    }
    let dir = TempDir::new().unwrap();
    let perl = |options: &str| {
        format!(
            "perl -MIO::Socket::INET -e 'IO::Socket::INET->new({options}) or die \"listen: $!\"; print \"open\"'"
        )
    };
    let port = perl("Listen => 1, LocalAddr => \"127.0.0.1\"");
    let yes = Answers::new(ApprovalDecision::AllowOnce);
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, yes.clone());
    let out = h.execute_tool("bash", json!({ "command": port })).content;
    assert!(out.contains("open") && out.contains("second run"), "{out}");
    let question = yes.1.lock().unwrap()[0].clone();
    assert!(question.contains("ports on this computer"), "{question}");
    assert!(!question.contains("network access"), "{question}");
    // It is not a rule about the whole network.
    assert!(kestrel::policy::ChannelApprovalHandler::save_label(&question).is_none());

    // With ports alone, the rest of the network stays closed. That is another question.
    let both = format!(
        "{port} && {}",
        perl("PeerAddr => \"192.0.2.1:80\", Timeout => 1").replace("listen:", "connect:")
    );
    let once = Arc::new(Once(Mutex::default()));
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, once.clone());
    h.execute_tool("bash", json!({ "command": both }));
    let asked = once.0.lock().unwrap();
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[1].contains("with network access"), "{asked:?}");
}

#[cfg(unix)]
#[test]
fn kestrel_asks_about_a_background_command_that_had_no_network() {
    if !sandboxed() {
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let dir = TempDir::new().unwrap();
    // It goes on once it has reached the other side.
    let script = format!(
        "exec 3<>/dev/tcp/127.0.0.1/{port} || {{ echo 'getaddrinfo ENOTFOUND x'; exit 1; }}\n\
         echo reached; sleep 30\n"
    );
    std::fs::write(dir.path().join("serve.sh"), script).unwrap();
    let run = |h: &AgentHarness, tool: &str, args: Value| h.execute_tool(tool, args).content;
    let start = |h: &AgentHarness| run(h, "task_start", json!({ "command": "bash serve.sh" }));

    let yes = Answers::new(ApprovalDecision::AllowOnce);
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, yes.clone());
    let out = start(&h);
    assert!(
        out.contains("started again") && out.contains("\"running\""),
        "{out}"
    );
    assert_eq!(yes.asked(), 1);
    assert!(yes.1.lock().unwrap()[0].contains("with network access"));
    assert_eq!(h.tasks.running_count(), 1);
    h.tasks.stop_all();

    // No stays no, and the model is not told to ask for it.
    let no = Answers::new(ApprovalDecision::Deny);
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, no.clone());
    for _ in 0..2 {
        let out = start(&h);
        assert!(
            out.contains("does not want") && out.contains("\"completed\""),
            "{out}"
        );
        assert_eq!(no.asked(), 1);
    }
    let id = h.tasks.list()[0].id.clone();
    let out = run(&h, "task_output", json!({ "id": id }));
    assert!(
        out.contains("ENOTFOUND") && !out.contains("network: true"),
        "{out}"
    );

    // Without anyone to ask, the model is told.
    let nobody = Arc::new(kestrel::policy::AutoApprovalHandler { allow: false });
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, nobody);
    assert!(start(&h).contains("`network: true`"));
    let id = h.tasks.list()[0].id.clone();
    assert!(run(&h, "task_output", json!({ "id": id })).contains("`network: true`"));

    // A command that works is not asked about.
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, yes.clone());
    run(&h, "task_start", json!({ "command": "echo fine" }));
    assert_eq!(yes.asked(), 1);
}

#[cfg(target_os = "macos")]
#[test]
fn a_server_in_the_background_can_get_its_port() {
    if !sandboxed() {
        return;
    }
    let dir = TempDir::new().unwrap();
    // As a watcher does, it goes on without its port.
    let command = "perl -MIO::Socket::INET -e '$| = 1; my $s = IO::Socket::INET->new(Listen => 1, \
                   LocalAddr => \"127.0.0.1\"); print $s ? \"open\\n\" : \"listen: $!\\n\"; sleep 30'";
    let yes = Answers::new(ApprovalDecision::AllowOnce);
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, yes.clone());
    let out = h
        .execute_tool("task_start", json!({ "command": command }))
        .content;
    assert!(out.contains("ports on this computer"), "{out}");
    assert!(yes.1.lock().unwrap()[0].contains("ports on this computer"));
    assert_eq!((yes.asked(), h.tasks.running_count()), (1, 1));
    let running = h
        .tasks
        .list()
        .into_iter()
        .find(|task| task.state.as_str() == "running");
    let (_, text) = h.tasks.output(&running.unwrap().id, 10).unwrap();
    assert!(text.contains("open"), "{text}");
    h.tasks.stop_all();
}

#[test]
fn a_required_hook_with_a_wrong_matcher_lets_nothing_through() {
    use kestrel::hooks::{HookConfig, HookEvent};
    let dir = TempDir::new().unwrap();
    let nobody = Arc::new(kestrel::policy::AutoApprovalHandler { allow: false });
    for required in [true, false] {
        let mut h = harness(dir.path(), PermissionMode::WorkspaceWrite, nobody.clone());
        let mut hook = HookConfig::new(HookEvent::PreToolUse, "exit 2");
        hook.matcher = Some("bash(".into());
        hook.required = required;
        h.set_hooks(vec![hook]);
        let out = h.execute_tool("list_dir", json!({ "path": "." }));
        assert_eq!(out.is_error, required, "{}", out.content);
        assert_eq!(out.content.contains("not a valid pattern"), required);
    }
}

#[test]
fn the_network_does_not_open_the_rest_of_the_sandbox() {
    if !sandboxed() {
        return;
    }
    let dir = TempDir::new().unwrap();
    let home = dirs::home_dir().unwrap();
    let name = format!(".kestrel-sandbox-test-{}", std::process::id());
    let yes = Answers::new(ApprovalDecision::AllowOnce);
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, yes);
    let command = format!("echo x > '{}'", home.join(&name).display());
    h.execute_tool("bash", json!({ "command": command, "network": true }));
    let written = home.join(&name).exists();
    let _ = std::fs::remove_file(home.join(&name));
    assert!(!written);
    #[cfg(target_os = "macos")]
    {
        // A local socket, as the one of Docker.
        let place = home.join(format!("{name}.sock"));
        let _ = std::fs::remove_file(&place);
        let listener = std::os::unix::net::UnixListener::bind(&place).unwrap();
        listener.set_nonblocking(true).unwrap();
        let command = format!("nc -U '{}' < /dev/null", place.display());
        h.execute_tool("bash", json!({ "command": command, "network": true }));
        let reached = listener.accept().is_ok();
        let _ = std::fs::remove_file(&place);
        assert!(!reached);
    }
}

#[test]
fn an_answer_can_be_saved_as_a_rule() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("settings/kestrel.toml");
    let always = Answers::new(ApprovalDecision::AlwaysSave);
    let mut h = harness(dir.path(), PermissionMode::Interactive, always.clone());
    h.policy.rules_file = Some(file.clone());
    h.policy.check_command("make all", false).unwrap();
    h.policy.check_command("make all", false).unwrap();
    assert_eq!(always.asked(), 1);
    h.policy.check_command("make other", false).unwrap();
    assert_eq!(always.asked(), 2, "it is for that exact command");

    // In the next session, but not in another project.
    let config = HarnessConfig::load(Some(&file), dir.path()).unwrap();
    assert!(config.unknown_settings.is_empty());
    assert_eq!(config.command_rules.len(), 2);
    let no = Answers::new(ApprovalDecision::Deny);
    let next = |place: &Path| {
        let h = harness(place, PermissionMode::Interactive, no.clone());
        *h.policy.rules.write().unwrap() = config.command_rules.clone();
        h.policy.check_command("make all", false).is_ok()
    };
    assert!(next(dir.path()));
    assert!(!next(TempDir::new().unwrap().path()));

    // It can be taken back.
    let root = h.policy.canonical_root.clone();
    assert!(HarnessConfig::remove_command_rule(&file, "make all", &root).unwrap());
    assert!(!HarnessConfig::remove_command_rule(&file, "make all", &root).unwrap());
}

/// A website that sends whoever asks for `/away` on to `localhost`.
fn website() -> u16 {
    use std::io::BufRead;
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut line = String::new();
            let mut request = BufReader::new(stream.try_clone().unwrap());
            request.read_line(&mut line).unwrap();
            let start = match line.contains("/away") {
                true => format!("302 Found\r\nLocation: http://localhost:{port}/new"),
                false => "200 OK\r\nContent-Type: text/plain".into(),
            };
            let reply = format!("HTTP/1.1 {start}\r\nContent-Length: 4\r\n\r\npage");
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    port
}

#[test]
fn each_website_is_asked_for() {
    use kestrel::llm::transport::DefaultHttpTransport;
    use kestrel::policy::{ApprovalRequest, AutoApprovalHandler, ChannelApprovalHandler};
    use kestrel::tools::{web_tools::WebFetchTool, Tool};

    let dir = TempDir::new().unwrap();
    let file = dir.path().join("settings/kestrel.toml");
    let port = website();
    let place = |host: &str, path: &str| format!("http://{host}:{port}/{path}");
    let open = |h: &AgentHarness, url: &str| {
        let tool = WebFetchTool::new(Arc::new(DefaultHttpTransport), true);
        tool.execute(json!({ "url": url }), &h.make_tool_context())
    };
    let write = PermissionMode::WorkspaceWrite;

    // The user sees the website and all of the address, also of the one that a page leads to.
    let yes = Answers::new(ApprovalDecision::AllowOnce);
    let h = harness(dir.path(), write, yes.clone());
    let page = open(&h, &place("127.0.0.1", "away?q=1"));
    assert!(page.content.ends_with("page"), "{}", page.content);
    let asked = yes.1.lock().unwrap().clone();
    let question = |host, path| format!("open the website {host}\n{}", place(host, path));
    let wanted = [
        question("127.0.0.1", "away?q=1"),
        question("localhost", "new"),
    ];
    assert_eq!(asked, wanted);

    // The website that a page leads to is not opened if only the first one is allowed.
    let no = Answers::new(ApprovalDecision::Deny);
    let h = harness(dir.path(), write, no.clone());
    *h.policy.web_hosts.write().unwrap() = vec!["127.0.0.1".into()];
    let page = open(&h, &place("127.0.0.1", "away"));
    assert!(page.is_error && page.content.contains("localhost"));
    assert_eq!(no.asked(), 1);

    // For this session: one question for each website, however many pages are opened at once.
    let (questions, asked) = mpsc::channel::<ApprovalRequest>();
    let user = std::thread::spawn(move || {
        let mut count = 0;
        for request in asked {
            count += 1;
            assert!(request.can_be_saved());
            std::thread::sleep(std::time::Duration::from_millis(50));
            let answer = ApprovalDecision::AlwaysAllowCategory;
            request.reply_tx.send(answer).unwrap();
        }
        count
    });
    let h = harness(
        dir.path(),
        write,
        Arc::new(ChannelApprovalHandler::new(questions)),
    );
    std::thread::scope(|scope| {
        for path in ["a", "b", "c"] {
            let (h, url) = (&h, place("127.0.0.1", path));
            scope.spawn(move || assert!(!open(h, &url).is_error));
        }
    });
    assert!(!open(&h, &place("localhost", "d")).is_error);
    drop(h);
    assert_eq!(user.join().unwrap(), 2);

    // From now on, in all projects. Other names are other websites.
    let always = Answers::new(ApprovalDecision::AlwaysSave);
    let mut h = harness(dir.path(), write, always.clone());
    h.policy.rules_file = Some(file.clone());
    for host in ["localhost", "LOCALHOST"] {
        assert!(!open(&h, &place(host, "")).is_error);
    }
    assert_eq!(always.asked(), 1);
    let config = HarnessConfig::load(Some(&file), dir.path()).unwrap();
    assert_eq!(config.web_hosts, ["localhost"]);

    // Without anybody to ask, only what the settings allow.
    let mut h = harness(
        dir.path(),
        write,
        Arc::new(AutoApprovalHandler { allow: false }),
    );
    h.policy.use_config(&config);
    assert!(!open(&h, &place("localhost", "")).is_error);
    let page = open(&h, &place("127.0.0.1", ""));
    assert!(page.is_error && page.content.contains("web_hosts"));
    for (entry, is_enough) in [("*", true), ("*.0.0.1", true), ("*.7.0.0.1", false)] {
        *h.policy.web_hosts.write().unwrap() = vec![entry.into()];
        assert_eq!(!open(&h, &place("127.0.0.1", "")).is_error, is_enough);
    }
    h.policy.mode = PermissionMode::ReadOnly;
    assert!(open(&h, &place("127.0.0.1", "")).is_error);
}

#[test]
fn rules_also_restrict() {
    let dir = TempDir::new().unwrap();
    let yes = Answers::new(ApprovalDecision::AllowOnce);
    let h = harness(dir.path(), PermissionMode::WorkspaceWrite, yes.clone());
    let rule = |command: &str, action| CommandRule {
        command: command.into(),
        action,
        ..Default::default()
    };
    *h.policy.rules.write().unwrap() = vec![
        rule("git push *", RuleAction::Deny),
        rule("make deploy", RuleAction::Ask),
    ];
    let out = h.execute_tool("bash", json!({ "command": "true && git push origin main" }));
    assert!(
        out.is_error && out.content.contains("git push *"),
        "{}",
        out.content
    );
    assert_eq!(yes.asked(), 0);
    h.policy.check_command("make deploy", false).unwrap();
    assert_eq!(yes.asked(), 1);
    assert!(h.policy.may_ask_about("make deploy", false));
    assert!(!h.policy.may_ask_about("make", false));
}

#[test]
fn a_project_cannot_allow_commands_by_itself() {
    let dir = TempDir::new().unwrap();
    let text = "[[command_rules]]\ncommand = \"*\"\nnetwork = true\n\
                [[command_rules]]\ncommand = \"git push *\"\naction = \"deny\"\n";
    std::fs::write(dir.path().join("kestrel.toml"), text).unwrap();
    let config = HarnessConfig::load(None, dir.path()).unwrap();
    let here = config.command_rules.iter().filter(|r| r.project.is_none());
    let rules: Vec<_> = here.collect();
    assert!(!rules.iter().any(|r| r.command == "*"));
    assert!(rules.iter().any(|r| r.action == RuleAction::Deny));
    let ignored = config.ignored_workspace_settings.join("\n");
    assert!(ignored.contains("command_rule: *"), "{ignored}");
}

// ---- Editors ----

/// Answers each request with what the function makes of it.
struct Answer<F>(F, Mutex<usize>);

impl<F: Fn(usize, &CompletionRequest) -> Message + Send + Sync> LlmProvider for Answer<F> {
    fn complete(
        &self,
        prep: &PreparedRequest,
        _caps: &ModelCapabilities,
        _on_event: Option<&mut dyn FnMut(StreamEvent)>,
    ) -> Result<CompletionResponse, LlmError> {
        let mut count = self.1.lock().unwrap();
        *count += 1;
        let message = (self.0)(*count, &prep.request);
        Ok(CompletionResponse {
            stop_reason: match message.has_tool_calls() {
                true => StopReason::ToolUse,
                false => StopReason::EndTurn,
            },
            message,
            model: "test".into(),
            raw_provider: "test".into(),
            usage: TokenUsage::default(),
        })
    }
}

fn call(name: &str, arguments: Value) -> Message {
    let mut message = Message::assistant_text("");
    message.parts = vec![ContentPart::ToolCall(ToolCall {
        id: "same".into(),
        name: name.into(),
        arguments,
        thought_signature: None,
    })];
    message
}

struct Lines(mpsc::Receiver<String>, Vec<u8>);

impl Read for Lines {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.1.is_empty() {
            match self.0.recv() {
                Ok(line) => self.1 = format!("{line}\n").into_bytes(),
                Err(_) => return Ok(0),
            }
        }
        let n = buf.len().min(self.1.len());
        buf[..n].copy_from_slice(&self.1[..n]);
        self.1.drain(..n);
        Ok(n)
    }
}

struct Out(mpsc::Sender<Value>, Vec<u8>);

impl Write for Out {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.1.extend(buf);
        while let Some(end) = self.1.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.1.drain(..=end).collect();
            let _ = self.0.send(serde_json::from_slice(&line).unwrap());
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Plays the editor.
struct Editor {
    input: Option<mpsc::Sender<String>>,
    out: mpsc::Receiver<Value>,
    server: Option<std::thread::JoinHandle<()>>,
    next: u64,
}

impl Editor {
    fn new(
        answer: impl Fn(usize, &CompletionRequest) -> Message + Clone + Send + Sync + 'static,
    ) -> Self {
        let (input, lines) = mpsc::channel();
        let (sender, out) = mpsc::channel();
        let open = move |dir: &Path, _servers: Vec<_>, asks: Arc<dyn ApprovalHandler>| {
            let spec = ModelSpec::parse("anthropic/claude-opus-5-6");
            let caps = ModelCapabilities::infer(&spec);
            let provider = Arc::new(Answer(answer.clone(), Mutex::new(0)));
            let client = LlmClient::with_custom_provider(spec, caps, provider);
            let mut policy = WorkspacePolicy::new(dir.into(), PermissionMode::Interactive)?;
            policy.approval = asks;
            policy.rules_file = Some(dir.join("rules.toml"));
            let config = AgentConfig {
                verify: false,
                ..Default::default()
            };
            let mut harness = AgentHarness::new(Arc::new(client), policy, config);
            harness.undo_dir = Some(dir.join(".kestrel/undo"));
            Ok((harness, HarnessConfig::default()))
        };
        let server = std::thread::spawn(move || {
            let lines = BufReader::new(Lines(lines, Vec::new()));
            kestrel::acp::serve(lines, Out(sender, Vec::new()), Box::new(open)).unwrap();
        });
        Self {
            input: Some(input),
            out,
            server: Some(server),
            next: 0,
        }
    }

    fn send(&self, message: Value) {
        self.input
            .as_ref()
            .unwrap()
            .send(message.to_string())
            .unwrap();
    }

    fn ask(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        self.send(json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params }));
        self.next
    }

    /// The messages up to the first that fits, which is the last one.
    fn until(&self, fits: impl Fn(&Value) -> bool) -> Vec<Value> {
        let mut seen = Vec::new();
        loop {
            let limit = std::time::Duration::from_secs(20);
            let Ok(message) = self.out.recv_timeout(limit) else {
                panic!("nothing more came after {seen:#?}");
            };
            let found = fits(&message);
            seen.push(message);
            if found {
                return seen;
            }
        }
    }

    fn reply(&mut self, method: &str, params: Value) -> (Vec<Value>, Value) {
        let id = self.ask(method, params);
        let mut seen = self.until(|m| m["id"] == id && m["method"].is_null());
        let last = seen.pop().unwrap();
        (seen, last)
    }

    fn open(&mut self, dir: &Path) -> String {
        let (_, reply) = self.reply("session/new", json!({ "cwd": dir, "mcpServers": [] }));
        let id = reply["result"]["sessionId"].as_str();
        id.unwrap_or_else(|| panic!("{reply}")).to_string()
    }

    fn prompt(&mut self, session: &str, text: &str) -> u64 {
        let prompt = json!([{ "type": "text", "text": text }]);
        self.ask(
            "session/prompt",
            json!({ "sessionId": session, "prompt": prompt }),
        )
    }

    fn choose(&self, question: &Value, option: &str) {
        let outcome = json!({ "outcome": "selected", "optionId": option });
        let result = json!({ "outcome": outcome });
        self.send(json!({ "jsonrpc": "2.0", "id": question["id"], "result": result }));
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.input.take();
        let ended = self.server.take().unwrap().join();
        assert!(ended.is_ok() || std::thread::panicking());
    }
}

fn is_question(message: &Value) -> bool {
    message["method"] == "session/request_permission"
}

fn updates<'a>(seen: &'a [Value], kind: &str) -> Vec<&'a Value> {
    let updates = seen.iter().map(|m| &m["params"]["update"]);
    updates.filter(|u| u["sessionUpdate"] == kind).collect()
}

fn said(seen: &[Value], kind: &str) -> String {
    let texts = updates(seen, kind).into_iter();
    texts
        .map(|u| u["content"]["text"].as_str().unwrap())
        .collect()
}

#[test]
fn an_editor_shows_what_the_model_asks() {
    let dir = TempDir::new().unwrap();
    let mut editor = Editor::new(|n, _| match n {
        1 | 2 | 4 | 6 => call(
            "ask_user",
            json!({ "question": "Which one?", "options": ["The first", "The second"] }),
        ),
        _ => Message::assistant_text("All done."),
    });
    let session = editor.open(dir.path());
    let turn = editor.prompt(&session, "Do it");
    for (choice, told) in [("1", "answered: The second"), ("none", "gave no answer")] {
        let question = editor.until(is_question).pop().unwrap();
        let params = &question["params"];
        assert_eq!(params["toolCall"]["title"], "Which one?", "{question}");
        assert_eq!(params["options"][1]["name"], "The second", "{question}");
        editor.choose(&question, choice);
        let done = editor
            .until(|m| m["params"]["update"]["status"] == "completed")
            .pop()
            .unwrap();
        assert!(done.to_string().contains(told), "{done}");
    }
    editor.until(|m| m["id"] == json!(turn));

    // The words of the user only count from an editor that has a place for them.
    for (takes_words, told) in [(false, "gave no answer"), (true, "answered: A third")] {
        let ours = json!({ "kestrel": { "takesOwnWords": takes_words } });
        let params =
            json!({ "protocolVersion": 1, "clientCapabilities": { "_meta": ours.clone() } });
        editor.reply("initialize", params);
        let asked = editor.prompt(&session, "Ask again");
        let question = editor.until(is_question).pop().unwrap();
        let shown = question["params"]["_meta"] == ours;
        assert_eq!(shown, takes_words, "{question}");
        let outcome = json!({ "outcome": "selected", "optionId": "none" });
        let words = json!({ "kestrel": { "answer": " A third " } });
        let result = json!({ "outcome": outcome, "_meta": words });
        editor.send(json!({ "jsonrpc": "2.0", "id": question["id"], "result": result }));
        let seen = editor.until(|m| m["id"] == json!(asked));
        assert!(json!(seen).to_string().contains(told), "{seen:?}");
    }

    let limit = editor.prompt(&session, "/limit 2.50");
    let seen = editor.until(|m| m["id"] == json!(limit));
    let said = said(&seen, "agent_message_chunk");
    assert!(said.contains("stops at $2.50"), "{said}");

    // How much the model thinks, as an option and as a command.
    let thinking = |seen: &[Value]| {
        let options = updates(seen, "config_option_update").pop().unwrap()["configOptions"].clone();
        let options = options.as_array().unwrap().iter();
        let option = options.clone().find(|o| o["category"] == "thought_level");
        option.unwrap().clone()
    };
    let params = json!({ "sessionId": session, "configId": "thinking", "value": "max" });
    let set = editor.ask("session/set_config_option", params);
    let seen = editor.until(|m| m["id"] == json!(set));
    assert_eq!(thinking(&seen)["currentValue"], "max", "{seen:?}");
    assert_eq!(thinking(&seen)["options"].as_array().unwrap().len(), 6);
    let command = editor.prompt(&session, "/thinking low");
    let seen = editor.until(|m| m["id"] == json!(command));
    assert_eq!(thinking(&seen)["currentValue"], "low", "{seen:?}");
    let params = json!({ "sessionId": session, "configId": "thinking", "value": "much" });
    let (_, refused) = editor.reply("session/set_config_option", params);
    assert!(refused["error"].is_object(), "{refused}");

    // Back to before a message, and a name.
    for (command, expected) in [
        ("/rewind", "1. "),
        ("/rename Colors", "called Colors now"),
        ("/export", "Wrote the conversation to"),
        ("/fork", "as a copy"),
        ("/tokens", "What fills the context"),
        ("/agents", "No subagents are set up"),
        ("/compact the names", "tokens now instead of"),
        ("/rewind 1", "back to before that message"),
        ("/rewind 99", ""),
    ] {
        let asked = editor.prompt(&session, command);
        let seen = editor.until(|m| m["id"] == json!(asked));
        let answer = crate::said(&seen, "agent_message_chunk");
        assert!(answer.contains(expected), "{command}: {seen:?}");
        let failed = seen.last().unwrap()["error"].is_object();
        assert_eq!(failed, command == "/rewind 99", "{command}: {seen:?}");
        let info = updates(&seen, "session_info_update");
        assert_eq!(info.len(), usize::from(command.starts_with("/rename")));
        assert!(info.iter().all(|info| info["title"] == "Colors"));
    }
}

#[test]
fn an_editor_shows_the_work_and_answers_questions() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("a.txt"), "old\n").unwrap();
    let mut editor = Editor::new(|n, _| match n {
        1 => call("write_file", json!({ "path": "a.txt", "content": "new\n" })),
        2 | 3 => call(
            "write_file",
            json!({ "path": "b.txt", "content": "more\n" }),
        ),
        _ => Message::assistant_text("All done."),
    });
    let (_, hello) = editor.reply("initialize", json!({ "protocolVersion": 1 }));
    assert_eq!(hello["result"]["protocolVersion"], 1);
    assert_eq!(hello["result"]["agentCapabilities"]["loadSession"], true);
    let session = editor.open(dir.path());
    let commands =
        editor.until(|m| !updates(std::slice::from_ref(m), "available_commands_update").is_empty());
    assert!(commands[0].to_string().contains("\"review\""));
    // How full the context is, before anything is said, after each step, and with its parts.
    let is_usage = |m: &Value| !updates(std::slice::from_ref(m), "usage_update").is_empty();
    let first = editor.until(is_usage).pop().unwrap()["params"]["update"].clone();
    let ours = &first["_meta"]["kestrel"];
    assert!(first["used"].as_u64() > Some(0) && first["used"].as_u64() < first["size"].as_u64());
    assert!(
        ours["compactAt"].as_u64() <= first["size"].as_u64(),
        "{first}"
    );
    assert!(ours["parts"][0]["tokens"].as_u64() > Some(0), "{first}");
    assert_eq!(first["cost"]["currency"], "USD");

    let turn = editor.prompt(&session, "change it");
    let mut seen = editor.until(is_question);
    let question = seen.last().unwrap().clone();
    let shown = updates(&seen, "tool_call")[0].clone();
    assert_eq!(shown["kind"], "edit");
    assert_eq!(shown["content"][0]["oldText"], "old\n");
    assert_eq!(shown["content"][0]["newText"], "new\n");
    assert_eq!(
        question["params"]["toolCall"]["toolCallId"],
        shown["toolCallId"]
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "old\n"
    );
    // One turn at a time.
    let second = editor.prompt(&session, "and this");
    let refused = editor.until(|m| m["id"] == second).pop().unwrap();
    assert!(refused["error"]["message"]
        .as_str()
        .unwrap()
        .contains("running"));

    editor.choose(&question, "session");
    seen = editor.until(|m| m["id"] == turn);
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    assert!(
        !seen.iter().any(is_question),
        "it was allowed for the session"
    );
    assert_eq!(said(&seen, "agent_message_chunk"), "All done.");
    let used = updates(&seen, "usage_update").pop().unwrap()["used"].as_u64();
    assert!(used > first["used"].as_u64(), "{seen:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("b.txt")).unwrap(),
        "more\n"
    );
    // The model repeats its ids; the editor must not mix the calls up.
    let next = updates(&seen, "tool_call")[0];
    assert_ne!(next["toolCallId"], shown["toolCallId"]);

    let undo = editor.prompt(&session, "/undo");
    let seen = editor.until(|m| m["id"] == undo);
    assert!(said(&seen, "agent_message_chunk").contains("Took back"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "old\n"
    );
}

#[test]
fn an_editor_compacts_whenever_the_user_asks() {
    let dir = TempDir::new().unwrap();
    let mut editor = Editor::new(|_, _| Message::assistant_text("All done."));
    let session = editor.open(dir.path());
    let empty = editor.prompt(&session, "/compact");
    let seen = editor.until(|m| m["id"] == json!(empty));
    let answer = said(&seen, "agent_message_chunk");
    assert!(answer.contains("nothing to compact yet"), "{answer}");
    let mut before = None;
    for text in [
        "a line of a log\n".repeat(12_000).as_str(),
        "b",
        "c",
        "d",
        "e",
    ] {
        let asked = editor.prompt(&session, text);
        let seen = editor.until(|m| m["id"] == json!(asked));
        before = updates(&seen, "usage_update").pop().unwrap()["used"].as_u64();
    }
    // This is less than half of what fits.
    assert!(before < Some(100_000), "{before:?}");
    let asked = editor.prompt(&session, "/compact");
    let seen = editor.until(|m| m["id"] == json!(asked));
    let answer = said(&seen, "agent_message_chunk");
    assert!(answer.contains("tokens now instead of"), "{answer}");
    let usage = updates(&seen, "usage_update").pop().unwrap()["used"].as_u64();
    assert!(usage < before, "{usage:?}, {before:?}");
}

#[test]
fn only_a_clear_yes_from_the_editor_counts() {
    let dir = TempDir::new().unwrap();
    let mut editor = Editor::new(|n, _| match n % 2 {
        1 => call("bash", json!({ "command": "touch made" })),
        _ => Message::assistant_text("ok"),
    });
    let session = editor.open(dir.path());
    let answers = [
        json!({ "result": { "outcome": { "outcome": "cancelled" } } }),
        json!({ "result": { "outcome": { "outcome": "selected", "optionId": "surprise" } } }),
        json!({ "result": { "outcome": { "outcome": "other", "optionId": "once" } } }),
        json!({ "result": {} }),
        json!({ "error": { "code": -32601, "message": "unknown" } }),
    ];
    for mut answer in answers {
        let turn = editor.prompt(&session, "go");
        let question = editor.until(is_question).pop().unwrap();
        let text = question["params"]["toolCall"]["content"][0]["content"]["text"].as_str();
        assert!(text.unwrap().contains("touch made"));
        answer["jsonrpc"] = json!("2.0");
        answer["id"] = question["id"].clone();
        editor.send(answer.clone());
        editor.until(|m| m["id"] == turn);
        assert!(!dir.path().join("made").exists(), "{answer}");
    }
    let turn = editor.prompt(&session, "go");
    let question = editor.until(is_question).pop().unwrap();
    editor.choose(&question, "project");
    editor.until(|m| m["id"] == turn);
    let rules = std::fs::read_to_string(dir.path().join("rules.toml")).unwrap();
    assert!(rules.contains("touch made"), "{rules}");
    #[cfg(unix)]
    assert!(dir.path().join("made").exists());
}

#[test]
fn a_stop_ends_the_turn_even_while_a_question_is_open() {
    let dir = TempDir::new().unwrap();
    let mut editor = Editor::new(|n, _| match n {
        1 => call("write_file", json!({ "path": "a", "content": "x" })),
        _ => Message::assistant_text("I am back."),
    });
    let session = editor.open(dir.path());
    let turn = editor.prompt(&session, "go");
    editor.until(is_question);
    // It does not answer the question.
    let cancel = json!({ "sessionId": session });
    editor.send(json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": cancel }));
    let seen = editor.until(|m| m["id"] == turn);
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "cancelled");
    assert!(!dir.path().join("a").exists());
    let turn = editor.prompt(&session, "again");
    let seen = editor.until(|m| m["id"] == turn);
    assert_eq!(seen.last().unwrap()["result"]["stopReason"], "end_turn");
    assert_eq!(said(&seen, "agent_message_chunk"), "I am back.");
}

#[test]
fn an_editor_can_name_more_folders() {
    let (dir, other) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let file = other.path().join("a.txt");
    std::fs::write(&file, "from the other folder").unwrap();
    let read = json!({ "path": file });
    let mut editor = Editor::new(move |_, request: &CompletionRequest| {
        let last = &request.messages.last().unwrap().parts[0];
        match last {
            ContentPart::ToolResult(result) => Message::assistant_text(&result.content),
            _ => call("read_file", read.clone()),
        }
    });
    let start = json!({ "protocolVersion": 1, "clientCapabilities": {} });
    let (_, about) = editor.reply("initialize", start);
    let can = &about["result"]["agentCapabilities"]["sessionCapabilities"];
    assert!(can["additionalDirectories"].is_object(), "{about}");

    let place = |folders: Value| json!({ "cwd": dir.path(), "mcpServers": [], "additionalDirectories": folders });
    let read_in = |editor: &mut Editor, id: &str| {
        let turn = editor.prompt(id, "go");
        let seen = editor.until(|m| m["id"] == turn);
        said(&seen, "agent_message_chunk")
    };
    let (_, reply) = editor.reply("session/new", place(json!([other.path()])));
    let with = reply["result"]["sessionId"].as_str().unwrap().to_string();
    let text = read_in(&mut editor, &with);
    assert!(text.contains("from the other folder"), "{text}");

    // The editor names them each time. Without that, the session has none.
    let again = json!({ "sessionId": with, "cwd": dir.path(), "mcpServers": [] });
    editor.reply("session/resume", again);
    let text = read_in(&mut editor, &with);
    assert!(!text.contains("from the other folder"), "{text}");
    let more = editor.prompt(&with, &format!("/add-dir {}", other.path().display()));
    editor.until(|m| m["id"] == more);
    let text = read_in(&mut editor, &with);
    assert!(text.contains("from the other folder"), "{text}");

    let missing = other.path().join("missing");
    for wrong in [
        json!("x"),
        json!(null),
        json!([1]),
        json!(["relative"]),
        json!([missing]),
    ] {
        let (_, reply) = editor.reply("session/new", place(wrong.clone()));
        assert_eq!(reply["error"]["code"], -32602, "{wrong}: {reply}");
    }
}

/// The extension for VS Code shows it. The protocol has nothing for it.
#[cfg(unix)]
#[test]
fn an_editor_hears_when_a_background_command_ends() {
    let dir = TempDir::new().unwrap();
    let mut editor = Editor::new(|n, _: &CompletionRequest| match n {
        1 => call("task_start", json!({ "command": "sleep 1; exit 4" })),
        _ => Message::assistant_text("It runs."),
    });
    let session = editor.open(dir.path());
    let turn = editor.prompt(&session, "go");
    let question = editor.until(is_question).pop().unwrap();
    editor.choose(&question, "once");
    let is_news = |m: &Value| m["method"] == "_kestrel/task_ended";
    let mut seen = editor.until(|m| m["id"] == turn || is_news(m));
    // A command that ends soon can do so before its start is reported.
    if seen.iter().any(is_news) {
        seen.extend(editor.until(|m| m["id"] == turn));
    } else {
        seen.extend(editor.until(is_news));
    }
    let news = seen.iter().find(|m| is_news(m)).unwrap();
    assert_eq!(news["params"]["sessionId"], session);
    let text = news["params"]["text"].as_str().unwrap();
    assert!(
        text.contains("sleep 1; exit 4") && text.contains("exit code 4"),
        "{text}"
    );
    // Tells the chat which of its commands has ended.
    assert_eq!(news["params"]["exitCode"], 4);
    let id = news["params"]["taskId"].as_str().unwrap();
    let names_it = |m: &Value| m["params"]["update"]["content"].to_string().contains(id);
    assert!(seen.iter().any(names_it), "{id}");
}

#[test]
fn an_editor_can_go_on_with_an_earlier_session() {
    let dir = TempDir::new().unwrap();
    let answer = |_: usize, request: &CompletionRequest| {
        let known = format!("{:?}", request.messages).contains("the first question");
        Message::assistant_text(if known { "I know it." } else { "No idea." })
    };
    let session = {
        let mut editor = Editor::new(answer);
        let session = editor.open(dir.path());
        let turn = editor.prompt(&session, "the first question");
        editor.until(|m| m["id"] == turn);
        session
    };
    let mut editor = Editor::new(answer);
    let (_, list) = editor.reply("session/list", json!({ "cwd": dir.path() }));
    let entry = &list["result"]["sessions"][0];
    assert_eq!(entry["sessionId"], session);
    assert_eq!(entry["title"], "the first question");
    let place = json!({ "sessionId": session, "cwd": dir.path(), "mcpServers": [] });
    let (seen, _) = editor.reply("session/load", place.clone());
    assert_eq!(said(&seen, "user_message_chunk"), "the first question");
    assert_eq!(said(&seen, "agent_message_chunk"), "I know it.");
    let turn = editor.prompt(&session, "and now?");
    let seen = editor.until(|m| m["id"] == turn);
    assert_eq!(said(&seen, "agent_message_chunk"), "I know it.");
    let (seen, reply) = editor.reply("session/resume", place);
    assert!(reply["error"].is_null() && said(&seen, "user_message_chunk").is_empty());

    for (method, params) in [
        (
            "session/load",
            json!({ "sessionId": "../../x", "cwd": dir.path(), "mcpServers": [] }),
        ),
        (
            "session/new",
            json!({ "cwd": "relative", "mcpServers": [] }),
        ),
        (
            "session/prompt",
            json!({ "sessionId": "none", "prompt": [] }),
        ),
        (
            "session/set_mode",
            json!({ "sessionId": session, "modeId": "everything" }),
        ),
        ("session/other", json!({})),
    ] {
        let (_, reply) = editor.reply(method, params);
        assert!(reply["error"]["message"].is_string(), "{method}: {reply}");
    }
    // Read-only is offered only while the session is, so that the editor can show it.
    let mut choose = |value: &str| {
        let mode = json!({ "sessionId": session, "configId": "mode", "value": value });
        let (_, reply) = editor.reply("session/set_config_option", mode);
        let option = &reply["result"]["configOptions"][0];
        assert_eq!(option["currentValue"], value);
        let names = option["options"].as_array().unwrap().iter();
        names.map(|mode| mode["name"].clone()).collect::<Vec<_>>()
    };
    let usual = ["Manual", "Accept edits", "Auto"];
    assert_eq!(choose("accept-edits"), usual);
    assert_eq!(choose("read-only")[0], "Read only");
    assert_eq!(choose("interactive"), usual);
}

#[test]
fn an_earlier_session_shows_its_steps_again() {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
    let answer = |n: usize, _: &CompletionRequest| match n {
        1 => call("read_file", json!({ "path": "a.txt" })),
        2 => call(
            "edit_file",
            json!({ "path": "a.txt", "old_string": "one", "new_string": "two" }),
        ),
        3 => call("read_file", json!({ "path": "missing.txt" })),
        // It was read before, so this is not a new file, and what it held is not known later.
        4 => call(
            "write_file",
            json!({ "path": "a.txt", "content": "three\n" }),
        ),
        5 => call("write_file", json!({ "path": "b.txt", "content": "new\n" })),
        _ => Message::assistant_text("Done."),
    };
    let steps = |seen: &[Value]| -> Vec<Value> {
        let updates = seen.iter().map(|m| m["params"]["update"].clone());
        updates
            .filter(|u| u["sessionUpdate"] == "tool_call")
            .collect()
    };
    let titles = |steps: &[Value]| -> Vec<String> {
        let title = |step: &Value| format!("{} {}", step["title"], step["status"]).replace('"', "");
        steps.iter().map(title).collect()
    };
    let mut editor = Editor::new(answer);
    let session = editor.open(dir.path());
    editor.reply(
        "session/set_mode",
        json!({ "sessionId": session, "modeId": "accept-edits" }),
    );
    let turn = editor.prompt(&session, "go");
    let seen = editor.until(|m| m["id"] == turn);
    // A step that is over is told in the past.
    let ended = seen.iter().map(|m| &m["params"]["update"]);
    let ended = ended.filter(|u| u["sessionUpdate"] == "tool_call_update");
    let ended: Vec<_> = ended.map(|u| u["title"].as_str()).collect();
    let [read, edited, new] = ["Read a.txt", "Edited a.txt", "Edited b.txt"].map(Some);
    assert_eq!(ended, [read, edited, None, edited, new]);

    let place = json!({ "sessionId": session, "cwd": dir.path(), "mcpServers": [] });
    editor.reply("session/close", json!({ "sessionId": session }));
    let (seen, reply) = editor.reply("session/load", place.clone());
    let shown = steps(&seen);
    assert_eq!(
        titles(&shown),
        [
            "Read a.txt completed",
            "Edited a.txt completed",
            "Reading missing.txt failed",
            "Edited a.txt completed",
            "Edited b.txt completed",
        ]
    );
    let change = &shown[1]["content"][0];
    assert_eq!(
        (&change["oldText"], &change["newText"]),
        (&json!("one"), &json!("two"))
    );
    assert!(shown[0]["content"].is_null(), "{}", shown[0]);
    assert_eq!(shown[3]["content"][0]["type"], "content");
    assert_eq!(shown[4]["content"][0]["type"], "diff");
    assert!(shown[4]["content"][0]["oldText"].is_null());
    assert_eq!(said(&seen, "agent_message_chunk"), "Done.");
    assert_eq!(reply["result"]["_meta"]["kestrel"]["canUndo"], true);

    // What was undone is not offered again.
    let turn = editor.prompt(&session, "/undo");
    editor.until(|m| m["id"] == turn);
    editor.reply("session/close", json!({ "sessionId": session }));
    let (seen, reply) = editor.reply("session/load", place);
    assert_eq!(steps(&seen).len(), 5);
    assert_eq!(reply["result"]["_meta"]["kestrel"]["canUndo"], false);
}

#[test]
fn an_earlier_session_leaves_out_what_only_the_model_was_told() {
    let dir = TempDir::new().unwrap();
    let write = |path: &str| call("write_file", json!({ "path": path, "content": "new" }));
    let mut editor = Editor::new(move |n, _| match n {
        // The first one waits, as the message has a question in it.
        1 | 2 => write("a.txt"),
        3 => Message::assistant_text("Done."),
        _ => write("b.txt"),
    });
    let session = editor.open(dir.path());
    let turn = editor.prompt(&session, "Can you add a.txt?");
    let question = editor.until(is_question).pop().unwrap();
    editor.choose(&question, "once");
    let seen = editor.until(|m| m["id"] == turn);
    assert!(dir.path().join("a.txt").exists(), "{seen:#?}");
    editor.prompt(&session, "Add b.txt");
    editor.until(is_question);
    let cancel = json!({ "sessionId": session });
    editor.send(json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": cancel }));
    editor.until(|m| m["result"]["stopReason"] == "cancelled");

    editor.reply("session/close", json!({ "sessionId": session }));
    let place = json!({ "sessionId": session, "cwd": dir.path(), "mcpServers": [] });
    let (seen, _) = editor.reply("session/load", place);
    let steps = updates(&seen, "tool_call").into_iter();
    let steps: Vec<_> = steps
        .map(|step| (step["title"].as_str().unwrap(), step["status"].as_str()))
        .collect();
    let (done, failed) = (Some("completed"), Some("failed"));
    assert_eq!(steps, [("Edited a.txt", done), ("Editing b.txt", failed)]);
    let answers = updates(&seen, "agent_message_chunk");
    assert_eq!(said(&seen, "agent_message_chunk"), "Done.\n\n_(Stopped.)_");
    let is_stopped = |u: &&&Value| u["_meta"]["kestrel"]["isStopped"] == true;
    assert_eq!(answers.iter().filter(is_stopped).count(), 1);
}

#[test]
fn files_and_images_of_the_editor_reach_the_model() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let mut editor = Editor::new(|_, request| {
        let last = request.messages.last().unwrap();
        let images = last
            .parts
            .iter()
            .filter(|p| matches!(p, ContentPart::Image { .. }));
        Message::assistant_text(format!(
            "{} images; {}",
            images.count(),
            last.text_content()
        ))
    });
    let session = editor.open(&root);
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let uri = |name: &str| format!("file://{}/{name}", root.display());
    let prompt = json!([
        { "type": "text", "text": "Compare " },
        { "type": "resource_link", "uri": uri("my%20file.rs"), "name": "my file.rs" },
        { "type": "text", "text": " with " },
        { "type": "resource", "resource": { "uri": uri("b.rs"), "text": "fn b() {}" } },
        { "type": "image", "data": png, "mimeType": "image/png" },
        { "type": "image", "data": "broken", "mimeType": "image/png" },
    ]);
    let (seen, _) = editor.reply(
        "session/prompt",
        json!({ "sessionId": session, "prompt": prompt }),
    );
    let answer = crate::said(&seen, "agent_message_chunk");
    assert!(answer.starts_with("1 images"), "{answer}");
    assert!(answer.contains("an image was left out"));
    #[cfg(unix)]
    assert!(
        answer.contains("Compare `my file.rs` with `b.rs`"),
        "{answer}"
    );
    assert!(answer.contains("fn b() {}"));
}

// ---- Evaluations ----

#[test]
fn evaluations_are_compared_by_all_their_runs() {
    use kestrel::eval::{run_eval_suite_with, EvalRuns, EvalSuiteReport, EvalTask};
    use kestrel::eval_compare::{compare, format, Verdict};

    // One task that always passes, one that never does, and one that cannot run here.
    let task = |id: &str, verify: &str| -> EvalTask {
        serde_json::from_value(json!({
            "id": id, "title": id, "files": {}, "prompt": "do nothing", "verify_cmd": verify,
        }))
        .unwrap()
    };
    let tasks = [task("yes", "exit 0"), task("no", "exit 1")];
    let lines = Mutex::new(Vec::new());
    let run = |tasks: &[EvalTask]| {
        let models = ["mock://echo".to_string()];
        let config = HarnessConfig::default();
        run_eval_suite_with(&models, tasks, &config, EvalRuns::Always(4), &|line| {
            lines.lock().unwrap().push(line.to_string());
        })
    };
    let report = run(&tasks);
    assert_eq!(lines.lock().unwrap().len(), 8);
    let row = &report.rows[0];
    assert_eq!((row.tasks_passed, row.pass_rate_pct), (1, 50.0));
    assert!(row.task_outcomes.iter().all(|t| t.tries.len() == 4));

    // As it comes back from a file.
    let text = serde_json::to_string(&report).unwrap();
    let read = || serde_json::from_str::<EvalSuiteReport>(&text).unwrap();
    let same = &compare(&read(), &report).unwrap()[0];
    assert_eq!(same.verdict, Verdict::NoClearDifference);
    assert!(same.enough_runs);

    let mut better = read();
    for one in &mut better.rows[0].task_outcomes[1].tries {
        one.passed = true;
        one.score = Some(1.0);
        one.input_tokens *= 2;
    }
    let found = &compare(&report, &better).unwrap()[0];
    assert_eq!(found.verdict, Verdict::Better);
    assert!(
        format(found).contains("Passed: 50% -> 100%"),
        "{}",
        format(found)
    );
    assert_eq!(
        compare(&better, &report).unwrap()[0].verdict,
        Verdict::Worse
    );

    let tokens = found.efforts.iter().find(|e| e.name == "Tokens").unwrap();
    assert!(tokens.change_pct > 10.0 && tokens.is_clear(), "{tokens:?}");
    // Work that got better without being right in the end counts too, unless one of the reports is
    // from a version that did not know the scores.
    let mut closer = read();
    for one in &mut closer.rows[0].task_outcomes[1].tries {
        one.score = Some(0.8);
    }
    let found = &compare(&report, &closer).unwrap()[0];
    assert_eq!(found.verdict, Verdict::Better);
    assert!(
        format(found).contains("score   0% -> 80%"),
        "{}",
        format(found)
    );
    let mut old = read();
    old.rows[0].task_outcomes[0].tries[0].score = None;
    let found = &compare(&old, &closer).unwrap()[0];
    assert_eq!(found.verdict, Verdict::NoClearDifference);

    // Runs for which the provider was down do not count.
    for one in &mut better.rows[0].task_outcomes[1].tries[1..] {
        one.unavailable = true;
    }
    let found = &compare(&report, &better).unwrap()[0];
    assert_eq!(found.tasks[1].new, (1, 1));
    // A task that was changed is another task.
    let changed = run(&[task("yes", "true"), task("no", "exit 1")]);
    let found = &compare(&report, &changed).unwrap()[0];
    assert_eq!(found.left_out, ["yes"]);
}

#[test]
fn always_allowing_a_command_with_a_star_allows_no_other() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("settings/kestrel.toml");
    let always = Answers::new(ApprovalDecision::AlwaysSave);
    let mut h = harness(dir.path(), PermissionMode::Interactive, always.clone());
    h.policy.rules_file = Some(file.clone());
    h.policy.check_command("git add *", false).unwrap();
    h.policy.check_command("git add *", false).unwrap();
    assert_eq!(always.asked(), 1);

    // Also in the next session.
    let config = HarnessConfig::load(Some(&file), dir.path()).unwrap();
    assert!(config.unknown_settings.is_empty());
    let no = Answers::new(ApprovalDecision::Deny);
    let next = harness(dir.path(), PermissionMode::Interactive, no);
    for rules in [h.policy.rules.read().unwrap().clone(), config.command_rules] {
        assert!(rules[0].describe().contains("only this exact command"));
        *next.policy.rules.write().unwrap() = rules;
        assert!(next.policy.check_command("git add *", false).is_ok());
        assert!(next
            .policy
            .check_command("git add secret.txt", false)
            .is_err());
    }
}

#[test]
fn the_user_sees_what_changes_in_a_file_before_allowing_it() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("app.txt");
    let change = |answers: &Arc<Answers>, tool: &str, args: Value| {
        std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let mode = PermissionMode::Interactive;
        let h = harness(dir.path(), mode, answers.clone());
        h.execute_tool("read_file", json!({ "path": "app.txt" }));
        let out = h.execute_tool(tool, args);
        let asked = answers.1.lock().unwrap().drain(..).collect::<Vec<_>>();
        (out, asked, std::fs::read_to_string(&file).ok())
    };
    let edit = json!({ "path": "app.txt", "old_string": "two", "new_string": "2" });
    let write = json!({ "path": "app.txt", "content": "one\n2\nthree\n" });
    let patch =
        "*** Begin Patch\n*** Update File: app.txt\n@@\n one\n-two\n+2\n three\n*** End Patch";
    let calls = [
        ("edit_file", edit),
        ("write_file", write),
        ("apply_patch", json!({ "patch": patch })),
    ];
    let shown = "write to app.txt\n@@ line 1 @@\n  one\n- two\n+ 2\n  three";
    for (tool, args) in calls {
        let yes = Answers::new(ApprovalDecision::AllowOnce);
        let (out, asked, text) = change(&yes, tool, args.clone());
        assert!(!out.is_error, "{tool}: {}", out.content);
        assert_eq!(asked, [shown], "{tool}");
        assert_eq!(text.unwrap(), "one\n2\nthree\n", "{tool}");

        let no = Answers::new(ApprovalDecision::Deny);
        let (out, asked, text) = change(&no, tool, args);
        assert!(out.is_error && asked.len() == 1, "{tool}");
        assert_eq!(text.unwrap(), "one\ntwo\nthree\n", "{tool}");
    }
    // Something that cannot work is not asked about, and neither is a change to `.git`.
    let yes = Answers::new(ApprovalDecision::AllowOnce);
    let missing = json!({ "path": "app.txt", "old_string": "four", "new_string": "4" });
    let (out, asked, _) = change(&yes, "edit_file", missing);
    assert!(out.is_error && asked.is_empty());
    std::fs::create_dir(dir.path().join(".git")).unwrap();
    let hook = json!({ "path": ".git/config", "content": "x" });
    let (out, asked, _) = change(&yes, "write_file", hook);
    assert!(out.is_error && asked.is_empty(), "{asked:?}");
}

#[test]
fn an_editor_can_rename_archive_and_delete_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let mut editor = Editor::new(|_, _| Message::assistant_text("done"));
    let (_, hello) = editor.reply("initialize", json!({ "protocolVersion": 1 }));
    let can = &hello["result"]["agentCapabilities"]["sessionCapabilities"];
    assert!(
        can["delete"].is_object() && can["title"].is_object(),
        "{can}"
    );
    let mut open = Vec::new();
    for text in ["first", "second"] {
        let id = editor.open(dir.path());
        let sent = editor.prompt(&id, text);
        editor.until(|m| m["id"] == sent && m["method"].is_null());
        open.push(id);
    }
    let titles = |editor: &mut Editor, archived: &str| -> Vec<String> {
        let params = json!({ "cwd": dir.path(), "archived": archived });
        let (_, list) = editor.reply("session/list", params);
        let all = list["result"]["sessions"].as_array().unwrap().clone();
        let title = |s: &Value| s["title"].as_str().unwrap().to_string();
        all.iter().map(title).collect()
    };
    let id = json!({ "sessionId": open[0] });
    let title = |title: &str| json!({ "sessionId": open[0], "title": title });
    let (_, named) = editor.reply("session/set_title", title(" Mine  now "));
    assert_eq!(named["result"]["title"], "Mine now");
    assert!(editor.reply("session/set_title", title(" ")).1["error"].is_object());

    assert_eq!(
        editor.reply("session/archive", id.clone()).1["result"],
        json!({})
    );
    assert_eq!(titles(&mut editor, "exclude"), ["second"]);
    assert_eq!(titles(&mut editor, "only"), ["Mine now"]);
    assert_eq!(titles(&mut editor, "include").len(), 2);
    // Archiving has closed it, and it can still be renamed.
    let (_, named) = editor.reply("session/set_title", title("Yours"));
    assert_eq!(named["result"]["title"], "Yours");
    editor.reply("session/unarchive", id);

    let empty = editor.open(dir.path());
    editor.reply("session/delete", json!({ "sessionId": empty }));
    let sent = editor.prompt(&empty, "hello");
    let gone = editor.until(|m| m["id"] == sent && m["method"].is_null());
    assert!(gone.last().unwrap()["error"].is_object(), "{gone:?}");

    // One that is open, or that is not there, can be deleted too.
    for id in [open[1].as_str(), open[1].as_str(), "sess-none"] {
        let (_, gone) = editor.reply("session/delete", json!({ "sessionId": id }));
        assert_eq!(gone["result"], json!({}), "{gone}");
    }
    assert_eq!(titles(&mut editor, "include"), ["Yours"]);
}

/// Lets an editor allow all changes during a turn and stop it. The next prompt writes a file.
fn after_a_mode_in_a_stopped_turn(later: Option<&str>) -> (TempDir, Vec<Value>, bool) {
    let dir = TempDir::new().unwrap();
    let mut editor = Editor::new(|n, _| match n {
        1 => call(
            "ask_user",
            json!({ "question": "Which one?", "options": ["A", "B"] }),
        ),
        2 => call("write_file", json!({ "path": "new.txt", "content": "x" })),
        _ => Message::assistant_text("Done."),
    });
    let session = editor.open(dir.path());
    let turn = editor.prompt(&session, "First");
    editor.until(is_question);
    let mode = |mode: &str| json!({ "sessionId": session, "modeId": mode });
    let (_, reply) = editor.reply("session/set_mode", mode("workspace-write"));
    assert!(reply["error"].is_null(), "{reply}");
    let cancel = json!({ "sessionId": session });
    editor.send(json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": cancel }));
    let ended = editor.until(|m| m["id"] == turn && m["method"].is_null());
    assert_eq!(ended.last().unwrap()["result"]["stopReason"], "cancelled");
    if let Some(later) = later {
        let (_, reply) = editor.reply("session/set_mode", mode(later));
        assert!(reply["error"].is_null(), "{reply}");
    }
    let turn = editor.prompt(&session, "Second");
    let seen = editor.until(|m| is_question(m) || (m["id"] == turn && m["method"].is_null()));
    let asked = is_question(seen.last().unwrap());
    if asked {
        editor.choose(seen.last().unwrap(), "no");
        editor.until(|m| m["id"] == turn && m["method"].is_null());
    }
    (dir, seen, asked)
}

#[test]
fn a_mode_chosen_during_a_stopped_turn_does_not_outlive_a_later_choice() {
    let (dir, seen, _) = after_a_mode_in_a_stopped_turn(Some("read-only"));
    assert!(!dir.path().join("new.txt").exists(), "{seen:#?}");
    let (dir, seen, asked) = after_a_mode_in_a_stopped_turn(Some("interactive"));
    assert!(asked && !dir.path().join("new.txt").exists(), "{seen:#?}");
    // Without a later choice, it holds.
    let (dir, seen, asked) = after_a_mode_in_a_stopped_turn(None);
    assert!(!asked && dir.path().join("new.txt").exists(), "{seen:#?}");
}

/// The option that the editor shows is another way to the mode.
#[test]
fn changing_the_mode_option_during_a_turn_succeeds() {
    let dir = TempDir::new().unwrap();
    let ask = json!({ "question": "Which one?", "options": ["A", "B"] });
    let mut editor = Editor::new(move |n, _| match n {
        1 => call("ask_user", ask.clone()),
        2 => call("write_file", json!({ "path": "new.txt", "content": "x" })),
        _ => Message::assistant_text("Done."),
    });
    let session = editor.open(dir.path());
    let turn = editor.prompt(&session, "First");
    let question = editor.until(is_question).pop().unwrap();
    let choice = json!({ "sessionId": session, "configId": "mode", "value": "workspace-write" });
    let (_, reply) = editor.reply("session/set_config_option", choice);
    let options = reply["result"]["configOptions"].as_array();
    let options = options.unwrap_or_else(|| panic!("{reply}"));
    let mode = options
        .iter()
        .find(|option| option["id"] == "mode")
        .unwrap();
    assert_eq!(mode["currentValue"], "workspace-write");
    let first = question["params"]["options"][0]["optionId"].as_str();
    editor.choose(&question, first.unwrap());
    let seen = editor.until(|m| is_question(m) || (m["id"] == turn && m["method"].is_null()));
    assert!(!is_question(seen.last().unwrap()), "{seen:#?}");
    assert!(dir.path().join("new.txt").exists(), "{seen:#?}");
}

#[test]
fn a_message_that_the_model_never_saw_comes_back() {
    let dir = TempDir::new().unwrap();
    let mut editor = Editor::new(|n, _| match n {
        1 => call(
            "ask_user",
            json!({ "question": "Which?", "options": ["A", "B"] }),
        ),
        _ => Message::assistant_text("Done."),
    });
    let session = editor.open(dir.path());
    let turn = editor.prompt(&session, "First");
    editor.until(is_question);
    let late = json!({ "sessionId": session, "message": "One more thing" });
    let (_, taken) = editor.reply("_kestrel/steer", late);
    assert_eq!(taken["result"]["steered"], true, "{taken}");
    let cancel = json!({ "sessionId": session });
    editor.send(json!({ "jsonrpc": "2.0", "method": "session/cancel", "params": cancel }));
    let seen = editor.until(|m| m["id"] == turn && m["method"].is_null());
    let unsent = seen.iter().find(|m| m["method"] == "_kestrel/unsent");
    let unsent = unsent.unwrap_or_else(|| panic!("{seen:#?}"));
    assert_eq!(unsent["params"]["messages"], json!(["One more thing"]));
    assert_eq!(unsent["params"]["sessionId"], session.as_str());
}

/// In WSL, what Windows starts is outside of the sandbox, so both have to be allowed.
#[cfg(target_os = "linux")]
#[test]
fn programs_of_windows_need_the_setting_and_the_network() {
    let program = "/mnt/c/Windows/System32/cmd.exe";
    if !sandboxed() || !Path::new("/run/WSL").is_dir() || !Path::new(program).exists() {
        return;
    }
    let dir = TempDir::new().unwrap();
    let run = |is_set: bool, network: bool| {
        let yes = Answers::new(ApprovalDecision::AllowOnce);
        let mut h = harness(dir.path(), PermissionMode::WorkspaceWrite, yes.clone());
        h.policy.sandbox_extra.windows_programs = is_set;
        let command = format!("ls -A /mnt/wslg; {program} /c ver");
        let out = h.execute_tool("bash", json!({ "command": command, "network": network }));
        assert_eq!(yes.asked(), usize::from(network));
        out.content
    };
    for (is_set, network, told) in [
        (false, false, "sandbox_windows_programs = true"),
        (false, true, "sandbox_windows_programs = true"),
        (true, false, "`network: true`"),
    ] {
        let out = run(is_set, network);
        assert!(!out.contains("Microsoft Windows"), "{out}");
        assert!(out.contains(told), "{is_set} {network}: {out}");
    }
    let out = run(true, true);
    assert!(out.contains("Microsoft Windows"), "{out}");
    // The second view of the disk stays closed.
    assert!(!out.contains("distro"), "{out}");
}
