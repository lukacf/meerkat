//! A preloaded skill that does not resolve (`rkat run --skill`), through
//! the built binary.
//!
//! Each row runs the shipped `rkat` against a scripted OpenAI-compatible
//! server on a loopback socket, wired in by the realm's own config file as
//! a self-hosted route. `rkat run --skill NAME` with a name no source has
//! starts the session without that skill and runs the prompt. The run
//! succeeds, and it says which skill was left out: once on stderr for the
//! text and HTML outputs, in the member `skill_resolution_failures` of the
//! JSON output, and once among the streamed lines of `--stream`. A resumed
//! run (`rkat run --resume`) says the same of the session it rebuilds.
//!
//! `--skill` is a flag of a build with the `skills` feature. A build without
//! it has no such flag and refuses the argument before any session starts,
//! so these rows are compiled only with the feature.

#![cfg(all(unix, feature = "skills"))]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::disallowed_methods,
    clippy::panic
)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const DEADLINE: Duration = Duration::from_mins(3);
const REALM: &str = "preload-skill";
const MODEL: &str = "loopback-model";
/// A skill name no source of these roots has.
const MISSING: &str = "nonexistent-skill";
/// The source `--skill NAME` names: the builtin one.
const BUILTIN_SOURCE: &str = "00000000-0000-4b11-8111-000000000001";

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

/// Read one whole HTTP request, headers and body.
fn read_request(socket: &mut TcpStream) -> Option<()> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
        match socket.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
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
            Ok(0) | Err(_) => return None,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
    Some(())
}

/// The loopback provider: answers every chat request with the text `reply`.
/// Returns its port.
fn start_loopback(reply: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback server");
    let port = listener.local_addr().expect("loopback address").port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else {
                return;
            };
            let _ = socket.set_read_timeout(Some(Duration::from_secs(30)));
            if read_request(&mut socket).is_none() {
                continue;
            }
            let chunk = |value: Value| format!("data: {value}\n\n");
            let mut body = String::new();
            body.push_str(&chunk(json!({
                "choices": [{ "delta": { "content": reply }, "finish_reason": null }]
            })));
            body.push_str(&chunk(
                json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
            ));
            body.push_str(&chunk(json!({
                "choices": [],
                "usage": { "prompt_tokens": 10, "completion_tokens": 2 }
            })));
            body.push_str("data: [DONE]\n\n");
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes());
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
    });
    port
}

struct Roots {
    _temp: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    state: PathBuf,
    user: PathBuf,
}

/// Fresh roots whose realm config routes the model to the loopback server.
fn roots(port: u16) -> Roots {
    let temp = tempfile::TempDir::new().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let project = home.join("project");
    let state = home.join("state");
    let user = home.join("user");
    let realm = state.join(REALM);
    for dir in [&project, &state, &user, &project.join(".rkat"), &realm] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(
        realm.join("config.toml"),
        format!(
            r#"[self_hosted]
default_model = "{MODEL}"

[self_hosted.servers.loopback]
base_url = "http://127.0.0.1:{port}/v1"

[self_hosted.models."{MODEL}"]
server = "loopback"
remote_model = "{MODEL}"

[realm."{REALM}"]
default_binding = "loopback"

[realm."{REALM}".backend.loopback]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "loopback"

[realm."{REALM}".auth.loopback]
provider = "self_hosted"
auth_method = "none"
source = {{ kind = "platform_default" }}

[realm."{REALM}".binding.loopback]
backend_profile = "loopback"
auth_profile = "loopback"
"#
        ),
    )
    .unwrap();
    Roots {
        _temp: temp,
        home,
        project,
        state,
        user,
    }
}

struct Finished {
    status: Option<i32>,
    stdout: String,
    stderr: String,
}

fn drain(mut stream: impl Read + Send + 'static) -> mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stream.read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    receiver
}

fn collect(receiver: mpsc::Receiver<Vec<u8>>) -> String {
    String::from_utf8_lossy(
        &receiver
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_default(),
    )
    .into_owned()
}

/// `rkat run <arguments>` in the loopback realm of `roots`, with no provider
/// key in its environment and stdin closed; panics at the deadline.
fn rkat_run(roots: &Roots, arguments: &[&str]) -> Finished {
    let mut command = Command::new(rkat_binary());
    for name in [
        "RKAT_ANTHROPIC_API_KEY",
        "ANTHROPIC_API_KEY",
        "RKAT_OPENAI_API_KEY",
        "OPENAI_API_KEY",
        "RKAT_GEMINI_API_KEY",
        "GEMINI_API_KEY",
        "XAI_API_KEY",
        "RKAT_TEST_CLIENT",
        "RUST_LOG",
        "RUST_BACKTRACE",
    ] {
        command.env_remove(name);
    }
    command
        .current_dir(&roots.project)
        .env("HOME", &roots.home)
        .env("XDG_CONFIG_HOME", roots.home.join("config"))
        .arg("--realm")
        .arg(REALM)
        .arg("--context-root")
        .arg(&roots.project)
        .arg("--state-root")
        .arg(&roots.state)
        .arg("--user-config-root")
        .arg(&roots.user)
        .args(["run", "-m", MODEL, "--provider", "self-hosted"])
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().expect("spawn rkat");
    let stdout = drain(child.stdout.take().expect("piped stdout"));
    let stderr = drain(child.stderr.take().expect("piped stderr"));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll rkat") {
            break status;
        }
        if started.elapsed() > DEADLINE {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "rkat run {arguments:?} did not finish within {DEADLINE:?}; stdout:\n{}\nstderr:\n{}",
                collect(stdout),
                collect(stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Finished {
        status: status.code(),
        stdout: collect(stdout),
        stderr: collect(stderr),
    }
}

/// `rkat run --skill nonexistent-skill <options> hello` in a fresh loopback
/// realm whose model answers `reply`.
fn run_leaving_a_skill_out_answering(reply: &'static str, options: &[&str]) -> Finished {
    let roots = roots(start_loopback(reply));
    let mut arguments = vec!["--skill", MISSING];
    arguments.extend_from_slice(options);
    arguments.push("hello");
    rkat_run(&roots, &arguments)
}

/// [`run_leaving_a_skill_out_answering`] with a model that answers "done".
fn run_leaving_a_skill_out(options: &[&str]) -> Finished {
    run_leaving_a_skill_out_answering("done", options)
}

impl Finished {
    /// The run ended with exit status 0: a skill left out is no failure.
    fn assert_succeeded(&self) {
        assert_eq!(
            self.status,
            Some(0),
            "the run succeeds; stdout:\n{}\nstderr:\n{}",
            self.stdout,
            self.stderr
        );
    }

    /// The lines of stderr that name the skill that was left out.
    fn stderr_lines_naming_the_skill(&self) -> Vec<&str> {
        let key = format!("{BUILTIN_SOURCE}/{MISSING}");
        self.stderr
            .lines()
            .filter(|line| line.contains(&key))
            .collect()
    }
}

/// The text output: the answer on stdout, and one line on stderr that names
/// the skill that was left out.
#[test]
fn a_run_says_once_on_stderr_which_preloaded_skill_it_left_out() {
    let finished = run_leaving_a_skill_out(&[]);
    finished.assert_succeeded();
    assert!(
        finished.stdout.contains("done"),
        "the answer is printed; stdout:\n{}",
        finished.stdout
    );
    assert_eq!(
        finished.stderr_lines_naming_the_skill().len(),
        1,
        "one line names the skill that was left out; stderr:\n{}",
        finished.stderr
    );
}

/// The JSON output carries the report in the answer, beside the run
/// result, and prints no line for it.
#[test]
fn a_json_run_names_the_preloaded_skill_it_left_out_in_its_answer() {
    let finished = run_leaving_a_skill_out(&["--output", "json"]);
    finished.assert_succeeded();
    let answer: Value = serde_json::from_str(&finished.stdout).unwrap_or_else(|error| {
        panic!(
            "the run prints its answer as JSON ({error}); stdout:\n{}\nstderr:\n{}",
            finished.stdout, finished.stderr
        )
    });
    assert_eq!(answer["text"], "done", "the run went on: {answer}");
    let key = json!({ "source_uuid": BUILTIN_SOURCE, "skill_name": MISSING });
    assert_eq!(
        answer["skill_resolution_failures"],
        json!([{ "skill_key": key, "reason": { "reason_type": "not_found", "key": key } }]),
        "the answer names the skill that was left out: {answer}"
    );
    assert!(
        finished.stderr_lines_naming_the_skill().is_empty(),
        "the JSON output prints no line for it; stderr:\n{}",
        finished.stderr
    );
}

/// A streamed run shows the report once, as the stream's own line: the
/// answer's report is not printed after it.
#[test]
fn a_streamed_run_shows_once_which_preloaded_skill_it_left_out() {
    let finished = run_leaving_a_skill_out(&["--stream"]);
    finished.assert_succeeded();
    assert_eq!(
        finished.stderr_lines_naming_the_skill().len(),
        1,
        "the stream names the skill once; stderr:\n{}",
        finished.stderr
    );
}

/// The HTML output: the artifact's path on stdout, and one line on stderr
/// that names the skill that was left out.
#[test]
fn an_html_run_says_once_on_stderr_which_preloaded_skill_it_left_out() {
    let finished = run_leaving_a_skill_out_answering(
        "<!doctype html><html><body>done</body></html>",
        &["--output", "html"],
    );
    finished.assert_succeeded();
    assert!(
        finished.stdout.trim().ends_with(".html"),
        "the artifact's path is printed; stdout:\n{}\nstderr:\n{}",
        finished.stdout,
        finished.stderr
    );
    assert_eq!(
        finished.stderr_lines_naming_the_skill().len(),
        1,
        "one line names the skill that was left out; stderr:\n{}",
        finished.stderr
    );
}

/// A resumed run rebuilds its session. A skill it names that no source has
/// is left out of the rebuilt session, the resumed turn runs, and the run
/// says which skill it was, as a new run does. The first run, which named
/// no such skill, printed no such line.
#[test]
fn a_resumed_run_says_which_skill_its_rebuild_left_out() {
    let roots = roots(start_loopback("done"));
    let first = rkat_run(&roots, &["hello"]);
    first.assert_succeeded();
    assert!(
        first.stderr_lines_naming_the_skill().is_empty(),
        "setup: the first run left no skill out; stderr:\n{}",
        first.stderr
    );

    let resumed = rkat_run(&roots, &["--resume", "last", "--skill", MISSING, "again"]);
    resumed.assert_succeeded();
    assert!(
        resumed.stdout.contains("done"),
        "the resumed turn's answer is printed; stdout:\n{}\nstderr:\n{}",
        resumed.stdout,
        resumed.stderr
    );
    assert_eq!(
        resumed.stderr_lines_naming_the_skill().len(),
        1,
        "one line names the skill the rebuild left out; stderr:\n{}",
        resumed.stderr
    );
}
