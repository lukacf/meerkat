//! A mob member's background shell jobs when the member's life ends.
//!
//! A session's background shell job does not outlive the session: once the
//! session is archived, each job it left running is cancelled in the job
//! store and the command's process group is gone. These rows show that for
//! a member of a mob on the stock stdio gateway, whose session ends through
//! the mob: the member is retired, respawned onto a new session, or reset.
//! Two more rows pin the other side: a respawn that keeps the member's
//! session, and the release of a long-term agent (`meta/retire`), archive
//! nothing, and the job runs on with the session.
//!
//! Each row is a real `rpc_gateway --persistent` process on a pipe with one
//! member, whose profile has the shell family, on a loopback
//! chat-completions model. The member's own turn starts one background
//! `shell` job whose command would run for minutes. The row then makes the
//! gateway's own request and reads three facts:
//!
//! - the job's record, from the gateway's job store file;
//! - the command's process group, by its own signal check;
//! - the requests the model received afterwards.
//!
//! Two kinds of member take part. A long-term agent of the roster is
//! released, respawned on its own session and reset onto a new one. A
//! member of the mob's own plane, which no long-term agent backs, is
//! retired and respawned onto a new session.
//!
//! The rows wait on facts and bound each wait: a running job reads the
//! request to end it at its next lease heartbeat, ten seconds apart. Only
//! the last fact is a watch of a fixed length, since it states that
//! nothing arrives. On this tree nothing starts a run of a session at the
//! end of its background shell job, so that last fact pins a cause that is
//! not there yet: it is what must hold once a job's end does start a run
//! of its origin session.

#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal};
use serde_json::{Value, json};
use tempfile::TempDir;

const MODEL: &str = "member-end-test";
/// The long-term agent of every row's roster: its profile has the shell
/// family.
const MEMBER: &str = "agent:worker";
/// The member of the mob's own plane, on the same profile, which no
/// long-term agent backs: its respawn starts it on a new session.
const WORKER: &str = "scratch-worker";
/// The turn in which the member starts its background job.
const JOB_TURN: &str = "job";
/// The turn a row sends the member after its life was renewed.
const LATER_TURN: &str = "later";
/// How long the job's command would run when nothing ends it: longer than
/// every wait a row allows between the job's start and its last look at it.
const COMMAND_SECS: u32 = 1800;
/// The bound of every wait on a fact. A running job reads the request to
/// end it at its next lease heartbeat, ten seconds apart.
const SETTLE: Duration = Duration::from_mins(2);
/// How long a row watches the model for a request that must not arrive,
/// once the job's end is recorded.
const WATCH: Duration = Duration::from_secs(5);

/// Poll `condition` until it holds or `deadline` runs out; `false` on
/// timeout.
fn eventually(deadline: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if condition() {
            return true;
        }
        if start.elapsed() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Run one job store call to its end.
fn store_read<T>(call: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the job store call")
        .block_on(call)
}

// ---------------------------------------------------------------------------
// The job's command and its process group
// ---------------------------------------------------------------------------

/// A command that records its own process id in `marker` and then stays
/// alive for [`COMMAND_SECS`] seconds with a child in its process group, as
/// a background job that outlives its member's turn does. It names `sh`
/// itself, so it means the same whichever shell the tool starts.
fn a_command_that_stays_alive(marker: &Path) -> String {
    format!(
        "sh -c 'printf \"%s\\n\" \"$$\" > \"{}\"; sleep {COMMAND_SECS} & wait'",
        marker.display()
    )
}

/// Whether any process of the process group `group` is alive: the null
/// signal reaches the group.
fn group_alive(group: Pid) -> bool {
    rustix::process::test_kill_process_group(group).is_ok()
}

/// The process group of the process the command recorded in `marker`, once
/// the command has written it and while that process is alive.
fn recorded_group(marker: &Path) -> Option<Pid> {
    let recorded = std::fs::read_to_string(marker).ok()?;
    let process = Pid::from_raw(recorded.lines().next()?.trim().parse::<i32>().ok()?)?;
    rustix::process::getpgid(Some(process)).ok()
}

/// Ends the job's process group when the row is over, so that a row that
/// fails leaves no command running. It is armed from the row's start: a
/// row that fails before it read the group has it read from the command's
/// own record. It never signals the row's own group, and is disarmed once
/// the row saw the group gone, so that a reused id is never signalled.
struct GroupGuard {
    marker: PathBuf,
    group: Option<Pid>,
    seen_gone: bool,
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        if self.seen_gone {
            return;
        }
        if let Some(group) = self.group.or_else(|| recorded_group(&self.marker))
            && group != rustix::process::getpgrp()
            && group_alive(group)
        {
            let _ = rustix::process::kill_process_group(group, Signal::KILL);
        }
    }
}

// ---------------------------------------------------------------------------
// Loopback model
// ---------------------------------------------------------------------------

fn message_text(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The turn a request belongs to: the tag of the newest `TURN-<tag>` its
/// messages carry. A request that follows a conversation without a new
/// turn of the row's (a wake the runtime starts by itself) keeps the tag
/// of the conversation's last turn.
fn turn_tag(request: &Value) -> Option<String> {
    request["messages"]
        .as_array()?
        .iter()
        .rev()
        .find_map(|message| {
            let text = message_text(message);
            let start = text.rfind("TURN-")?;
            let tag: String = text[start + "TURN-".len()..]
                .chars()
                .take_while(char::is_ascii_alphanumeric)
                .collect();
            (!tag.is_empty()).then_some(tag)
        })
}

/// How many tool answers follow the newest `TURN-<tag>` message of a
/// request.
fn answers_of_the_turn(request: &Value) -> usize {
    let Some(messages) = request["messages"].as_array() else {
        return 0;
    };
    let Some(turn) = messages
        .iter()
        .rposition(|message| message_text(message).contains("TURN-"))
    else {
        return 0;
    };
    messages[turn + 1..]
        .iter()
        .filter(|message| message["role"] == "tool")
        .count()
}

fn last_role(request: &Value) -> String {
    request["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .and_then(|message| message["role"].as_str())
        .unwrap_or_default()
        .to_owned()
}

/// The names of the tools a request offers the model.
fn offered_tools(request: &Value) -> Vec<String> {
    request["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// A streamed answer that is the text `text` and ends the turn.
fn text_reply(text: &str) -> String {
    let delta = json!({ "choices": [{ "delta": { "content": text } }] });
    let done = json!({
        "choices": [{ "finish_reason": "stop" }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 1 }
    });
    format!("data: {delta}\n\ndata: {done}\n\ndata: [DONE]\n\n")
}

/// A streamed answer that is one call of `shell` with `arguments`.
fn shell_call_reply(arguments: &Value, step: usize) -> String {
    let call = json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": format!("call-member-end-{step}"),
                    "type": "function",
                    "function": { "name": "shell", "arguments": arguments.to_string() }
                }]
            }
        }]
    });
    let done = json!({
        "choices": [{ "finish_reason": "tool_calls" }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 1 }
    });
    format!("data: {call}\n\ndata: {done}\n\ndata: [DONE]\n\n")
}

/// What the loopback model holds: every request it answered, and the
/// command the member's job runs.
struct ModelState {
    requests: Mutex<Vec<Value>>,
    command: String,
}

/// The first request of the turn [`JOB_TURN`] is answered with one
/// background `shell` call of the row's command, when `shell` is offered.
/// Every other request is answered with the text `ANSWER-<tag>`.
async fn chat_completions(
    axum::extract::State(state): axum::extract::State<Arc<ModelState>>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let tag = turn_tag(&request).unwrap_or_default();
    let starts_the_job = tag == JOB_TURN
        && answers_of_the_turn(&request) == 0
        && last_role(&request) != "assistant"
        && offered_tools(&request).iter().any(|tool| tool == "shell");
    let step = {
        let mut requests = state.requests.lock().unwrap();
        requests.push(request);
        requests.len()
    };
    let payload = if starts_the_job {
        shell_call_reply(
            &json!({
                "command": state.command,
                "background": true,
                "timeout_secs": COMMAND_SECS,
            }),
            step,
        )
    } else {
        text_reply(&format!("ANSWER-{tag}"))
    };
    ([("content-type", "text/event-stream")], payload)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

/// The loopback chat-completions server.
struct Model {
    base_url: String,
    state: Arc<ModelState>,
}

impl Model {
    fn start(command: String) -> Self {
        let state = Arc::new(ModelState {
            requests: Mutex::new(Vec::new()),
            command,
        });
        let served = Arc::clone(&state);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("model runtime");
            runtime.block_on(async move {
                let app = axum::Router::new()
                    .route(
                        "/v1/chat/completions",
                        axum::routing::post(chat_completions),
                    )
                    .route("/chat/completions", axum::routing::post(chat_completions))
                    .route("/v1/models", axum::routing::get(models))
                    .route("/models", axum::routing::get(models))
                    .with_state(served);
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                    .await
                    .expect("bind the loopback model");
                tx.send(listener.local_addr().expect("model address"))
                    .expect("report the model address");
                axum::serve(listener, app)
                    .await
                    .expect("serve the loopback model");
            });
        });
        let address = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("loopback model address");
        Self {
            base_url: format!("http://{address}"),
            state,
        }
    }

    /// How many requests the model has answered.
    fn answered(&self) -> usize {
        self.state.requests.lock().unwrap().len()
    }

    /// The answers of the tool calls of the turn `tag`, as the model
    /// received them.
    fn tool_answers(&self, tag: &str) -> Vec<String> {
        self.state
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| {
                last_role(request) == "tool" && turn_tag(request).as_deref() == Some(tag)
            })
            .filter_map(|request| request["messages"].as_array()?.last().map(message_text))
            .collect()
    }

    /// Each request the model answered after its first `earlier` ones: the
    /// turn it belongs to and the role of its last message.
    fn requests_after(&self, earlier: usize) -> Vec<(Option<String>, String)> {
        self.state
            .requests
            .lock()
            .unwrap()
            .iter()
            .skip(earlier)
            .map(|request| (turn_tag(request), last_role(request)))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// A mob with one turn-driven profile on the loopback model: `worker` has
/// the shell family.
fn mob_toml(mob_id: &str) -> String {
    format!(
        "[mob]\nid = \"{mob_id}\"\n\n\
         [profiles.worker]\nmodel = \"{MODEL}\"\nprovider = \"self_hosted\"\n\
         external_addressable = true\nruntime_mode = \"turn_driven\"\n\n\
         [profiles.worker.tools]\ncomms = true\nshell = true\n"
    )
}

/// The configuration tables that route the members of `mob_id` to the
/// loopback model at `model_url`.
fn model_tables(mob_id: &str, model_url: &str) -> String {
    let mut tables = format!(
        "[self_hosted]\ndefault_model = \"{MODEL}\"\n\n[self_hosted.servers.loop]\n\
         base_url = \"{model_url}\"\n\n[self_hosted.models.\"{MODEL}\"]\nserver = \"loop\"\n\
         remote_model = \"{MODEL}\"\ndisplay_name = \"Member end test model\"\n\
         family = \"{MODEL}\"\n"
    );
    for realm in ["global".to_string(), format!("mob.{mob_id}")] {
        tables.push_str(&format!(
            "\n[realm.\"{realm}\"]\ndefault_binding = \"loop\"\n\n\
             [realm.\"{realm}\".backend.loop]\nprovider = \"self_hosted\"\n\
             backend_kind = \"self_hosted\"\n\n[realm.\"{realm}\".auth.loop]\n\
             provider = \"self_hosted\"\nauth_method = \"none\"\n\
             source = {{ kind = \"platform_default\" }}\n\n\
             [realm.\"{realm}\".binding.loop]\nbackend_profile = \"loop\"\n\
             auth_profile = \"loop\"\ndefault_model = \"{MODEL}\"\nprovider_default = true\n"
        ));
    }
    tables
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent directory"))
        .expect("create the directory");
    std::fs::write(path, text).expect("write the file");
}

fn remove_provider_keys(command: &mut Command) {
    // The member's model is the loopback one: no provider key reaches the
    // gateway, so nothing can call a real provider.
    for name in [
        "RKAT_ANTHROPIC_API_KEY",
        "ANTHROPIC_API_KEY",
        "RKAT_OPENAI_API_KEY",
        "OPENAI_API_KEY",
        "RKAT_GEMINI_API_KEY",
        "GEMINI_API_KEY",
        "RKAT_SELF_HOSTED_API_KEY",
    ] {
        command.env_remove(name);
    }
}

/// Collect a child's stderr lines.
fn collect_stderr(stderr: std::process::ChildStderr) -> Arc<Mutex<Vec<String>>> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&lines);
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            let Ok(mut sink) = sink.lock() else { break };
            if sink.len() < 20_000 {
                sink.push(line);
            }
        }
    });
    lines
}

fn stderr_tail(lines: &Mutex<Vec<String>>) -> String {
    let Ok(lines) = lines.lock() else {
        return "[stderr unavailable]".to_string();
    };
    let start = lines.len().saturating_sub(80);
    lines[start..].join("\n")
}

/// Every file named `name` under `directory`.
fn files_named(directory: &Path, name: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut open = vec![directory.to_path_buf()];
    while let Some(next) = open.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                open.push(path);
            } else if path.file_name().is_some_and(|file| file == name) {
                found.push(path);
            }
        }
    }
    found
}

// ---------------------------------------------------------------------------
// rpc_gateway
// ---------------------------------------------------------------------------

/// One `rpc_gateway --persistent` with the member [`MEMBER`], driven over
/// its stdio.
struct StdioGateway {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    next_id: u64,
}

impl StdioGateway {
    /// Start the gateway over `state` and initialize it with `mob_config`,
    /// a roster provider and `runtime_options`. The process keeps its
    /// temporary files under `temp`.
    fn boot(mob_config: &str, state: &Path, temp: &Path, runtime_options: &Value) -> Self {
        std::fs::create_dir_all(temp).expect("create the temporary directory");
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .env("TMPDIR", temp)
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        remove_provider_keys(&mut command);
        let mut child = command.spawn().expect("spawn rpc_gateway --persistent");
        let stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        let stderr = collect_stderr(child.stderr.take().expect("gateway stderr"));
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut gateway = Self {
            child,
            stdin,
            lines: rx,
            stderr,
            next_id: 0,
        };
        let response = gateway.request(
            "meta/init",
            json!({
                "mob_config": mob_config,
                "has_roster_provider": true,
                "runtime_options": runtime_options,
                "persistent_state": state,
            }),
            Duration::from_mins(3),
        );
        assert!(
            response.get("error").is_none(),
            "init failed: {response}\n{}",
            stderr_tail(&gateway.stderr)
        );
        gateway
    }

    fn send(&mut self, value: &Value) {
        writeln!(self.stdin, "{value}").expect("write request");
        self.stdin.flush().expect("flush request");
    }

    /// The answer to one request; host callbacks that arrive meanwhile are
    /// answered.
    fn request(&mut self, method: &str, params: Value, deadline: Duration) -> Value {
        self.next_id += 1;
        let id = format!("row-{}", self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let start = Instant::now();
        loop {
            let line = deadline
                .checked_sub(start.elapsed())
                .and_then(|remaining| self.lines.recv_timeout(remaining).ok())
                .unwrap_or_else(|| {
                    panic!(
                        "no response to {method} within {deadline:?}\n{}",
                        stderr_tail(&self.stderr)
                    )
                });
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("method").is_none()
                && message.get("id").and_then(Value::as_str) == Some(id.as_str())
            {
                return message;
            }
            self.answer_callback(&message);
        }
    }

    /// The result of a request the gateway carries out.
    fn done(&mut self, method: &str, params: Value) -> Value {
        let answer = self.request(method, params, SETTLE);
        assert!(
            answer.get("error").is_none() && answer.get("result").is_some(),
            "{method} is carried out: {answer}\n{}",
            stderr_tail(&self.stderr)
        );
        answer["result"].clone()
    }

    fn answer_callback(&mut self, message: &Value) {
        let (Some(method), Some(id)) = (
            message.get("method").and_then(Value::as_str),
            message.get("id").cloned(),
        ) else {
            return;
        };
        match method {
            "callback/roster_provider/roster" => {
                let roster = json!([{
                    "identity": MEMBER,
                    "profile": "worker",
                    "addressability": "addressable",
                    "display_name": null,
                    "labels": {},
                    "context": null,
                    "additional_instructions": []
                }]);
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": roster }));
            }
            other if other.starts_with("callback/") => {
                panic!("unexpected host callback {other}: the row provides only a roster")
            }
            _ => {}
        }
    }

    /// One tracked turn of [`MEMBER`], tagged `tag`, waited until it
    /// completes.
    fn turn(&mut self, tag: &str) {
        let sent = self.request(
            "meta/send",
            json!({
                "identity": MEMBER,
                "content": format!("TURN-{tag} now"),
                "track_turn": true
            }),
            Duration::from_mins(1),
        );
        let ticket = sent["result"]["turn"]["ticket"]
            .as_str()
            .unwrap_or_else(|| panic!("untracked turn: {sent}\n{}", stderr_tail(&self.stderr)))
            .to_owned();
        let waited = self.request(
            "meta/wait_for_turn",
            json!({ "identity": MEMBER, "ticket": ticket, "timeout_ms": 90_000 }),
            SETTLE,
        );
        assert_eq!(
            waited["result"]["state"],
            json!("completed"),
            "the turn {tag} completes: {waited}\n{}",
            stderr_tail(&self.stderr)
        );
    }

    /// One turn of the mob member [`WORKER`], tagged `tag`, waited until
    /// the member's status shows the turn's answer as the last text its
    /// session committed.
    fn worker_turn(&mut self, tag: &str) {
        self.done(
            "meta/send_message",
            json!({ "member_id": WORKER, "message": format!("TURN-{tag} now") }),
        );
        let answer = format!("ANSWER-{tag}");
        let start = Instant::now();
        loop {
            let status = self.done("meta/member_status", json!({ "member_id": WORKER }));
            if status["output_preview"]
                .as_str()
                .is_some_and(|preview| preview.contains(&answer))
            {
                return;
            }
            assert!(
                start.elapsed() < SETTLE,
                "the turn {tag} of {WORKER} completes: {status}\n{}",
                stderr_tail(&self.stderr)
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The session the mob member [`WORKER`] is on, by the mob's own
    /// status read.
    fn worker_session(&mut self) -> String {
        let status = self.done("meta/member_status", json!({ "member_id": WORKER }));
        status["current_session_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{WORKER} is on a session: {status}"))
            .to_owned()
    }

    /// The session the long-term agent [`MEMBER`] is on, by its status
    /// read.
    fn agent_session(&mut self) -> String {
        let status = self.done("meta/status_identity", json!({ "identity": MEMBER }));
        status["session_id"]
            .as_str()
            .unwrap_or_else(|| panic!("{MEMBER} is on a session: {status}"))
            .to_owned()
    }
}

impl Drop for StdioGateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            eprintln!("rpc_gateway stderr:\n{}", stderr_tail(&self.stderr));
        }
    }
}

// ---------------------------------------------------------------------------
// The scene of every row
// ---------------------------------------------------------------------------

/// The member's running background job, as a row staged it.
struct Running {
    /// The session the job's record names as its origin: the member's.
    session: String,
    job: meerkat::JobId,
    /// The process group of the job's command.
    group: Pid,
    /// How many requests the model had answered when the job was staged.
    answered: usize,
}

/// A gateway with the member [`MEMBER`], the loopback model and the file
/// the job's command records its process in.
struct Scene {
    // Dropped first: the job's command, then the gateway. The scratch
    // directory, which holds the command's record, is dropped last.
    guard: GroupGuard,
    gateway: StdioGateway,
    model: Model,
    state: PathBuf,
    marker: PathBuf,
    /// The gateway's job store, opened once the row first reads it.
    jobs: std::cell::OnceCell<Arc<dyn meerkat::DetachedJobStore>>,
    _scratch: TempDir,
}

impl Scene {
    fn start(mob_id: &str) -> Self {
        let scratch = TempDir::new().expect("scratch");
        let app = scratch.path().join("app");
        let outside = scratch.path().join("outside");
        std::fs::create_dir_all(&app).expect("create the app directory");
        std::fs::create_dir_all(&outside).expect("create the outside directory");
        let marker = outside.join("job-process");
        let guard = GroupGuard {
            marker: marker.clone(),
            group: None,
            seen_gone: false,
        };
        let model = Model::start(a_command_that_stays_alive(&marker));
        let named = outside.join("gateway-config.toml");
        write_file(&named, &model_tables(mob_id, &model.base_url));
        let state = app.join("state");
        let gateway = StdioGateway::boot(
            &mob_toml(mob_id),
            &state,
            &outside.join("tmp"),
            &json!({
                "meerkat_config_path": named,
                "identity_bootstrap_mode": { "mode": "eager_materialize" },
            }),
        );
        Self {
            guard,
            gateway,
            model,
            state,
            marker,
            jobs: std::cell::OnceCell::new(),
            _scratch: scratch,
        }
    }

    /// The gateway's job store, opened on its file beside the gateway.
    fn job_store(&self) -> Arc<dyn meerkat::DetachedJobStore> {
        Arc::clone(self.jobs.get_or_init(|| {
            let files = files_named(&self.state, "jobs.sqlite3");
            assert_eq!(
                files.len(),
                1,
                "the gateway keeps one job store file under its state directory: {files:?}"
            );
            Arc::new(
                meerkat::SqliteDetachedJobStore::open(files[0].clone()).expect("open the store"),
            )
        }))
    }

    /// The job's record: its terminal result and whether it holds a request
    /// to end it.
    fn job(&self, job: &meerkat::JobId) -> meerkat::JobSnapshot {
        let jobs = meerkat::DetachedJobService::new(self.job_store());
        store_read(jobs.get(job))
            .expect("read the job")
            .expect("the job's record")
    }

    /// The own turn of the long-term agent [`MEMBER`] starts one background
    /// `shell` job that runs the row's command. Answers the job, whose
    /// command's process group is alive and which nothing has asked to end.
    fn a_member_with_a_running_background_job(&mut self) -> Running {
        self.gateway.turn(JOB_TURN);
        self.the_running_job()
    }

    /// [`Self::a_member_with_a_running_background_job`], for the member
    /// [`WORKER`] of the mob's own plane, which the row adds first: a name
    /// the roster does not hold, so no long-term agent backs it. The
    /// gateway's answers to the row's retire and respawn of it say so.
    fn a_mob_member_with_a_running_background_job(&mut self) -> Running {
        self.gateway.done(
            "meta/ensure_member",
            json!({ "role": "worker", "agent_identity": WORKER }),
        );
        self.gateway.worker_turn(JOB_TURN);
        self.the_running_job()
    }

    /// The one job the turn [`JOB_TURN`] started, read from the job store,
    /// with its command's process group.
    fn the_running_job(&mut self) -> Running {
        let answers = self.model.tool_answers(JOB_TURN);
        assert_eq!(
            answers.len(),
            1,
            "staging: the member's turn made one `shell` call and got its answer: {answers:?}; \
             requests {:?}\n{}",
            self.model.requests_after(0),
            stderr_tail(&self.gateway.stderr)
        );
        let jobs = store_read(self.job_store().list_all(16)).expect("list the jobs");
        assert_eq!(
            jobs.len(),
            1,
            "staging: the call recorded one durable job; the call's answer: {}",
            answers[0]
        );
        let job = jobs[0].job_id.clone();
        let session = jobs[0].spec.origin_session_id.to_string();

        let mut recorded = None;
        let started = eventually(SETTLE, || {
            recorded = recorded_group(&self.marker);
            recorded.is_some()
        });
        assert!(
            started,
            "staging: the job's command started and its process has a process group"
        );
        let group = recorded.expect("a process group");
        assert_ne!(
            group,
            rustix::process::getpgrp(),
            "staging: the job's command runs in a process group of its own, not the row's"
        );
        self.guard.group = Some(group);
        assert!(
            group_alive(group),
            "staging: the job's process group {group:?} is alive"
        );
        let running = self.job(&job);
        assert!(
            running.terminal_result.is_none() && !running.cancel_requested,
            "staging: the job is running and nothing asked it to end (terminal {:?}, cancel \
             requested: {})",
            running.terminal_result,
            running.cancel_requested
        );
        Running {
            session,
            job,
            group,
            answered: self.model.answered(),
        }
    }

    /// The member's job is ended: its record's terminal result is the
    /// cancellation, and after that its command's process group is gone, by
    /// its own signal check and not by the record's word. No job of the
    /// member's session is left without a terminal result. `after` says
    /// what the row did to the member.
    fn the_job_is_ended(&mut self, running: &Running, after: &str) {
        let mut record = self.job(&running.job);
        eventually(SETTLE, || {
            record = self.job(&running.job);
            record.terminal_result.is_some()
        });
        assert_eq!(
            record.terminal_result,
            Some(meerkat::JobTerminalResult::Cancelled),
            "{after}: the background shell job of its session {} is cancelled (phase {:?}, \
             cancel requested: {}, its process group alive: {})\n{}",
            running.session,
            record.phase,
            record.cancel_requested,
            group_alive(running.group),
            stderr_tail(&self.gateway.stderr)
        );
        assert!(
            eventually(SETTLE, || !group_alive(running.group)),
            "{after}: the job is ended and its process group {:?} is still alive",
            running.group
        );
        self.guard.seen_gone = true;
        let left: Vec<String> = store_read(self.job_store().list_all(16))
            .expect("list the jobs")
            .into_iter()
            .filter(|job| {
                job.spec.origin_session_id.to_string() == running.session
                    && job.terminal_result.is_none()
            })
            .map(|job| job.job_id.to_string())
            .collect();
        assert!(
            left.is_empty(),
            "{after}: no job of its session {} is left running: {left:?}",
            running.session
        );
    }

    /// The member's job runs on: its record holds no terminal result and no
    /// request to end it, and its command's process group is alive. The
    /// request an archive makes is written before the archive answers, so
    /// this is read as a fact once the member's next turn has completed,
    /// with no wait. `after` says what the row did to the member.
    fn the_job_runs_on(&self, running: &Running, after: &str) {
        let record = self.job(&running.job);
        assert!(
            record.terminal_result.is_none()
                && !record.cancel_requested
                && group_alive(running.group),
            "{after}: the background shell job of its session {} runs on (terminal {:?}, \
             cancel requested: {}, its process group alive: {})\n{}",
            running.session,
            record.terminal_result,
            record.cancel_requested,
            group_alive(running.group),
            stderr_tail(&self.gateway.stderr)
        );
    }

    /// Once the job's end is recorded, the model receives no request for
    /// the session the job started in: the requests it answered since the
    /// job was staged are exactly `later_turns`, one request for each turn
    /// the row itself sent the member afterwards, and nothing else. A
    /// request for the old session would keep the job's turn as its tag,
    /// and one without a turn of the row's is listed too. The row watches
    /// for [`WATCH`] after the end before it reads the list.
    ///
    /// On this tree nothing starts a run of a session at the end of its
    /// background shell job, so no change of the archive step turns this
    /// check red here. It pins what must hold once a job's end does start
    /// a run of its origin session: an archived session gets none.
    fn the_model_received_only(&self, running: &Running, later_turns: &[&str], after: &str) {
        std::thread::sleep(WATCH);
        let received = self.model.requests_after(running.answered);
        let turns: Vec<Option<&str>> = received.iter().map(|(turn, _)| turn.as_deref()).collect();
        let stated: Vec<Option<&str>> = later_turns.iter().copied().map(Some).collect();
        assert_eq!(
            turns,
            stated,
            "{after}: no model request follows for the session {} its job started in; the \
             model answered (turn, role of the last message): {received:?}\n{}",
            running.session,
            stderr_tail(&self.gateway.stderr)
        );
    }
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// A member that started a background shell job is retired: the job is
/// cancelled, its command's process group is gone, and the model receives
/// no further request. The member is one of the mob's own plane, which no
/// long-term agent backs: its retirement archives its session.
#[test]
fn a_retired_members_background_shell_job_is_ended() {
    let mut scene = Scene::start("member-end-retired");
    let running = scene.a_mob_member_with_a_running_background_job();

    let retired = scene
        .gateway
        .done("meta/retire_member", json!({ "member_id": WORKER }));
    assert!(
        retired.get("identity_first").is_none(),
        "the gateway retired a member of the mob's own plane, no long-term agent: {retired}"
    );

    let after = format!("the member is retired ({retired})");
    scene.the_job_is_ended(&running, &after);
    scene.the_model_received_only(&running, &[], &after);
}

/// The other side of a retirement: `meta/retire` of a long-term agent
/// releases its member and keeps the agent seated on its session, which is
/// not archived. Once the agent has taken its next turn on that session,
/// nothing has asked its background shell job to end: the job runs on with
/// the session, and its command's process group is alive.
#[test]
fn a_released_long_term_agent_keeps_its_session_and_its_background_shell_job() {
    let mut scene = Scene::start("member-end-released");
    let running = scene.a_member_with_a_running_background_job();

    let released = scene
        .gateway
        .done("meta/retire", json!({ "identity": MEMBER }));
    scene.gateway.turn(LATER_TURN);
    assert_eq!(
        scene.gateway.agent_session(),
        running.session,
        "the released agent took its next turn on its own session"
    );

    let after = format!("the long-term agent is released ({released})");
    scene.the_job_runs_on(&running, &after);
}

/// A member that started a background shell job is respawned onto a new
/// session: the job of the session it left is cancelled and its command's
/// process group is gone. The member then takes a turn on its new session,
/// and the model receives no request but that turn's. The member is one of
/// the mob's own plane, which no long-term agent backs: such a member's
/// respawn retires it and starts its successor on a new session.
#[test]
fn a_member_respawned_onto_a_new_session_has_its_background_shell_job_ended() {
    let mut scene = Scene::start("member-end-respawned");
    let running = scene.a_mob_member_with_a_running_background_job();

    let respawned = scene
        .gateway
        .done("meta/respawn_member", json!({ "member_id": WORKER }));
    assert!(
        respawned.get("identity_first").is_none(),
        "the gateway respawned a member of the mob's own plane, no long-term agent: {respawned}"
    );

    let after = format!("the member is respawned onto a new session ({respawned})");
    scene.the_job_is_ended(&running, &after);
    scene.gateway.worker_turn(LATER_TURN);
    assert_ne!(
        scene.gateway.worker_session(),
        running.session,
        "the respawned member took its next turn on a new session"
    );
    scene.the_model_received_only(&running, &[LATER_TURN], &after);
}

/// The other side, so that the rows beside this one are not read as "every
/// respawn": a long-term agent is respawned on its own session, which is
/// not archived. Once the respawned member has taken its next turn on that
/// session, nothing has asked its background shell job to end: the job
/// runs on with the session, and its command's process group is alive.
#[test]
fn a_member_respawned_on_its_own_session_keeps_its_background_shell_job() {
    let mut scene = Scene::start("member-end-kept-session");
    let running = scene.a_member_with_a_running_background_job();

    let respawned = scene
        .gateway
        .done("meta/respawn", json!({ "identity": MEMBER }));
    assert_eq!(
        respawned["session_id"],
        json!(running.session),
        "the respawn keeps the long-term agent's session: {respawned}"
    );
    scene.gateway.turn(LATER_TURN);

    let after = format!("the member is respawned on its own session ({respawned})");
    scene.the_job_runs_on(&running, &after);
}

/// A member that started a background shell job is reset onto a new
/// session: the job of the session it left is cancelled and its command's
/// process group is gone. The member then takes a turn on its new session,
/// and the model receives no request but that turn's.
#[test]
fn a_reset_members_background_shell_job_is_ended() {
    let mut scene = Scene::start("member-end-reset");
    let running = scene.a_member_with_a_running_background_job();

    let reset = scene
        .gateway
        .done("meta/reset", json!({ "identity": MEMBER }));

    let after = format!("the member is reset ({reset})");
    scene.the_job_is_ended(&running, &after);
    scene.gateway.turn(LATER_TURN);
    assert_ne!(
        scene.gateway.agent_session(),
        running.session,
        "the reset member took its next turn on a new session"
    );
    scene.the_model_received_only(&running, &[LATER_TURN], &after);
}
