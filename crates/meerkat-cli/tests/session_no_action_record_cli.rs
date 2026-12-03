//! `rkat session no-action-record`, through the shipped `rkat` binary and a
//! scripted model on a loopback socket.
//!
//! A run that ends by declaring `no_action` leaves a record on its session:
//! the run's id and the declared reason. The subcommand prints that record
//! as JSON, and the word `none` when nothing is on record. With `--run-id`
//! only that run's record is printed. Each row runs a real turn, so the
//! record it reads is the one the runtime stored. Everything lives in the
//! test's temporary directory.

#![cfg(feature = "session-store")]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::panic
)]

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

const REALM: &str = "no-action-record";
const MODEL: &str = "scripted-no-action";

fn rkat_binary() -> PathBuf {
    if let Some(path) = std::env::var_os("CARGO_BIN_EXE_rkat") {
        return path.into();
    }
    let mut path = std::env::current_exe().expect("current test executable");
    path.pop();
    if path.ends_with("deps") {
        path.pop();
    }
    path.push("rkat");
    path
}

/// What the scripted model does on the next run: call `no_action` with this
/// reason, or (when `None`) answer with text only.
#[derive(Default)]
struct Script {
    declare: Option<String>,
    /// How many requests the model was asked.
    requests: usize,
}

/// A scripted OpenAI-compatible chat-completions server on loopback.
struct ScriptedModel {
    port: u16,
    script: Arc<Mutex<Script>>,
}

fn sse_chunk(value: &serde_json::Value) -> String {
    format!("data: {value}\n\n")
}

fn scripted_body(script: &Mutex<Script>) -> String {
    let mut script = script.lock().unwrap();
    script.requests += 1;
    let mut body = String::new();
    if let Some(reason) = script.declare.take() {
        let arguments = serde_json::json!({ "reason": reason }).to_string();
        body.push_str(&sse_chunk(&serde_json::json!({
            "choices": [{
                "delta": { "tool_calls": [{
                    "index": 0,
                    "id": "call_1",
                    "type": "function",
                    "function": { "name": "no_action", "arguments": arguments }
                }] },
                "finish_reason": null
            }]
        })));
        body.push_str(&sse_chunk(
            &serde_json::json!({ "choices": [{ "delta": {}, "finish_reason": "tool_calls" }] }),
        ));
    } else {
        body.push_str(&sse_chunk(&serde_json::json!({
            "choices": [{ "delta": { "content": "done" }, "finish_reason": null }]
        })));
        body.push_str(&sse_chunk(
            &serde_json::json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
        ));
    }
    body.push_str(&sse_chunk(&serde_json::json!({
        "choices": [],
        "usage": { "prompt_tokens": 10, "completion_tokens": 2 }
    })));
    body.push_str("data: [DONE]\n\n");
    body
}

fn serve_connection(mut socket: std::net::TcpStream, script: &Mutex<Script>) {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
        match socket.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    };
    let headers = String::from_utf8_lossy(&buffer[..header_end]).to_ascii_lowercase();
    let content_length = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while buffer.len() < header_end + content_length {
        match socket.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
    let body = scripted_body(script);
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = socket.write_all(response.as_bytes());
    let _ = socket.shutdown(std::net::Shutdown::Both);
}

impl ScriptedModel {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind scripted model");
        let port = listener
            .local_addr()
            .expect("scripted model address")
            .port();
        let script = Arc::new(Mutex::new(Script::default()));
        let served = Arc::clone(&script);
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                let script = Arc::clone(&served);
                std::thread::spawn(move || serve_connection(socket, &script));
            }
        });
        Self { port, script }
    }

    /// The realm config document an operator would have written to use this
    /// model in `REALM`.
    fn realm_document(&self) -> String {
        let port = self.port;
        format!(
            r#"[self_hosted.servers.scripted]
base_url = "http://127.0.0.1:{port}/v1"

[self_hosted.models."{MODEL}"]
server = "scripted"
remote_model = "{MODEL}"

[realm."{REALM}"]
default_binding = "scripted"

[realm."{REALM}".backend.scripted]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "scripted"

[realm."{REALM}".auth.scripted]
provider = "self_hosted"
auth_method = "none"
source = {{ kind = "platform_default" }}

[realm."{REALM}".binding.scripted]
backend_profile = "scripted"
auth_profile = "scripted"
"#
        )
    }

    fn declare_next(&self, reason: &str) {
        self.script.lock().unwrap().declare = Some(reason.to_owned());
    }

    fn requests(&self) -> usize {
        self.script.lock().unwrap().requests
    }
}

struct Fixture {
    _temp: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    model: ScriptedModel,
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::TempDir::new().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let home = base.join("home");
        let project = base.join("project");
        let realm_dir = project.join(".rkat/realms").join(REALM);
        for dir in [&home, &realm_dir] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let model = ScriptedModel::start();
        std::fs::write(realm_dir.join("config.toml"), model.realm_document()).unwrap();
        Self {
            _temp: temp,
            home,
            project,
            model,
        }
    }

    /// `rkat --realm REALM <args>` in the project, with no provider key and
    /// no user state of the host in reach.
    fn rkat(&self, args: &[&str]) -> Output {
        let mut command = Command::new(rkat_binary());
        for name in [
            "RKAT_ANTHROPIC_API_KEY",
            "ANTHROPIC_API_KEY",
            "RKAT_OPENAI_API_KEY",
            "OPENAI_API_KEY",
            "RKAT_GEMINI_API_KEY",
            "GEMINI_API_KEY",
            "RKAT_GOOGLE_API_KEY",
            "GOOGLE_API_KEY",
            "XAI_API_KEY",
            "RKAT_TEST_CLIENT",
            "RUST_LOG",
        ] {
            command.env_remove(name);
        }
        command
            .current_dir(&self.project)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("XDG_DATA_HOME", self.home.join("data"))
            .env("XDG_STATE_HOME", self.home.join("state"))
            .args(["--realm", REALM])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("run rkat")
    }

    /// One `rkat run` with the default tool preset. With `declared`, the
    /// model answers the run's one request by calling `no_action` with that
    /// reason. Answers the new session's id.
    fn run_once(&self, declared: Option<&str>) -> String {
        if let Some(reason) = declared {
            self.model.declare_next(reason);
        }
        let asked_before = self.model.requests();
        let output = self.rkat(&[
            "run",
            "--output",
            "json",
            "-m",
            MODEL,
            "--provider",
            "self-hosted",
            "Look at what woke you.",
        ]);
        assert!(
            output.status.success(),
            "rkat run failed: status={} stdout:\n{}\nstderr:\n{}",
            output.status,
            text(&output.stdout),
            text(&output.stderr),
        );
        assert_eq!(
            self.model.requests(),
            asked_before + 1,
            "the run asks the model once: a declaration ends the turn"
        );
        let stdout = text(&output.stdout);
        let document: serde_json::Value =
            serde_json::from_str(stdout.trim()).unwrap_or_else(|error| {
                panic!("rkat run printed no JSON document ({error}); stdout:\n{stdout}")
            });
        document["session_id"]
            .as_str()
            .unwrap_or_else(|| panic!("the run document names its session: {document}"))
            .to_owned()
    }

    /// `rkat session no-action-record <session> <extra>`, which must succeed;
    /// answers its stdout.
    fn printed_record(&self, session: &str, extra: &[&str]) -> String {
        let mut args = vec!["session", "no-action-record", session];
        args.extend_from_slice(extra);
        let output = self.rkat(&args);
        assert!(
            output.status.success(),
            "rkat session no-action-record failed: status={} stdout:\n{}\nstderr:\n{}",
            output.status,
            text(&output.stdout),
            text(&output.stderr),
        );
        text(&output.stdout)
    }
}

/// The record of a run that declared no action is printed as JSON: the run's
/// id and the reason. Asking with that run's id prints the same record, and
/// asking with another run's id prints `none`.
#[test]
fn the_record_of_a_run_that_declared_is_printed_as_json() {
    let fixture = Fixture::new();
    let session = fixture.run_once(Some("nothing_to_do"));

    let printed = fixture.printed_record(&session, &[]);
    let record: serde_json::Value = serde_json::from_str(&printed)
        .unwrap_or_else(|error| panic!("the record is printed as JSON ({error}): {printed:?}"));
    let run_id = record["run_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the record names its run: {record}"))
        .to_owned();
    assert_eq!(
        record,
        serde_json::json!({ "run_id": run_id, "reason": "nothing_to_do" }),
        "the wire record and nothing else"
    );

    assert_eq!(
        fixture.printed_record(&session, &["--run-id", &run_id]),
        printed,
        "asking with the declaring run's id prints its record"
    );
    let another_run = "00000000-0000-4000-8000-000000000001";
    assert_ne!(run_id, another_run);
    assert_eq!(
        fixture.printed_record(&session, &["--run-id", another_run]),
        "none\n",
        "another run's id prints no record"
    );
}

/// A session whose run answered in prose has nothing on record: the
/// subcommand prints the word `none`.
#[test]
fn a_session_with_nothing_on_record_prints_none() {
    let fixture = Fixture::new();
    let session = fixture.run_once(None);

    assert_eq!(fixture.printed_record(&session, &[]), "none\n");
}

/// A `--run-id` that is not a run id is refused, and is not read as a
/// request without one.
#[test]
fn a_run_id_that_is_not_one_is_refused() {
    let fixture = Fixture::new();
    let session = fixture.run_once(Some("superseded"));

    let output = fixture.rkat(&[
        "session",
        "no-action-record",
        &session,
        "--run-id",
        "not-a-run",
    ]);
    assert!(
        !output.status.success(),
        "a malformed run id is refused; stdout:\n{}",
        text(&output.stdout)
    );
    assert_eq!(text(&output.stdout), "", "a refusal prints no record");
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("--run-id is not a run id"),
        "the refusal names the option: {stderr}"
    );
}

/// A well-formed id of a session the realm does not hold: the subcommand
/// fails with `Session not found: <id>` and prints neither a record nor
/// `none`.
#[test]
fn a_session_that_does_not_exist_is_not_found() {
    let fixture = Fixture::new();
    // A session with a record in the realm, so that a read which fell back
    // to some other session would have a record to print.
    let held = fixture.run_once(Some("nothing_to_do"));
    // The held session's id with its last hex digit changed: well formed,
    // and held by no session of this realm.
    let last = held.chars().last().expect("a session id is not empty");
    let stem = held
        .strip_suffix(last)
        .expect("the id ends in its last character");
    let other = if last == '0' { '1' } else { '0' };
    let missing = format!("{stem}{other}");
    assert_ne!(missing, held);

    let output = fixture.rkat(&["session", "no-action-record", &missing]);
    assert!(
        !output.status.success(),
        "a session the realm does not hold is not answered; stdout:\n{}",
        text(&output.stdout)
    );
    assert_eq!(
        text(&output.stdout),
        "",
        "a missing session prints no record and not `none`"
    );
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains(&format!("Session not found: {missing}")),
        "the failure names the session: {stderr}"
    );
}

/// `rkat session --help` lists the subcommand.
#[test]
fn the_session_help_lists_the_subcommand() {
    let fixture = Fixture::new();
    let output = fixture.rkat(&["session", "--help"]);
    assert!(output.status.success(), "rkat session --help succeeds");
    let help = text(&output.stdout);
    assert!(
        help.contains("no-action-record"),
        "the session help names the subcommand:\n{help}"
    );
}
