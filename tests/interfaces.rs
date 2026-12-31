//! What other programs rely on: the methods, addresses and events that the website describes.

use kestrel::agent::{HarnessEvent, TurnOutcome};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::process::Command;

const PAGE: &str = include_str!("../examples/wasm-vite/site/api.md");
const SERVER: &str = include_str!("../src/server.rs");

/// All parts of `text` between two marks that `is_wanted`.
fn between<'a>(
    text: &'a str,
    start: &str,
    end: char,
    is_wanted: impl Fn(&str) -> bool,
) -> BTreeSet<&'a str> {
    let parts = text.split(start).skip(1);
    let parts = parts.filter_map(|part| part.split(end).next());
    parts.filter(|part| is_wanted(part)).collect()
}

fn is_method(name: &str) -> bool {
    let of =
        |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    matches!(name.split_once('.'), Some((group, name)) if of(group) && of(name))
}

#[test]
fn the_page_describes_every_method_and_address() {
    let code = SERVER.split("\n#[cfg(test)]").next().unwrap();
    let methods = between(code, "\"", '"', is_method);
    assert!(methods.len() > 28, "{methods:?}");
    let described = between(PAGE, "`", '`', is_method);
    assert_eq!(methods, described);

    let is_address = |name: &str| name.starts_with("/v1/") || name == "/health";
    let addresses = between(code, "\"", '"', is_address);
    let described = between(PAGE, "| `", '`', |name| name.contains(" /"));
    let described = described.iter().map(|name| name.split_once(' ').unwrap().1);
    assert_eq!(addresses, described.collect());
}

/// `kestrel run --json-events` and `harness/event` write these.
#[test]
fn events_keep_their_names_and_are_described() {
    let output = Command::new(env!("CARGO_BIN_EXE_kestrel"))
        .args(["run", "hello", "--model", "mock/echo", "--json-events"])
        .env("KESTREL_CREDENTIAL_STORE", "file")
        .current_dir(tempfile::TempDir::new().unwrap().keep())
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let said = String::from_utf8(output.stdout).unwrap();
    let events: Vec<Value> = said
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
        .collect();
    let last = events.last().unwrap();
    assert_eq!(last["type"], "turn_finished");
    assert_eq!(last["outcome"], "finished");
    for field in ["steps", "usage", "cost_usd", "session_id"] {
        assert!(!last[field].is_null(), "{field}: {last}");
    }
    assert!(events.iter().any(|e| e["type"] == "text_delta"));
    for event in &events {
        let kind = event["type"].as_str().unwrap();
        assert!(PAGE.contains(&format!("`{kind}`")), "{kind}");
    }

    let event = HarnessEvent::ReplyDiscarded;
    assert_eq!(json!(event), json!({ "type": "reply_discarded" }));
    assert_eq!(json!(TurnOutcome::StepLimit), json!("step_limit"));
}

/// `kestrel serve` with a model that sends one word and then nothing until the client is gone.
mod left_alone {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::process::{Child, ChildStdin, ChildStdout, Stdio};
    use std::sync::mpsc::{channel, Receiver};
    use std::time::{Duration, Instant};
    use tempfile::TempDir;

    const SOON: Duration = Duration::from_secs(20);

    /// Its address. Tells when a request came, and when Kestrel has given up on it.
    fn slow_model() -> (String, Receiver<&'static str>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (tell, told) = channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (mut stream, tell) = (stream.unwrap(), tell.clone());
                std::thread::spawn(move || {
                    let mut part = [0; 65536];
                    let _ = stream.read(&mut part);
                    let event = json!({ "choices": [{ "delta": { "content": "Well" } }] });
                    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n";
                    let _ = write!(stream, "{head}connection: close\r\n\r\ndata: {event}\n\n");
                    let _ = tell.send("asked");
                    while matches!(stream.read(&mut part), Ok(n) if n > 0) {}
                    let _ = tell.send("left");
                });
            }
        });
        (url, told)
    }

    struct Program {
        child: Child,
        _home: TempDir,
    }

    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    impl Program {
        fn start(url: &str, args: &[&str]) -> Self {
            let home = TempDir::new().unwrap();
            let mut command = Command::new(env!("CARGO_BIN_EXE_kestrel"));
            command.current_dir(home.path()).env_clear();
            for name in ["PATH", "SystemRoot", "TEMP", "TMP"] {
                command.envs(std::env::var_os(name).map(|value| (name, value)));
            }
            let child = command
                .env("HOME", home.path())
                .env("USERPROFILE", home.path())
                .env("APPDATA", home.path().join("AppData"))
                .env("KESTREL_CREDENTIAL_STORE", "file")
                .env("KESTREL_API_KEY", "k")
                .env("KESTREL_HTTP_TOKEN", "made-up-token")
                .args(["-m", "openai/made-up", "--base-url", url, "serve"])
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            Self { child, _home: home }
        }

        fn pipes(&mut self) -> (ChildStdin, BufReader<ChildStdout>) {
            let input = self.child.stdin.take().unwrap();
            (input, BufReader::new(self.child.stdout.take().unwrap()))
        }
    }

    fn prompt(id: u64) -> Value {
        let params = json!({ "name": "agent_prompt", "arguments": { "prompt": "Go" } });
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params })
    }

    fn next(out: &mut impl BufRead) -> Value {
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"))
    }

    #[test]
    fn an_mcp_client_can_cancel_a_running_prompt() {
        let (url, told) = slow_model();
        let mut kestrel = Program::start(&url, &["--mcp"]);
        let (mut input, mut out) = kestrel.pipes();
        writeln!(input, "{}", prompt(1)).unwrap();
        assert_eq!(told.recv_timeout(SOON), Ok("asked"));
        let mut say = |message: Value| writeln!(input, "{message}").unwrap();
        say(json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }));
        assert_eq!(next(&mut out)["id"], 2);
        // One that waits, one that is not known, and the one that runs.
        say(prompt(3));
        for id in [3, 77, 1] {
            let params = json!({ "requestId": id });
            say(json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": params }));
        }
        assert_eq!(told.recv_timeout(SOON), Ok("left"));
        say(json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" }));
        assert_eq!(next(&mut out)["id"], 4);
        assert!(told.try_recv().is_err(), "the prompt that waited was run");
    }

    #[test]
    fn a_prompt_ends_when_nobody_reads_the_answer() {
        let (url, told) = slow_model();
        let mut kestrel = Program::start(&url, &["--mcp"]);
        let (mut input, out) = kestrel.pipes();
        writeln!(input, "{}", prompt(1)).unwrap();
        assert_eq!(told.recv_timeout(SOON), Ok("asked"));
        // The end of the input alone means nothing: a script may have piped it in.
        drop(input);
        assert!(told.recv_timeout(Duration::from_millis(1500)).is_err());
        drop(out);
        assert_eq!(told.recv_timeout(SOON), Ok("left"));
        let start = Instant::now();
        while kestrel.child.try_wait().unwrap().is_none() {
            assert!(start.elapsed() < SOON, "it still runs");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_dropped_sse_client_stops_the_turn() {
        let (url, told) = slow_model();
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = free.local_addr().unwrap().to_string();
        drop(free);
        let _kestrel = Program::start(&url, &["--http", &address]);
        let ask = |method: &str, path: &str, more: &str, body: &str| {
            let start = Instant::now();
            let mut stream = loop {
                if let Ok(stream) = TcpStream::connect(&address) {
                    break stream;
                }
                assert!(start.elapsed() < SOON, "it does not listen");
                std::thread::sleep(Duration::from_millis(20));
            };
            stream.set_read_timeout(Some(SOON)).unwrap();
            let length = body.len();
            let head = format!("{method} {path} HTTP/1.1\r\nhost: {address}\r\n{more}");
            write!(stream, "{head}content-length: {length}\r\n\r\n{body}").unwrap();
            stream
        };
        let auth = "authorization: Bearer made-up-token\r\n";
        let events = format!("{auth}accept: text/event-stream\r\n");
        let body = r#"{"prompt":"Go","stream":true}"#;
        let mut client = ask("POST", "/v1/prompt", &events, body);
        assert_eq!(told.recv_timeout(SOON), Ok("asked"));
        let mut part = [0; 16];
        client.read_exact(&mut part).unwrap();
        assert!(part.starts_with(b"HTTP/1.1 200"));
        // Closing one side only is no reason to stop.
        client.shutdown(std::net::Shutdown::Write).unwrap();
        assert!(told.recv_timeout(Duration::from_millis(1500)).is_err());
        drop(client);
        assert_eq!(told.recv_timeout(SOON), Ok("left"));

        // Only those with the token are told what is open.
        for (more, is_told) in [("", false), (auth, true)] {
            let mut text = String::new();
            let mut stream = ask("GET", "/health", more, "");
            stream.read_to_string(&mut text).unwrap();
            assert!(text.contains("\"status\":\"ok\""), "{text}");
            assert_eq!(text.contains("session_id"), is_told, "{text}");
            assert_eq!(text.contains("made-up"), is_told, "{text}");
        }
    }
}
