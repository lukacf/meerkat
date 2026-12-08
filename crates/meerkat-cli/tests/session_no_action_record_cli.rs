//! `rkat session no-action-record`, through the shipped `rkat` binary and a
//! scripted model on a loopback socket.
//!
//! A run that ends by declaring `no_action` leaves a record on its session:
//! the run's id and the declared reason. The subcommand prints that record
//! as JSON, and the word `none` when nothing is on record. With `--run-id`
//! only that run's record is printed. Each row runs a real turn, so the
//! record it reads is the one the runtime stored. Everything lives in the
//! test's temporary directory.
//!
//! A turn that answers a prompt somebody sent cannot end by a declaration,
//! so the declaring turns here are woken ones: a line on the standard input
//! of a live `rkat run --resume --stdin lines` is an external event, and the
//! turn it starts may declare. A declaration on the prompt of `rkat run`
//! itself is refused, and the last row pins that.
//!
//! `--stdin lines` implies keep-alive, which needs comms, so the rows that
//! wake a session are compiled with the `comms` feature. The row of the
//! option parser needs neither a wake nor a stored session and runs in every
//! feature set that has the subcommand.

#![cfg(feature = "session-store")]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::panic
)]

#[cfg(feature = "comms")]
use std::io::{BufRead, BufReader};
use std::io::{Read, Write};
use std::path::PathBuf;
#[cfg(feature = "comms")]
use std::process::Child;
use std::process::{Command, Output, Stdio};
#[cfg(feature = "comms")]
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
#[cfg(feature = "comms")]
use std::time::{Duration, Instant};

const REALM: &str = "no-action-record";
const MODEL: &str = "scripted-no-action";
/// How long a row waits for a live run to reach a state it is waiting for.
/// The wait ends as soon as the state is reached; the bound only stops a
/// row whose run never gets there.
#[cfg(feature = "comms")]
const LIVE_RUN_WAIT: Duration = Duration::from_mins(5);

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
    /// The body of the request the model was asked last.
    last_request: String,
}

/// A scripted OpenAI-compatible chat-completions server on loopback.
struct ScriptedModel {
    port: u16,
    script: Arc<Mutex<Script>>,
}

fn sse_chunk(value: &serde_json::Value) -> String {
    format!("data: {value}\n\n")
}

fn scripted_body(script: &Mutex<Script>, request: &[u8]) -> String {
    let mut script = script.lock().unwrap();
    script.requests += 1;
    script.last_request = String::from_utf8_lossy(request).into_owned();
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
    let body = scripted_body(script, &buffer[header_end..]);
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

    fn last_request(&self) -> String {
        self.script.lock().unwrap().last_request.clone()
    }
}

/// A live `rkat run --resume --stdin lines` process. Dropping it ends the
/// process, so a row that fails leaves none behind.
#[cfg(feature = "comms")]
struct LiveRun {
    child: Child,
    /// The lines the process wrote to its standard error, as they arrive.
    stderr: mpsc::Receiver<String>,
    /// The lines read so far, for a failure's message.
    seen: Vec<String>,
}

#[cfg(feature = "comms")]
impl LiveRun {
    /// Waits until the process has written a line that holds `marker` to its
    /// standard error.
    fn wait_for_stderr_line(&mut self, marker: &str) {
        let deadline = Instant::now() + LIVE_RUN_WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.stderr.recv_timeout(left) {
                Ok(line) => {
                    let found = line.contains(marker);
                    self.seen.push(line);
                    if found {
                        return;
                    }
                }
                Err(error) => panic!(
                    "the live run never wrote {marker:?} ({error}); its standard error:\n{}",
                    self.seen.join("\n")
                ),
            }
        }
    }

    /// Writes one line to the process's standard input and leaves it open.
    fn send_line(&mut self, line: &str) {
        let stdin = self
            .child
            .stdin
            .as_mut()
            .expect("the live run's standard input is a pipe");
        writeln!(stdin, "{line}").expect("write a line to the live run");
        stdin.flush().expect("flush the live run's standard input");
    }

    /// What the process wrote to its standard error so far.
    fn stderr_so_far(&mut self) -> String {
        while let Ok(line) = self.stderr.try_recv() {
            self.seen.push(line);
        }
        self.seen.join("\n")
    }
}

#[cfg(feature = "comms")]
impl Drop for LiveRun {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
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

/// The session a printed run document names.
fn session_of(document: &serde_json::Value) -> String {
    document["session_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the run document names its session: {document}"))
        .to_owned()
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
    /// no user state of the host in reach; not yet started.
    fn rkat_command(&self, args: &[&str]) -> Command {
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
            .args(args);
        command
    }

    /// Runs `rkat --realm REALM <args>` to its end, with nothing on its
    /// standard input.
    fn rkat(&self, args: &[&str]) -> Output {
        self.rkat_command(args)
            .stdin(Stdio::null())
            .output()
            .expect("run rkat")
    }

    /// One prompt through `rkat run`, to its end: a new session with the
    /// default tool preset, or with `resume` a further prompt of that
    /// session. With `declared`, the model answers its next request by
    /// calling `no_action` with that reason, and every later request in
    /// prose. Answers the printed run document and how many requests the run
    /// asked the model.
    fn prompt_run(
        &self,
        resume: Option<&str>,
        declared: Option<&str>,
    ) -> (serde_json::Value, usize) {
        if let Some(reason) = declared {
            self.model.declare_next(reason);
        }
        let asked_before = self.model.requests();
        let resume_flag = resume.map(|session| format!("--resume={session}"));
        let mut args = vec!["run", "--output", "json"];
        match resume_flag.as_deref() {
            Some(flag) => args.push(flag),
            None => args.extend_from_slice(&["-m", MODEL, "--provider", "self-hosted"]),
        }
        args.push("What is the state of the build?");
        let output = self.rkat(&args);
        assert!(
            output.status.success(),
            "rkat run failed: status={} stdout:\n{}\nstderr:\n{}",
            output.status,
            text(&output.stdout),
            text(&output.stderr),
        );
        let stdout = text(&output.stdout);
        let document: serde_json::Value =
            serde_json::from_str(stdout.trim()).unwrap_or_else(|error| {
                panic!("rkat run printed no JSON document ({error}); stdout:\n{stdout}")
            });
        (document, self.model.requests() - asked_before)
    }

    /// One `rkat run` that the model answers in prose. Answers the new
    /// session's id.
    fn run_once(&self) -> String {
        let (document, asked) = self.prompt_run(None, None);
        assert_eq!(asked, 1, "a run answered in prose asks the model once");
        session_of(&document)
    }

    /// A session whose last run was woken and ended by declaring `no_action`
    /// with `reason`. The session is made by a run answered in prose. A live
    /// `rkat run --resume --stdin lines` then answers its own prompt in
    /// prose and waits for events; one line on its standard input is an
    /// external event, and the model answers the turn it starts by
    /// declaring. The live run is ended once the session's stored record is
    /// that declaration. Answers the session's id.
    #[cfg(feature = "comms")]
    fn woken_once(&self, reason: &str) -> String {
        let session = self.run_once();
        let asked_before = self.model.requests();
        let resume_flag = format!("--resume={session}");
        // `--stdin lines` implies keep-alive, and a resumed run with
        // keep-alive needs a comms name: a new run derives one from its
        // session id, a resumed run does not.
        let mut child = self
            .rkat_command(&[
                "run",
                &resume_flag,
                "--stdin",
                "lines",
                "--comms-name",
                "no-action-wake",
                "--output",
                "json",
                "Stand by for the nightly check.",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start the live rkat run");
        let stderr = child
            .stderr
            .take()
            .expect("the live run's standard error is a pipe");
        let (lines, received) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if lines.send(line).is_err() {
                    return;
                }
            }
        });
        let mut live = LiveRun {
            child,
            stderr: received,
            seen: Vec::new(),
        };

        // The run's own prompt is answered and its turn is over before the
        // event is sent, so the event starts a turn of its own.
        live.wait_for_stderr_line("Keep-alive: resume turn complete");
        assert_eq!(
            self.model.requests(),
            asked_before + 1,
            "the live run's own prompt is answered in prose with one request"
        );
        self.model.declare_next(reason);
        live.send_line("the nightly check finished and found nothing");

        let deadline = Instant::now() + LIVE_RUN_WAIT;
        loop {
            let output = self.rkat(&["session", "no-action-record", &session]);
            let printed = text(&output.stdout);
            if output.status.success() && printed != "none\n" {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the woken turn left no record: status={} stdout:\n{printed}\nstderr:\n{}\nthe live run's standard error:\n{}",
                output.status,
                text(&output.stderr),
                live.stderr_so_far(),
            );
            std::thread::sleep(Duration::from_millis(250));
        }
        assert_eq!(
            self.model.requests(),
            asked_before + 2,
            "the woken turn asks the model once: its declaration ends it"
        );
        drop(live);
        session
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

/// The record of a woken run that declared no action is printed as JSON: the
/// run's id and the reason. Asking with that run's id prints the same record,
/// and asking with another run's id prints `none`.
#[cfg(feature = "comms")]
#[test]
fn the_record_of_a_run_that_declared_is_printed_as_json() {
    let fixture = Fixture::new();
    let session = fixture.woken_once("nothing_to_do");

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
    let session = fixture.run_once();

    assert_eq!(fixture.printed_record(&session, &[]), "none\n");
}

/// A `--run-id` that is not a run id is refused, and is not read as a
/// request without one: the session has a record on file, and it is not
/// printed.
#[cfg(feature = "comms")]
#[test]
fn a_run_id_that_is_not_one_is_refused() {
    let fixture = Fixture::new();
    let session = fixture.woken_once("superseded");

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

/// The refusal is the option's own and needs no session on record: the
/// session locator and the run id are read before any config or store is
/// opened, so a well-formed locator of a session the realm does not hold is
/// enough.
#[test]
fn a_run_id_that_is_not_one_is_refused_before_a_session_is_read() {
    let fixture = Fixture::new();

    let output = fixture.rkat(&[
        "session",
        "no-action-record",
        "01890a5d-ac96-774b-bcce-b302099a8057",
        "--run-id",
        "not-a-run",
    ]);
    assert!(
        !output.status.success(),
        "a malformed run id is refused; stdout:\n{}",
        text(&output.stdout)
    );
    assert_eq!(text(&output.stdout), "", "a refusal prints nothing");
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("--run-id is not a run id"),
        "the refusal names the option: {stderr}"
    );
}

/// A well-formed id of a session the realm does not hold: the subcommand
/// fails with `Session not found: <id>` and prints neither a record nor
/// `none`.
#[cfg(feature = "comms")]
#[test]
fn a_session_that_does_not_exist_is_not_found() {
    let fixture = Fixture::new();
    // A session with a record in the realm, so that a read which fell back
    // to some other session would have a record to print.
    let held = fixture.woken_once("nothing_to_do");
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

/// A caller's prompt is answered. On the prompt of `rkat run`, and on a
/// later prompt of the same session, a declaration is refused with the typed
/// word, the model is asked again and answers in prose, the run prints that
/// answer, and nothing is on record.
#[test]
fn a_callers_prompt_does_not_end_by_a_declaration() {
    let fixture = Fixture::new();

    let (first, asked) = fixture.prompt_run(None, Some("nothing_to_do"));
    assert_eq!(
        asked, 2,
        "the declaration is refused and the model is asked again: {first}"
    );
    assert_eq!(first["text"], "done", "the run prints the prose answer");
    let refused = fixture.model.last_request();
    assert!(
        refused.contains("answers_operator_prompt"),
        "the second request holds the typed refusal: {refused}"
    );
    let session = session_of(&first);
    assert_eq!(
        fixture.printed_record(&session, &[]),
        "none\n",
        "a refused declaration leaves no record"
    );

    let (later, asked) = fixture.prompt_run(Some(&session), Some("already_done"));
    assert_eq!(
        asked, 2,
        "a later prompt of the session refuses the declaration too: {later}"
    );
    assert_eq!(later["text"], "done", "the run prints the prose answer");
    assert_eq!(session_of(&later), session, "the same session answered");
    assert_eq!(
        fixture.printed_record(&session, &[]),
        "none\n",
        "a refused declaration leaves no record"
    );
}
