//! Real-process rows: the end of a background shell job wakes the agent that
//! started it, on the stock `rkat-rpc` server.
//!
//! One `rkat-rpc` process serves one realm from a state root in a temporary
//! directory, with an emptied environment and no provider key. Its model is a
//! scripted chat-completions server on loopback that keeps every request it
//! is sent. With no call queued, the stand-in builds a `shell_job_status`
//! call from a job record in the new part of the request (everything after
//! the model's last answer), or answers plain text. The row gives it no
//! instruction after the start turn.
//!
//! The first row: the agent starts a background shell job by its own `shell`
//! call and its turn ends. While the job is held the session is idle and the
//! model is asked nothing. The job's end is then the only thing that happens:
//! the row sends no request to the server until the new run is over. Exactly
//! one run starts, its first model request carries the job's record (the id
//! of the start answer, completed, the result), and nothing follows it.
//!
//! The second row is the negative twin: a job the host starts on the same
//! kind of session (`monitors/start`, the one host route of this server that
//! starts a detached job on a session) ends, and no run starts.
//!
//! The other rows hold the agent's own job while something else happens on
//! the session, and then release it: a host monitor ends first (one row per
//! delivery: record, notification, queued event), or a plain client turn
//! runs first. In each the registration keeps serving and the own job's
//! end starts exactly one run with its record. The twin's printed server
//! log is where a registration the server took down would show.
//!
//! The kill rows: the server is killed with SIGKILL while the job-end turn
//! is in flight (one row before the turn committed anything, one after a
//! committed tool round), started again on the same directories, and must
//! serve the session's next turn with no run starting by itself. Each row
//! then holds the end to its telling: a later turn that uses the session's
//! shell tells an end no completed turn took once, by one notice, or by the
//! record alone where the killed turn's committed round kept it, and over
//! both servers the session's channel carries one
//! `background_job_completed` event for the end. The
//! stand-in leaves the turn's last model request unanswered so that the
//! turn is in flight at the kill. With `RKAT_TEST_KEEP_KILLED_STATE_DIR`
//! set, each kill row also leaves a copy of the killed server's
//! directories there, for another build of the server to be run on it.
//!
//! One more row kills the server while the agent's job is still running.
//! The new server is sent nothing until the job's lease has ended, and
//! makes no model request in that time; the client's next turn is the
//! session's first model call, and its first model request carries the
//! report of the lost job once. A second client turn does not carry it
//! again, and no run starts besides the two turns.
//!
//! The binary is the one `RKAT_TEST_BIN_RKAT_RPC` names (the e2e-system lane
//! stages a plain `cargo build -p meerkat-rpc --bin rkat-rpc` there), else
//! the one Cargo built beside this test.

#![cfg(any(target_os = "linux", target_os = "macos"))]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::large_futures,
    clippy::disallowed_methods
)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;
use tokio::time::{Duration, sleep, timeout};

const MODEL: &str = "job-end-wake-model";
const REALM: &str = "job-end-wake";
/// A request to the server must answer within this.
const CALL_DEADLINE: Duration = Duration::from_mins(2);
/// A job's end must show (a new model request, or its marker file) within
/// this.
const JOB_END_BOUND: Duration = Duration::from_secs(30);
/// How long a row keeps watching after the thing it waited for: a second
/// run, or a run nobody is owed, would show there.
const QUIET_WINDOW: Duration = Duration::from_secs(4);
/// How long the first row holds the job while it watches the idle session.
const HELD_WINDOW: Duration = Duration::from_secs(1);
/// The period of a row's reads of its own counters and marker files.
const SAMPLE: Duration = Duration::from_millis(20);
/// How long a server that was ended may take to end its output (every
/// holder of its pipe gone, the reader at the end of the stream).
const STREAM_END_BOUND: Duration = Duration::from_secs(20);
/// The most characters of one text a row prints.
const PRINTED_CHARS: usize = 700;
/// The most characters of the server's own log a row prints: its end,
/// where a registration the server took down would show.
const SERVER_LOG_CHARS: usize = 6000;
/// The prompt of the first row's start turn.
const START_PROMPT: &str = "start the job, then wait for it";
/// What the held job prints when it is released.
const RESULT_TOKEN: &str = "process-row-result-token";
/// What the host-started job prints.
const HOST_JOB_TOKEN: &str = "process-row-host-job-token";
/// The path every model request of the server goes to.
const CHAT_PATH: &str = "/v1/chat/completions";
/// The search path the server process is given: the shell tool resolves
/// `sh` on it, and the job's `sleep` and `printf` are found on it.
const SERVER_PATH: &str = "/usr/bin:/bin";
/// The prompt of the client's turn after a killed server was started again.
const AFTER_KILL_PROMPT: &str = "say ok after the restart";
/// The prompt of the client's second turn after the restart, which the
/// stand-in answers with one `shell_job_status` call: the turn in which the
/// server that was started again first uses the session's shell.
const AFTER_KILL_SHELL_PROMPT: &str = "check the job after the restart";
/// The prompt of the client's last turn after the restart.
const AFTER_KILL_LAST_PROMPT: &str = "say ok once more";
/// How the ordinary notice of a background job's end begins in a model
/// request.
const JOB_END_NOTICE_START: &str = "Background job `";
/// The event the session's channel carries for a job's end.
const JOB_END_EVENT: &str = "background_job_completed";
/// When this variable names a directory, a kill row leaves there a copy of
/// its directories as the killed server left them (one directory per
/// scene, with a `FACTS.json` beside the copy), for a run of another
/// build of the server on the same state. Unset, nothing is kept.
const KEEP_KILLED_STATE_ENV: &str = "RKAT_TEST_KEEP_KILLED_STATE_DIR";
/// The word the server's log carries when recovery repairs an interrupted
/// run's tail and commits it: the name of that recovery disposition.
const REPAIRED_TAIL_LOG_WORD: &str = "RepairAndCommitInterrupted";
/// The client's second prompt after the kill, in the row that kills the
/// server while the agent's job runs.
const SECOND_AFTER_KILL_PROMPT: &str = "say ok once more";
/// The timeout that row gives the agent's job. A shell job's lease ends
/// that long, plus the worker's settlement margin, after the worker's last
/// renewal; the row kills the server well inside it.
const LOST_JOB_TIMEOUT_SECS: u64 = 30;
/// The margin a shell job's lease adds to the job's timeout (the shell job
/// manager's `LEASE_SETTLEMENT_MARGIN`).
const LEASE_MARGIN: Duration = Duration::from_mins(1);
/// What the row waits beyond the latest instant the lease can end at.
const LEASE_SLACK: Duration = Duration::from_secs(3);
/// The error the recovery pass writes for a job whose worker was lost; the
/// report of that end carries it.
const LOST_WORKER_WORDS: &str = "non-resumable shell worker was lost";

fn clip(text: &str) -> String {
    let mut clipped: String = text.chars().take(PRINTED_CHARS).collect();
    if text.chars().count() > PRINTED_CHARS {
        clipped.push_str(" ...(clipped)");
    }
    clipped
}

/// The server binary: the staged one when the lane names it, else the one
/// Cargo and nextest advertise to this crate's integration tests.
fn rkat_rpc_binary() -> PathBuf {
    let named = std::env::var_os("RKAT_TEST_BIN_RKAT_RPC")
        .or_else(|| std::env::var_os("CARGO_BIN_EXE_rkat-rpc"))
        .map(PathBuf::from)
        .expect("RKAT_TEST_BIN_RKAT_RPC or CARGO_BIN_EXE_rkat-rpc names the server binary");
    assert!(named.exists(), "rkat-rpc binary at {}", named.display());
    named
}

/// The text of a chat message's `content` (a string, or text parts).
fn text_of(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join(" "),
        _ => String::new(),
    }
}

/// The job id a text names: `job_` and a hyphenated hex id.
fn job_id_in(text: &str) -> Option<String> {
    text.match_indices("job_").find_map(|(at, _)| {
        let id: String = text[at + 4..]
            .chars()
            .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
            .collect();
        (id.len() >= 32).then(|| format!("job_{id}"))
    })
}

fn messages_of(body: &Value) -> &[Value] {
    body["messages"].as_array().map_or(&[], Vec::as_slice)
}

/// The part of a request that is new since the model last answered:
/// everything after its last assistant message.
fn new_part(messages: &[Value]) -> &[Value] {
    let from = messages
        .iter()
        .rposition(|message| message["role"] == "assistant")
        .map_or(0, |at| at + 1);
    &messages[from..]
}

/// The texts of the user-role messages of `messages`, in order. On this
/// wire a runtime notice is a user-role message too.
fn user_role_texts(messages: &[Value]) -> Vec<String> {
    messages
        .iter()
        .filter(|message| message["role"] == "user")
        .map(|message| text_of(&message["content"]))
        .collect()
}

fn offered_tools(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

type ScriptedCall = (String, &'static str, Value);

/// One act of the stand-in: the request whose new part named the job, the
/// job id it read there, and the id of the call it built from it.
#[derive(Debug, Clone)]
struct Acted {
    request: usize,
    job_id: String,
    call_id: String,
}

#[derive(Default)]
struct Script {
    /// Calls the row queued: they come first, one per request.
    queue: VecDeque<ScriptedCall>,
    /// Every chat request, with the time it arrived.
    requests: Vec<(u128, Value)>,
    /// Every other request the listener was sent, by request line.
    other: Vec<String>,
    acted: Vec<Acted>,
    /// From this model request on (by index), a request is kept and left
    /// unanswered: its turn stays in flight until the server is killed.
    hold_from: Option<usize>,
}

/// The stand-in model: an OpenAI-compatible chat-completions server on
/// loopback.
struct StandIn {
    script: Arc<Mutex<Script>>,
    port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for StandIn {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn sse(value: &Value) -> String {
    format!("data: {value}\n\n")
}

/// Keeps `body` and answers it: a queued call, else a `shell_job_status`
/// call for a job a user-role message of the new part names and the
/// stand-in has not acted on (one call per such job: the first now, the
/// others queued for the requests that follow), else plain text. A request
/// the row holds (see [`StandIn::hold_from`]) is kept and gets no answer.
fn chat_reply(script: &Mutex<Script>, body: Value, at_ms: u128) -> Option<String> {
    let mut script = script.lock().expect("script");
    let index = script.requests.len();
    if script.hold_from.is_some_and(|from| index >= from) {
        script.requests.push((at_ms, body));
        return None;
    }
    let mut next = script.queue.pop_front();
    if next.is_none() {
        let mut named: Vec<String> = Vec::new();
        for job_id in user_role_texts(new_part(messages_of(&body)))
            .iter()
            .filter_map(|text| job_id_in(text))
        {
            if script.acted.iter().all(|done| done.job_id != job_id) && !named.contains(&job_id) {
                named.push(job_id);
            }
        }
        for job_id in named {
            let call_id = format!("stand_in_act_{}", script.acted.len());
            script.acted.push(Acted {
                request: index,
                job_id: job_id.clone(),
                call_id: call_id.clone(),
            });
            script
                .queue
                .push_back((call_id, "shell_job_status", json!({ "job_id": job_id })));
        }
        next = script.queue.pop_front();
    }
    script.requests.push((at_ms, body));
    let mut reply = String::new();
    match next {
        Some((id, name, args)) => {
            reply.push_str(&sse(&json!({
                "choices": [{
                    "delta": { "tool_calls": [{
                        "index": 0,
                        "id": id,
                        "type": "function",
                        "function": { "name": name, "arguments": args.to_string() }
                    }] },
                    "finish_reason": null
                }]
            })));
            reply.push_str(&sse(&json!({
                "choices": [{ "delta": {}, "finish_reason": "tool_calls" }]
            })));
        }
        None => {
            reply.push_str(&sse(&json!({
                "choices": [{ "delta": { "content": "ok" }, "finish_reason": null }]
            })));
            reply.push_str(&sse(&json!({
                "choices": [{ "delta": {}, "finish_reason": "stop" }]
            })));
        }
    }
    reply.push_str(&sse(&json!({
        "choices": [],
        "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
    })));
    reply.push_str("data: [DONE]\n\n");
    Some(reply)
}

async fn serve(mut socket: tokio::net::TcpStream, script: Arc<Mutex<Script>>, started: Instant) {
    use tokio::io::AsyncReadExt;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let request_line = head.lines().next().unwrap_or_default().to_string();
    let content_length = head
        .to_ascii_lowercase()
        .lines()
        .find_map(|line| {
            line.strip_prefix("content-length:")
                .map(|value| value.trim().to_string())
        })
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    while buffer.len() < header_end + content_length {
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
    let is_chat = request_line
        .split_whitespace()
        .nth(1)
        .is_some_and(|path| path == CHAT_PATH)
        && request_line.starts_with("POST ");
    let response = if is_chat {
        let body: Value = serde_json::from_slice(&buffer[header_end..header_end + content_length])
            .unwrap_or_default();
        let Some(reply) = chat_reply(&script, body, started.elapsed().as_millis()) else {
            // A held request: the connection stays open and unanswered
            // until the server that made it is gone.
            let mut rest = [0u8; 64];
            while matches!(socket.read(&mut rest).await, Ok(read) if read > 0) {}
            return;
        };
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
            reply.len()
        )
    } else {
        script.lock().expect("script").other.push(request_line);
        "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
    };
    let _ = socket.write_all(response.as_bytes()).await;
    let _ = socket.shutdown().await;
}

impl StandIn {
    async fn start(started: Instant) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the stand-in model");
        let port = listener.local_addr().expect("stand-in address").port();
        let script = Arc::new(Mutex::new(Script::default()));
        let shared = Arc::clone(&script);
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(serve(socket, Arc::clone(&shared), started));
            }
        });
        Self { script, port, task }
    }

    fn push(&self, id: &str, name: &'static str, args: Value) {
        self.script
            .lock()
            .expect("script")
            .queue
            .push_back((id.to_string(), name, args));
    }

    /// How many requests of any path the listener was sent so far.
    fn requests(&self) -> usize {
        let script = self.script.lock().expect("script");
        script.requests.len() + script.other.len()
    }

    /// From model request `index` on, a request is kept and left
    /// unanswered.
    fn hold_from(&self, index: usize) {
        self.script.lock().expect("script").hold_from = Some(index);
    }

    /// Every model request from now on is answered again.
    fn answer_again(&self) {
        self.script.lock().expect("script").hold_from = None;
    }

    /// How many model requests were made so far.
    fn chat_requests(&self) -> usize {
        self.script.lock().expect("script").requests.len()
    }

    fn other_requests(&self) -> Vec<String> {
        self.script.lock().expect("script").other.clone()
    }

    fn request(&self, index: usize) -> Option<(u128, Value)> {
        self.script
            .lock()
            .expect("script")
            .requests
            .get(index)
            .cloned()
    }

    fn acted(&self) -> Vec<Acted> {
        self.script.lock().expect("script").acted.clone()
    }

    /// The answer to the call `call_id` as the model was sent it: the text
    /// of the tool-role message that names it.
    fn answer(&self, call_id: &str) -> Option<String> {
        let script = self.script.lock().expect("script");
        script.requests.iter().rev().find_map(|(_, body)| {
            messages_of(body)
                .iter()
                .find(|message| message["role"] == "tool" && message["tool_call_id"] == call_id)
                .map(|message| text_of(&message["content"]))
        })
    }

    /// The realm document: this server as the realm's model, and `sh` as
    /// the shell program (the default one is not installed everywhere).
    fn realm_doc(&self) -> String {
        let port = self.port;
        format!(
            r#"[shell]
program = "sh"

[self_hosted.servers.scripted]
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
}

/// The directories of one row, all under one temporary directory.
struct Roots {
    temp: TempDir,
    home: PathBuf,
    project: PathBuf,
    state_root: PathBuf,
}

impl Roots {
    async fn new(realm_doc: &str) -> Self {
        let temp = TempDir::new().expect("temp dir");
        let home = temp.path().join("home");
        let project = temp.path().join("project");
        let state_root = temp.path().join("realms");
        for dir in [&home, &project, &state_root] {
            tokio::fs::create_dir_all(dir).await.expect("create root");
        }
        let realm_dir = state_root.join(REALM);
        tokio::fs::create_dir_all(&realm_dir)
            .await
            .expect("create realm dir");
        tokio::fs::write(realm_dir.join("config.toml"), realm_doc)
            .await
            .expect("write realm doc");
        Self {
            temp,
            home,
            project,
            state_root,
        }
    }

    fn stderr_path(&self) -> PathBuf {
        self.temp.path().join("rkat-rpc.stderr")
    }
}

/// A JSON-RPC client over one `rkat-rpc` process's stdio. Every line the
/// server writes is kept with the time it was read.
struct RpcHost {
    row: &'static str,
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::UnboundedReceiver<(u128, String)>,
    next_id: u64,
    /// Every line that was not an awaited response, in order.
    notifications: Vec<(u128, String)>,
    /// How many requests this client sent.
    calls: usize,
}

impl RpcHost {
    /// Starts the server with an emptied environment: only the home and
    /// config directories of the row and a fixed search path.
    fn spawn(row: &'static str, started: Instant, binary: &Path, roots: &Roots) -> Self {
        let stderr = std::fs::File::create(roots.stderr_path()).expect("stderr file");
        let mut child = Command::new(binary)
            .env_clear()
            .env("HOME", &roots.home)
            .env("XDG_CONFIG_HOME", roots.home.join("config"))
            .env("PATH", SERVER_PATH)
            .current_dir(&roots.project)
            .arg("--realm")
            .arg(REALM)
            .arg("--state-root")
            .arg(&roots.state_root)
            .arg("--context-root")
            .arg(&roots.project)
            .arg("--user-config-root")
            .arg(&roots.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr))
            .kill_on_drop(true)
            .spawn()
            .expect("rkat-rpc spawns");
        let stdin = child.stdin.take().expect("stdin pipe");
        let stdout = child.stdout.take().expect("stdout pipe");
        let (sender, lines) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                if sender.send((started.elapsed().as_millis(), line)).is_err() {
                    return;
                }
            }
        });
        println!(
            "OBS {row} server {} started (pid {:?}) at +{} ms with an emptied environment",
            binary.display(),
            child.id(),
            started.elapsed().as_millis()
        );
        Self {
            row,
            child,
            stdin,
            lines,
            next_id: 1,
            notifications: Vec::new(),
            calls: 0,
        }
    }

    /// Sends one request and waits for its response; other lines are kept.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.next_id;
        self.next_id += 1;
        self.calls += 1;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .expect("write request");
        self.stdin.flush().await.expect("flush request");
        let wait = async {
            loop {
                let (at, line) = self
                    .lines
                    .recv()
                    .await
                    .unwrap_or_else(|| panic!("rkat-rpc closed stdout during {method}"));
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if message["id"].as_u64() != Some(id) {
                    self.notifications.push((at, line));
                    continue;
                }
                return match message.get("error") {
                    Some(error) if !error.is_null() => Err(error.clone()),
                    _ => Ok(message["result"].clone()),
                };
            }
        };
        timeout(CALL_DEADLINE, wait)
            .await
            .unwrap_or_else(|_| panic!("{method} did not answer in time"))
    }

    async fn ok(&mut self, method: &str, params: Value) -> Value {
        self.call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    /// Keeps every line the server wrote so far. Sends nothing.
    fn drain(&mut self) {
        while let Ok(entry) = self.lines.try_recv() {
            self.notifications.push(entry);
        }
    }

    /// Keeps every line the server wrote until its output ends: the reader
    /// task met the end of the stream and dropped its sender, which closes
    /// this channel. For a server that was ended. Answers whether that end
    /// was met within `bound`; a count made after `false` may be short.
    async fn drain_to_the_end(&mut self, bound: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + bound;
        loop {
            match tokio::time::timeout_at(deadline, self.lines.recv()).await {
                Ok(Some(entry)) => self.notifications.push(entry),
                Ok(None) => return true,
                Err(_) => return false,
            }
        }
    }

    /// The `session/event` notifications of `session` from index `since`:
    /// the time each was read and its event type.
    fn session_events(&self, session: &str, since: usize) -> Vec<(u128, String)> {
        self.notifications[since..]
            .iter()
            .filter_map(|(at, line)| {
                let message = serde_json::from_str::<Value>(line).ok()?;
                let params = &message["params"];
                (message["method"] == "session/event" && params["session_id"] == session)
                    .then(|| {
                        params["event"]["payload"]["type"]
                            .as_str()
                            .map(str::to_owned)
                    })
                    .flatten()
                    .map(|name| (*at, name))
            })
            .collect()
    }

    fn print_events(&self, session: &str, since: usize) {
        let line: Vec<String> = self
            .session_events(session, since)
            .iter()
            .map(|(at, name)| format!("+{at} {name}"))
            .collect();
        println!(
            "OBS {} session {session} events since notification {since}: {}",
            self.row,
            line.join(", ")
        );
    }

    async fn is_active(&mut self, session: &str) -> Option<bool> {
        self.ok("session/read", json!({ "session_id": session }))
            .await["is_active"]
            .as_bool()
    }

    async fn history(&mut self, session: &str) -> Vec<Value> {
        let history = self
            .ok(
                "session/history",
                json!({ "session_id": session, "limit": 200 }),
            )
            .await;
        assert_eq!(
            history["has_more"],
            json!(false),
            "one page holds the row's history"
        );
        history["messages"].as_array().cloned().unwrap_or_default()
    }

    async fn shutdown(mut self) {
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }

    /// Kills the server with SIGKILL, as a host that loses power: nothing
    /// of the process runs again. Returns once the process is reaped.
    async fn kill(&mut self) {
        self.child.start_kill().expect("SIGKILL the server");
        let status = self.child.wait().await.expect("reap the killed server");
        println!(
            "OBS {} the server was killed with SIGKILL and reaped: {status}",
            self.row
        );
    }

    /// Stops the server and reads what it wrote to the end of the stream.
    /// Every line of it is then kept, and the process can make no further
    /// model request: a count taken after this is final.
    async fn stop_and_read_to_the_end(&mut self) {
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
        let rest = async {
            while let Some(entry) = self.lines.recv().await {
                self.notifications.push(entry);
            }
        };
        timeout(CALL_DEADLINE, rest)
            .await
            .expect("the stopped server's output did not end");
    }
}

/// Copies the directory `from` and everything under it to `to`: regular
/// files and directories, and symbolic links as links.
fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create the copy's directory");
    for entry in std::fs::read_dir(from).expect("read a directory to copy") {
        let entry = entry.expect("a directory entry");
        let kind = entry.file_type().expect("the entry's kind");
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target);
        } else if kind.is_symlink() {
            let link = std::fs::read_link(entry.path()).expect("read a link to copy");
            std::os::unix::fs::symlink(link, &target).expect("copy a link");
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).expect("copy a file");
        }
    }
}

/// One row's server, stand-in model and directories.
struct Row {
    row: &'static str,
    started: Instant,
    stand_in: StandIn,
    roots: Roots,
    host: RpcHost,
    /// How many job-end events the killed server sent on the session's
    /// channel, read after it was reaped.
    job_end_events_of_the_killed_server: usize,
    /// The index of the first model request of the server that was
    /// started again.
    first_request_after_the_restart: usize,
}

impl Row {
    async fn open(row: &'static str) -> Self {
        let started = Instant::now();
        let stand_in = StandIn::start(started).await;
        let roots = Roots::new(&stand_in.realm_doc()).await;
        let host = RpcHost::spawn(row, started, &rkat_rpc_binary(), &roots);
        Self {
            row,
            started,
            stand_in,
            roots,
            host,
            job_end_events_of_the_killed_server: 0,
            first_request_after_the_restart: 0,
        }
    }

    fn now(&self) -> u128 {
        self.started.elapsed().as_millis()
    }

    /// Creates a session whose first turn is `prompt`, with the shell tool.
    async fn create_session(&mut self, prompt: &str) -> String {
        let created = self
            .host
            .ok(
                "session/create",
                json!({
                    "prompt": prompt,
                    "model": MODEL,
                    "provider": "self_hosted",
                    "enable_builtins": true,
                    "enable_shell": true,
                }),
            )
            .await;
        let session = created["session_id"]
            .as_str()
            .unwrap_or_else(|| panic!("session/create carries a session_id: {created}"))
            .to_owned();
        println!(
            "OBS {} session {session} created and its first turn returned at +{} ms; model requests so far {}",
            self.row,
            self.now(),
            self.stand_in.chat_requests()
        );
        session
    }

    /// Waits until the stand-in was sent more than `requests` model
    /// requests, within `bound`.
    async fn model_request_after(&self, requests: usize, bound: Duration) -> bool {
        let deadline = Instant::now() + bound;
        while self.stand_in.chat_requests() <= requests && Instant::now() < deadline {
            sleep(SAMPLE).await;
        }
        self.stand_in.chat_requests() > requests
    }

    /// When `path` first exists, within `bound`.
    async fn wait_for_file(&self, path: &Path, bound: Duration) -> Option<u128> {
        let deadline = Instant::now() + bound;
        loop {
            if path.exists() {
                return Some(self.now());
            }
            if Instant::now() >= deadline {
                return None;
            }
            sleep(SAMPLE).await;
        }
    }

    /// Starts a detached job by the host's own route on this server:
    /// `monitors/start` starts a shell job on the session's own operation
    /// registry, by the host and not by the session's tool call. The job
    /// sleeps a second, prints a token and writes `finished`. Its id.
    async fn start_host_job(
        &mut self,
        session: &str,
        key: &str,
        delivery: Value,
        finished: &Path,
    ) -> String {
        let started = self
            .host
            .ok(
                "monitors/start",
                json!({
                    "session_id": session,
                    "submission_key": key,
                    "command": format!(
                        "sleep 1; printf {HOST_JOB_TOKEN}; echo done > '{}'",
                        finished.display()
                    ),
                    "timeout_secs": 30,
                    "protocol": "lines",
                    "restart_class": "non_resumable",
                    "delivery": delivery,
                }),
            )
            .await;
        let job_id = job_id_in(&started.to_string()).expect("monitors/start names no job id");
        println!(
            "OBS {} the host started {job_id} for the session at +{} ms: {}",
            self.row,
            self.now(),
            clip(&started.to_string())
        );
        job_id
    }

    /// The host job's end: when its marker file appeared, and the phase of
    /// the durable record by the server's own read once it is terminal.
    async fn host_job_end(&mut self, job_id: &str, finished: &Path) -> (Option<u128>, String) {
        let finished_at = self.wait_for_file(finished, JOB_END_BOUND).await;
        let deadline = Instant::now() + JOB_END_BOUND;
        loop {
            let job = self.host.ok("jobs/get", json!({ "job_id": job_id })).await;
            let phase = job["job"]["phase"].as_str().unwrap_or_default().to_owned();
            if matches!(phase.as_str(), "succeeded" | "failed" | "cancelled")
                || Instant::now() >= deadline
            {
                println!(
                    "OBS {} the host's job at +{} ms: {}",
                    self.row,
                    self.now(),
                    clip(&job.to_string())
                );
                return (finished_at, phase);
            }
            sleep(SAMPLE).await;
        }
    }

    /// The agent's own held job starts in the session/create turn; the
    /// session and the job id of the start answer.
    async fn start_own_held_job(&mut self, call_id: &str, release: &Path) -> (String, String) {
        self.start_own_job(
            call_id,
            json!({ "command": held_job(release, RESULT_TOKEN), "background": true }),
        )
        .await
    }

    /// The agent's own background job starts in the session/create turn by
    /// a `shell` call with `args`; the session and the job id of the start
    /// answer.
    async fn start_own_job(&mut self, call_id: &str, args: Value) -> (String, String) {
        self.stand_in.push(call_id, "shell", args);
        let session = self.create_session(START_PROMPT).await;
        let start_answer = self
            .stand_in
            .answer(call_id)
            .expect("the start call was not answered");
        let job_id = job_id_in(&start_answer).expect("the start call's answer names no job id");
        println!(
            "OBS {} the agent's own shell call {call_id} started {job_id}: {}",
            self.row,
            clip(&start_answer)
        );
        (session, job_id)
    }

    /// Releases the agent's own held job and watches two quiet windows
    /// without sending the server anything.
    async fn release_and_watch(&mut self, session: &str, release: &Path) -> OwnJobEnd {
        let name = self.row;
        self.host.drain();
        let since = self.host.notifications.len();
        let first_request = self.stand_in.chat_requests();
        let calls_before = self.host.calls;
        let released_at = self.now();
        std::fs::write(release, b"go").expect("release the job");
        let woke = self.model_request_after(first_request, JOB_END_BOUND).await;
        sleep(QUIET_WINDOW).await;
        self.host.drain();
        let events = self.host.session_events(session, since);
        let new_requests = self.stand_in.chat_requests() - first_request;
        self.host.print_events(session, since);
        self.print_stderr_tail();
        sleep(QUIET_WINDOW).await;
        self.host.drain();
        let later_events = self.host.session_events(session, since);
        let end = OwnJobEnd {
            woke,
            calls_made: self.host.calls - calls_before,
            first_request,
            new_requests,
            later_requests: self.stand_in.chat_requests() - first_request,
            runs_started: named(&events, "run_started"),
            runs_completed: named(&events, "run_completed"),
            later_runs_started: named(&later_events, "run_started"),
            first_messages: self
                .stand_in
                .request(first_request)
                .map(|(_, body)| messages_of(&body).to_vec())
                .unwrap_or_default(),
        };
        println!(
            "OBS {name} after the release (+{released_at} ms): woke={}; new model requests {}; runs started {}, completed {}; a window later: new model requests {}, runs started {}; requests this client sent since the release: {}",
            end.woke,
            end.new_requests,
            end.runs_started,
            end.runs_completed,
            end.later_requests,
            end.later_runs_started,
            end.calls_made
        );
        println!(
            "OBS {name} the new part of the first new model request: {}",
            clip(&Value::Array(new_part(&end.first_messages).to_vec()).to_string())
        );
        println!(
            "OBS {name} the stand-in's acts: {:?}",
            self.stand_in.acted()
        );
        end
    }

    /// The end of the agent's own job started exactly one run, with no
    /// request from the row, whose first model request carries the job's
    /// record, and the stand-in's call built from it reached the result.
    fn expect_one_run_with_the_record(&self, end: &OwnJobEnd, job_id: &str) {
        assert!(end.woke, "the job's end started no model request");
        assert_eq!(
            end.calls_made, 0,
            "the row itself sent the server a request"
        );
        assert_eq!(end.runs_started, 1, "the end did not start exactly one run");
        assert_eq!(end.runs_completed, 1, "the new run did not complete");
        assert_eq!(
            end.later_runs_started, 1,
            "a further run started after the first quiet window"
        );
        assert_eq!(
            end.later_requests, end.new_requests,
            "the model was asked again after the first quiet window"
        );
        // The new part is runtime notices only. On this wire a notice is a
        // user-role message, and a monitor's notification a system-role
        // one; each names the job it is about. A message a person typed
        // would name none (the committed history is read for that too).
        let first_new = new_part(&end.first_messages);
        let new_texts: Vec<String> = first_new
            .iter()
            .filter(|message| message["role"] == "user" || message["role"] == "system")
            .map(|message| text_of(&message["content"]))
            .collect();
        assert!(
            !first_new.is_empty() && new_texts.len() == first_new.len(),
            "the new part of the run's first request holds a message that is not a notice"
        );
        assert!(
            new_texts.iter().all(|text| job_id_in(text).is_some()),
            "a message newer than the agent's last answer names no job"
        );
        let finished = format!("job {job_id} finished (completed)");
        let records: Vec<&String> = new_texts
            .iter()
            .filter(|text| text.contains(&finished))
            .collect();
        assert_eq!(
            records.len(),
            1,
            "the run's first request does not hold exactly one record that says the job completed"
        );
        assert!(
            records[0].contains(RESULT_TOKEN),
            "the record does not carry the job's result: {}",
            records[0]
        );
        // The end is told once: no other message of the request's new part
        // is about the job (another job's notice may ride in it).
        assert_eq!(
            new_texts
                .iter()
                .filter(|text| text.contains(job_id))
                .count(),
            1,
            "the run's first request tells the job's end in a second message beside the record"
        );
        let acts: Vec<Acted> = self
            .stand_in
            .acted()
            .into_iter()
            .filter(|act| act.job_id == job_id)
            .collect();
        assert_eq!(
            acts.len(),
            1,
            "the stand-in did not act exactly once on the job"
        );
        assert_eq!(
            acts[0].request, end.first_request,
            "the stand-in acted on the job in another request than the run's first"
        );
        let status_answer = self
            .stand_in
            .answer(&acts[0].call_id)
            .expect("the call built from the record was not answered");
        println!(
            "OBS {} the answer to the call built from the record: {}",
            self.row,
            clip(&status_answer)
        );
        assert!(
            status_answer.contains(RESULT_TOKEN),
            "the agent's next action did not reach the job's result"
        );
    }

    /// The server's own reads after the run: the session is idle and its
    /// committed history holds the job's record as one persisted block that
    /// says completed and carries the result. The history.
    async fn expect_committed_record(&mut self, session: &str, job_id: &str) -> Vec<Value> {
        let active_after = self.host.is_active(session).await;
        let history = self.host.history(session).await;
        let blocks = job_record_blocks(&history, job_id);
        println!(
            "OBS {} after the run: session/read says is_active={active_after:?}; session/history holds {} messages; job blocks naming {job_id}: {}; user messages: {:?}",
            self.row,
            history.len(),
            clip(&Value::Array(blocks.clone()).to_string()),
            history_user_texts(&history)
        );
        assert_eq!(active_after, Some(false), "the session is not idle again");
        assert_eq!(
            blocks.len(),
            1,
            "the committed history holds a second block for the job beside its record"
        );
        let persisted: Vec<&Value> = blocks
            .iter()
            .filter(|block| block["persisted"] == true)
            .collect();
        assert_eq!(
            persisted.len(),
            1,
            "the committed history does not hold exactly one durable job record"
        );
        assert_eq!(persisted[0]["status"], "completed");
        assert!(
            persisted[0]["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains(RESULT_TOKEN)),
            "the committed record does not carry the job's result"
        );
        history
    }

    /// The agent's own job ends while the agent is idle, its job-end turn
    /// starts, and the server is killed with SIGKILL while that turn is in
    /// flight, after `rounds` of its tool rounds were committed: the
    /// stand-in answers that many of the turn's model requests (each with
    /// the call it builds from the job's record) and leaves the next one
    /// unanswered. The server is then started again on the same
    /// directories. The session and the job.
    async fn kill_in_the_job_end_turn(&mut self, scene: &str, rounds: usize) -> (String, String) {
        let name = self.row;
        let release = self.roots.temp.path().join("RELEASE");
        let (session, job_id) = self.start_own_held_job("own_start", &release).await;
        let active_before = self.host.is_active(&session).await;
        assert_eq!(active_before, Some(false), "the agent was not idle");

        let first_request = self.stand_in.chat_requests();
        let held_request = first_request + rounds;
        self.stand_in.hold_from(held_request);
        std::fs::write(&release, b"go").expect("release the job");
        let reached = self.model_request_after(held_request, JOB_END_BOUND).await;
        assert!(
            reached,
            "the job-end turn did not reach its model request {} within {JOB_END_BOUND:?}",
            rounds + 1
        );
        let acted = self.stand_in.acted();
        println!(
            "OBS {name} the job-end turn is in flight at +{} ms: model requests since the release {}, the last one unanswered; the stand-in's acts: {acted:?}",
            self.now(),
            self.stand_in.chat_requests() - first_request
        );
        let held_messages = self
            .stand_in
            .request(held_request)
            .map(|(_, body)| messages_of(&body).to_vec())
            .unwrap_or_default();
        if rounds == 0 {
            assert!(
                acted.is_empty(),
                "the stand-in answered a request of the job-end turn"
            );
            assert!(
                user_role_texts(new_part(&held_messages))
                    .iter()
                    .any(|text| job_id_in(text).as_deref() == Some(job_id.as_str())),
                "the unanswered request is not the job-end turn's first: its new part does not name the job"
            );
        } else {
            // A tool round of the turn ran: the unanswered request carries
            // the answer to the call the stand-in built from the job's
            // record. The round is committed before the next model request.
            assert_eq!(acted.len(), rounds, "one act per committed round");
            assert_eq!(acted[0].job_id, job_id);
            assert!(
                held_messages.iter().any(|message| {
                    message["role"] == "tool" && message["tool_call_id"] == acted[0].call_id
                }),
                "the unanswered request does not carry the committed round's tool answer"
            );
        }

        self.host.kill().await;
        // What the killed server sent on the session's channel is read to
        // the end of its output (the reader's channel closes there), not
        // for a while: a count of a part of it could miss its one event.
        let read_to_the_end = self.host.drain_to_the_end(STREAM_END_BOUND).await;
        self.job_end_events_of_the_killed_server =
            named(&self.host.session_events(&session, 0), JOB_END_EVENT);
        println!(
            "OBS {name} the killed server sent {} {JOB_END_EVENT} events for the session; its output was read to its end: {read_to_the_end}",
            self.job_end_events_of_the_killed_server
        );
        assert!(
            read_to_the_end,
            "the killed server's output did not end within the bound: its events cannot be counted"
        );
        self.print_stderr_tail();
        if let Some(keep) = std::env::var_os(KEEP_KILLED_STATE_ENV) {
            let kept = PathBuf::from(keep).join(scene);
            copy_tree(self.roots.temp.path(), &kept.join("directories"));
            let facts = json!({
                "scene": scene,
                "realm": REALM,
                "session_id": session,
                "job_id": job_id,
                "model": MODEL,
                "model_server": format!("http://127.0.0.1:{}/v1", self.stand_in.port),
                "state_root": "directories/realms",
                "context_root": "directories/project",
                "user_config_root": "directories/home",
                "committed_rounds_of_the_job_end_turn": rounds,
            });
            std::fs::write(kept.join("FACTS.json"), format!("{facts:#}\n"))
                .expect("write the kept state's facts");
            println!(
                "OBS {name} the killed server's directories are kept at {}",
                kept.display()
            );
        }

        let _ = std::fs::rename(
            self.roots.stderr_path(),
            self.roots.temp.path().join("rkat-rpc.killed.stderr"),
        );
        self.stand_in.answer_again();
        self.first_request_after_the_restart = self.stand_in.chat_requests();
        self.host = RpcHost::spawn(name, self.started, &rkat_rpc_binary(), &self.roots);
        (session, job_id)
    }

    /// The ordinary job-end notices the model was sent since the server was
    /// started again: the user-role texts of each model request's new part
    /// that begin as such a notice does.
    fn notices_since_the_restart(&self) -> Vec<String> {
        (self.first_request_after_the_restart..self.stand_in.chat_requests())
            .filter_map(|index| self.stand_in.request(index))
            .flat_map(|(_, body)| user_role_texts(new_part(messages_of(&body))))
            .filter(|text| text.contains(JOB_END_NOTICE_START))
            .collect()
    }

    /// The end's telling and its event, on top of the row's own turn after
    /// the kill. The client runs two more turns on the server that was
    /// started again: one the stand-in answers with a `shell_job_status`
    /// call for the job (the first use of the session's shell there, which
    /// is where that server reads the session's jobs), and a plain one.
    /// With `kept_record` the killed turn had committed a round, so the
    /// transcript holds the end's durable record: the end is told by that
    /// record alone and the model is sent no notice beside it. Without it
    /// nothing of the killed turn was committed and no completed turn took
    /// the end: the model is sent exactly one notice, in all three turns.
    /// In both, the two servers together sent the session's channel one
    /// job-end event. Each server's events are counted from its output
    /// read to its end, so this ends the server that was started again;
    /// every expectation is judged before the row fails, so one run names
    /// each that does not hold.
    async fn expect_the_end_told_once_with_one_event(
        &mut self,
        session: &str,
        job_id: &str,
        kept_record: bool,
    ) {
        let name = self.row;
        self.stand_in.push(
            "after_kill_status",
            "shell_job_status",
            json!({ "job_id": job_id }),
        );
        let shell_turn = self
            .host
            .ok(
                "turn/start",
                json!({ "session_id": session, "prompt": AFTER_KILL_SHELL_PROMPT }),
            )
            .await;
        let status_answer = self.stand_in.answer("after_kill_status");
        let last_turn = self
            .host
            .ok(
                "turn/start",
                json!({ "session_id": session, "prompt": AFTER_KILL_LAST_PROMPT }),
            )
            .await;
        sleep(QUIET_WINDOW).await;
        let notices = self.notices_since_the_restart();
        let history = self.host.history(session).await;
        let records = job_record_blocks(&history, job_id);
        self.host.kill().await;
        let read_to_the_end = self.host.drain_to_the_end(STREAM_END_BOUND).await;
        let events_after = named(&self.host.session_events(session, 0), JOB_END_EVENT);
        println!(
            "OBS {name} after the restart: the turn that uses the shell returned {:?}, its status answer {:?}; the last turn returned {:?}; notices the model was sent since the restart: {:?}; blocks of the committed history that name {job_id}: {}; {JOB_END_EVENT} events: the killed server {}, the server started again {events_after} (its output read to its end: {read_to_the_end})",
            shell_turn["text"],
            status_answer.as_deref().map(clip),
            last_turn["text"],
            notices.iter().map(|text| clip(text)).collect::<Vec<_>>(),
            clip(&Value::Array(records.clone()).to_string()),
            self.job_end_events_of_the_killed_server
        );
        let mut not_held: Vec<String> = Vec::new();
        if shell_turn["text"] != "ok" {
            not_held.push("the turn that uses the shell did not complete".to_string());
        }
        if status_answer.is_none() {
            not_held.push(
                "the status call of the turn that uses the shell was not answered".to_string(),
            );
        }
        if last_turn["text"] != "ok" {
            not_held.push("the last turn did not complete".to_string());
        }
        if kept_record {
            if records.len() != 1 {
                not_held.push(format!(
                    "the committed history does not hold the end's record exactly once: {}",
                    records.len()
                ));
            }
            if !notices.is_empty() {
                not_held.push(format!(
                    "the end was told by a notice beside the record the transcript kept: {} notices",
                    notices.len()
                ));
            }
        } else if notices.len() != 1 {
            not_held.push(format!(
                "an end no completed turn took was not told by exactly one notice after the restart: {} notices",
                notices.len()
            ));
        }
        if !read_to_the_end {
            not_held.push(
                "the output of the server that was started again did not end within the bound: its events cannot be counted"
                    .to_string(),
            );
        }
        let events = self.job_end_events_of_the_killed_server + events_after;
        if events != 1 {
            not_held.push(format!(
                "the two servers together did not send exactly one {JOB_END_EVENT} event for the end: the killed server {}, the server started again {events_after}",
                self.job_end_events_of_the_killed_server
            ));
        }
        assert!(
            not_held.is_empty(),
            "{name}: {} of the row's expectations do not hold: {not_held:#?}",
            not_held.len()
        );
    }

    /// The server that was started again serves the session: a client's
    /// turn on it completes, its first model request carries the client's
    /// prompt, and nothing runs after it. Before the turn the row sends the
    /// new server nothing, so a run that started by itself would show as a
    /// model request the client's prompt is not in.
    async fn expect_the_session_serves_after_the_kill(&mut self, session: &str, job_id: &str) {
        let name = self.row;
        let requests_before = self.stand_in.chat_requests();
        let turn = self
            .host
            .ok(
                "turn/start",
                json!({ "session_id": session, "prompt": AFTER_KILL_PROMPT }),
            )
            .await;
        let requests_at_return = self.stand_in.chat_requests();
        println!(
            "OBS {name} the client's turn after the restart returned at +{} ms: text {:?}; model requests of the new server {}",
            self.now(),
            turn["text"],
            requests_at_return - requests_before
        );
        assert_eq!(
            turn["text"], "ok",
            "the client's turn after the restart did not complete"
        );
        let first_messages = self
            .stand_in
            .request(requests_before)
            .map(|(_, body)| messages_of(&body).to_vec())
            .unwrap_or_default();
        println!(
            "OBS {name} the new part of the new server's first model request: {}",
            clip(&Value::Array(new_part(&first_messages).to_vec()).to_string())
        );
        assert!(
            user_role_texts(new_part(&first_messages))
                .iter()
                .any(|text| text.contains(AFTER_KILL_PROMPT)),
            "the new server's first model request is not the client's turn: a run started by itself after the restart"
        );

        sleep(QUIET_WINDOW).await;
        self.host.drain();
        self.host.print_events(session, 0);
        self.print_stderr_tail();
        assert_eq!(
            self.stand_in.chat_requests(),
            requests_at_return,
            "a model request followed the client's turn: something ran after it"
        );
        let active_after = self.host.is_active(session).await;
        let history = self.host.history(session).await;
        println!(
            "OBS {name} after the client's turn: is_active={active_after:?}; session/history holds {} messages; job blocks naming {job_id}: {}; user messages: {:?}",
            history.len(),
            clip(&Value::Array(job_record_blocks(&history, job_id)).to_string()),
            history_user_texts(&history)
        );
        assert_eq!(active_after, Some(false), "the session is not idle again");
        assert_eq!(
            history_user_texts(&history),
            [START_PROMPT, AFTER_KILL_PROMPT],
            "the committed history holds a user message other than the two prompts"
        );
    }

    /// Whether the server that was started again says, in its own log, that
    /// it repaired an interrupted run's tail. The killed server's log was
    /// moved aside, so the file read here is the new server's alone.
    fn restarted_server_logs_a_repaired_tail(&self) -> bool {
        std::fs::read_to_string(self.roots.stderr_path())
            .unwrap_or_default()
            .contains(REPAIRED_TAIL_LOG_WORD)
    }

    /// The end of what the server wrote to its standard error.
    fn print_stderr_tail(&self) {
        let text = std::fs::read_to_string(self.roots.stderr_path()).unwrap_or_default();
        let tail: String = {
            let chars: Vec<char> = text.chars().collect();
            let from = chars.len().saturating_sub(SERVER_LOG_CHARS);
            chars[from..].iter().collect()
        };
        println!(
            "OBS {} server standard error ({} bytes), its end: {tail:?}",
            self.row,
            text.len()
        );
    }
}

/// What the end of the agent's own job did, read after two quiet windows
/// in which the row sent the server nothing.
struct OwnJobEnd {
    /// Whether a model request followed the release within the bound.
    woke: bool,
    /// How many requests the row sent the server since the release.
    calls_made: usize,
    /// The index of the first model request after the release.
    first_request: usize,
    new_requests: usize,
    later_requests: usize,
    runs_started: usize,
    runs_completed: usize,
    later_runs_started: usize,
    /// The messages of the first model request after the release.
    first_messages: Vec<Value>,
}

fn named(events: &[(u128, String)], name: &str) -> usize {
    events.iter().filter(|(_, event)| event == name).count()
}

/// A job that waits for `release` to exist, then prints `token`.
fn held_job(release: &Path, token: &str) -> String {
    format!(
        "while [ ! -f '{}' ]; do sleep 0.05; done; printf {token}",
        release.display()
    )
}

/// The blocks of the background-job notices of a committed history that
/// name `job_id`, each with its notice's `kind`.
fn job_record_blocks(history: &[Value], job_id: &str) -> Vec<Value> {
    history
        .iter()
        .filter(|message| message["role"] == "system_notice")
        .flat_map(|message| {
            message["blocks"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
        })
        .filter(|block| block["job_id"] == job_id)
        .collect()
}

/// The texts of the committed user messages of a history.
fn history_user_texts(history: &[Value]) -> Vec<String> {
    history
        .iter()
        .filter(|message| message["role"] == "user")
        .map(|message| text_of(&message["content"]))
        .collect()
}

/// The words of the host's notice that recovery terminated a process which
/// was still running; for a background job the notice names the job.
const RECOVERY_KILLED_WORDS: &str = "was still running and was terminated by recovery";

/// How many times the user-role messages of `messages` hold `words`. On this
/// wire a runtime notice is a user-role message.
fn times_told(messages: &[Value], words: &str) -> usize {
    user_role_texts(messages)
        .iter()
        .map(|text| text.matches(words).count())
        .sum()
}

/// How many times `messages` tell a job that was lost when its host was
/// killed, in either wording: the job's own report of a lost worker, and
/// the host's notice that recovery terminated the job's process.
fn lost_job_tellings(messages: &[Value]) -> usize {
    times_told(messages, LOST_WORKER_WORDS) + times_told(messages, RECOVERY_KILLED_WORDS)
}

/// The agent's own background job ends while the agent is idle: the stock
/// server starts exactly one run, with no request from the client, whose
/// first model request carries the job's record.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_an_agents_background_job_end_wakes_it_into_a_turn_that_carries_the_result()
 {
    let mut row = Row::open("P1").await;
    let name = row.row;
    let release = row.roots.temp.path().join("RELEASE");

    // The start turn: the agent's own `shell` call starts the job, held
    // until the row writes the release file; the turn then ends.
    row.stand_in.push(
        "p1_start",
        "shell",
        json!({ "command": held_job(&release, RESULT_TOKEN), "background": true }),
    );
    let session = row.create_session(START_PROMPT).await;
    let (_, first_request) = row.stand_in.request(0).expect("the start turn's request");
    let offered = offered_tools(&first_request);
    println!("OBS {name} tools offered to the start turn: {offered:?}");
    assert!(
        offered.iter().any(|tool| tool == "shell")
            && offered.iter().any(|tool| tool == "shell_job_status"),
        "the session was not offered the shell tools: {offered:?}"
    );
    let start_answer = row
        .stand_in
        .answer("p1_start")
        .expect("the start call was not answered");
    let job_id = job_id_in(&start_answer).expect("the start call's answer names no job id");
    println!(
        "OBS {name} the agent's own shell call p1_start started {job_id}: {}",
        clip(&start_answer)
    );
    let start_events = row.host.session_events(&session, 0);
    println!(
        "OBS {name} the start turn: runs started {}, completed {}",
        named(&start_events, "run_started"),
        named(&start_events, "run_completed")
    );

    // Idle, by reads that are not the stand-in's: the create call returned
    // with the start turn over, the server says no turn runs, and for a
    // window with the job still held nothing is sent to the model's port.
    let active_before = row.host.is_active(&session).await;
    let requests_idle = row.stand_in.requests();
    let chat_idle = row.stand_in.chat_requests();
    sleep(HELD_WINDOW).await;
    row.host.drain();
    let since = row.host.notifications.len();
    let requests_while_held = row.stand_in.requests() - requests_idle;
    println!(
        "OBS {name} before the release: session/read says is_active={active_before:?}; requests to the model's port in {} ms with the job held: {requests_while_held}; model requests so far {chat_idle}",
        HELD_WINDOW.as_millis()
    );
    assert_eq!(active_before, Some(false), "the agent was not idle");
    assert_eq!(requests_while_held, 0, "the idle agent asked the model");

    // The job's own end is the only thing that happens from here on: the
    // row sends the server nothing until both quiet windows are over.
    let calls_before = row.host.calls;
    let released_at = row.now();
    std::fs::write(&release, b"go").expect("release the job");
    let woke = row.model_request_after(chat_idle, JOB_END_BOUND).await;
    sleep(QUIET_WINDOW).await;
    row.host.drain();
    let events = row.host.session_events(&session, since);
    let new_requests = row.stand_in.chat_requests() - chat_idle;
    let runs_started = named(&events, "run_started");
    let runs_completed = named(&events, "run_completed");
    row.host.print_events(&session, since);
    row.print_stderr_tail();

    // A second read, a window later: nothing further started.
    sleep(QUIET_WINDOW).await;
    row.host.drain();
    let later_events = row.host.session_events(&session, since);
    let later_requests = row.stand_in.chat_requests() - chat_idle;
    let calls_made = row.host.calls - calls_before;
    println!(
        "OBS {name} after the release (+{released_at} ms): woke={woke}; new model requests {new_requests}; runs started {runs_started}, completed {runs_completed}; a window later: new model requests {later_requests}, runs started {}; requests this client sent since the release: {calls_made}; other requests to the model's port: {:?}",
        named(&later_events, "run_started"),
        row.stand_in.other_requests()
    );

    let (first_at, first) = row.stand_in.request(chat_idle).unwrap_or((0, Value::Null));
    let first_messages = messages_of(&first);
    let first_new = new_part(first_messages);
    let acted = row.stand_in.acted();
    println!(
        "OBS {name} the first new model request arrived at +{first_at} ms with {} messages; its new part: {}",
        first_messages.len(),
        clip(&Value::Array(first_new.to_vec()).to_string())
    );
    println!(
        "OBS {name} user-role texts in that request: {:?}",
        user_role_texts(first_messages)
            .iter()
            .map(|text| clip(text))
            .collect::<Vec<_>>()
    );
    println!("OBS {name} the stand-in's acts: {acted:?}");

    assert!(woke, "the job's end started no model request");
    assert_eq!(calls_made, 0, "the row itself sent the server a request");
    assert_eq!(runs_started, 1, "the end did not start exactly one run");
    assert_eq!(runs_completed, 1, "the new run did not complete");
    assert_eq!(
        named(&later_events, "run_started"),
        1,
        "a further run started after the first quiet window"
    );
    assert_eq!(
        later_requests, new_requests,
        "the model was asked again after the first quiet window"
    );

    // The request that carried the record. Its new part is one message, a
    // runtime notice (a user-role message on this wire): the job's record,
    // which names the job of the start answer, says the status and carries
    // the result. The end is told once: no ordinary completion notice of
    // the same job rides beside the record. No other user-role message is
    // newer than the agent's last answer, and the only one before it is the
    // start prompt.
    let new_texts = user_role_texts(first_new);
    assert_eq!(
        first_new.len(),
        1,
        "the new part of the run's first request is not exactly one message, the record"
    );
    assert_eq!(
        new_texts.len(),
        1,
        "the new part of the run's first request holds a message that is not a notice"
    );
    assert!(
        new_texts
            .iter()
            .all(|text| job_id_in(text).as_deref() == Some(job_id.as_str())),
        "a message newer than the agent's last answer is not about the job of the start answer"
    );
    let finished = format!("job {job_id} finished (completed)");
    let records: Vec<&String> = new_texts
        .iter()
        .filter(|text| text.contains(&finished))
        .collect();
    assert_eq!(
        records.len(),
        1,
        "the run's first request does not hold exactly one record that says the job completed"
    );
    assert!(
        records[0].contains(RESULT_TOKEN),
        "the record does not carry the job's result: {}",
        records[0]
    );
    let user_role = user_role_texts(first_messages);
    assert_eq!(
        user_role.len(),
        1 + new_texts.len(),
        "the request holds user-role messages other than the start prompt and the job's notices"
    );
    assert_eq!(user_role[0], START_PROMPT);

    // The stand-in acted once, on that request, and its call reached the
    // job's result.
    assert_eq!(acted.len(), 1, "the stand-in did not act exactly once");
    assert_eq!(acted[0].request, chat_idle);
    assert_eq!(acted[0].job_id, job_id);
    let status_answer = row
        .stand_in
        .answer(&acted[0].call_id)
        .expect("the call built from the record was not answered");
    println!(
        "OBS {name} the answer to the call built from the record: {}",
        clip(&status_answer)
    );
    assert!(
        status_answer.contains(RESULT_TOKEN),
        "the agent's next action did not reach the job's result"
    );
    assert_eq!(
        new_requests, 2,
        "the new run made other requests than the record's and the call's answer"
    );

    // The server's own reads, after the windows: the session is idle again,
    // and its committed history holds the record as a typed, persisted job
    // block and one user message, the start prompt.
    let active_after = row.host.is_active(&session).await;
    let history = row.host.history(&session).await;
    let blocks = job_record_blocks(&history, &job_id);
    let users = history_user_texts(&history);
    println!(
        "OBS {name} after the run: session/read says is_active={active_after:?}; session/history holds {} messages; job blocks naming {job_id}: {}; user messages: {users:?}",
        history.len(),
        clip(&Value::Array(blocks.clone()).to_string())
    );
    assert_eq!(active_after, Some(false), "the session is not idle again");
    assert_eq!(
        blocks.len(),
        1,
        "the committed history holds a second block for the job beside its record"
    );
    let persisted: Vec<&Value> = blocks
        .iter()
        .filter(|block| block["persisted"] == true)
        .collect();
    assert_eq!(
        persisted.len(),
        1,
        "the committed history does not hold exactly one durable job record"
    );
    assert_eq!(persisted[0]["status"], "completed");
    assert!(
        persisted[0]["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains(RESULT_TOKEN)),
        "the committed record does not carry the job's result"
    );
    assert_eq!(
        users,
        [START_PROMPT],
        "the committed history holds a user message other than the start prompt"
    );

    row.host.shutdown().await;
}

/// The negative twin: a job the host starts on the session ends, and no
/// run starts.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_job_the_host_started_starts_no_run_when_it_ends() {
    let mut row = Row::open("P2").await;
    let name = row.row;
    let finished = row.roots.temp.path().join("FINISHED");

    let session = row.create_session("say ok").await;
    let active_before = row.host.is_active(&session).await;
    assert_eq!(active_before, Some(false), "the agent was not idle");
    row.host.drain();
    let since = row.host.notifications.len();
    let requests_idle = row.stand_in.requests();

    // The host's own route on this server: `monitors/start` starts a
    // detached shell job on the session's own operation registry, by the
    // host and not by the session's tool call. Its delivery is the record
    // only, so nothing but the job's end could ask for a run.
    let job_id = row
        .start_host_job(
            &session,
            "p2-host-start",
            json!({ "kind": "record" }),
            &finished,
        )
        .await;

    // The job's end, by its own marker file and then by the server's read
    // of the durable record.
    let (finished_at, terminal) = row.host_job_end(&job_id, &finished).await;

    // A window after the durable end, with no request from the row.
    sleep(QUIET_WINDOW).await;
    row.host.drain();
    let events = row.host.session_events(&session, since);
    let unasked = row.stand_in.requests() - requests_idle;
    row.host.print_events(&session, since);
    row.print_stderr_tail();
    let active_after = row.host.is_active(&session).await;
    println!(
        "OBS {name} the host's job: marker file at {finished_at:?} ms; durable phase {terminal:?}; runs started {}; requests to the model's port {unasked}; session/read says is_active={active_after:?}",
        named(&events, "run_started")
    );

    assert!(
        finished_at.is_some(),
        "the host's job did not run to its end"
    );
    assert_eq!(terminal, "succeeded", "the host's job did not end");
    assert_eq!(
        named(&events, "run_started"),
        0,
        "the host's job started a run"
    );
    assert_eq!(unasked, 0, "the host's job asked the model");
    assert_eq!(active_after, Some(false), "the session is not idle");

    row.host.shutdown().await;
}

/// A host monitor of `delivery` ends on the session while the agent's own
/// background job is still held. The registration keeps serving: the own
/// job's end, later, starts exactly one run with its record. With
/// `monitor_asks_nothing` the monitor's end itself must start no run and
/// ask the model nothing (delivery `record`); for the other deliveries the
/// monitor's declared delivery governs what its signals start, and the row
/// prints it.
async fn a_host_monitor_end_leaves_the_own_job_end_its_turn(
    row_name: &'static str,
    delivery: Value,
    monitor_asks_nothing: bool,
) {
    let mut row = Row::open(row_name).await;
    let name = row.row;
    let release = row.roots.temp.path().join("RELEASE");
    let finished = row.roots.temp.path().join("FINISHED");

    let (session, job_id) = row.start_own_held_job("own_start", &release).await;
    row.host.drain();
    let since = row.host.notifications.len();
    let chat_idle = row.stand_in.chat_requests();

    // The host's monitor starts and ends while the agent's own job is held.
    let monitor_id = row
        .start_host_job(&session, "host-monitor", delivery, &finished)
        .await;
    let (finished_at, terminal) = row.host_job_end(&monitor_id, &finished).await;
    sleep(QUIET_WINDOW).await;
    row.host.drain();
    let monitor_events = row.host.session_events(&session, since);
    let monitor_runs = named(&monitor_events, "run_started");
    let monitor_requests = row.stand_in.chat_requests() - chat_idle;
    row.host.print_events(&session, since);
    let active_between = row.host.is_active(&session).await;
    println!(
        "OBS {name} the host's monitor {monitor_id}: marker file at {finished_at:?} ms; durable phase {terminal:?}; a window later: runs started {monitor_runs}, model requests {monitor_requests}; session/read says is_active={active_between:?}"
    );
    assert!(
        finished_at.is_some(),
        "the host's monitor did not run to its end"
    );
    assert_eq!(terminal, "succeeded", "the host's monitor did not end");
    assert_eq!(active_between, Some(false), "the agent was not idle");
    if monitor_asks_nothing {
        assert_eq!(monitor_runs, 0, "the host's monitor started a run");
        assert_eq!(monitor_requests, 0, "the host's monitor asked the model");
    }

    // The agent's own job ends now, with nothing else happening.
    let end = row.release_and_watch(&session, &release).await;
    row.expect_one_run_with_the_record(&end, &job_id);
    let history = row.expect_committed_record(&session, &job_id).await;
    assert_eq!(
        history_user_texts(&history),
        [START_PROMPT],
        "the committed history holds a user message other than the start prompt"
    );

    row.host.shutdown().await;
}

/// A host monitor whose delivery is the record only ends first: it starts
/// no run, and the agent's own job end still gets its turn.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_host_monitor_end_leaves_the_agents_own_job_end_its_turn_delivery_record()
 {
    a_host_monitor_end_leaves_the_own_job_end_its_turn("P3", json!({ "kind": "record" }), true)
        .await;
}

/// The same with a monitor whose delivery is a notification.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_host_monitor_end_leaves_the_agents_own_job_end_its_turn_delivery_notification()
 {
    a_host_monitor_end_leaves_the_own_job_end_its_turn(
        "P5",
        json!({ "kind": "notification" }),
        false,
    )
    .await;
}

/// The same with a monitor whose delivery is a queued event.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_host_monitor_end_leaves_the_agents_own_job_end_its_turn_delivery_event()
 {
    a_host_monitor_end_leaves_the_own_job_end_its_turn(
        "P6",
        json!({ "kind": "event", "handling_mode": "queue" }),
        false,
    )
    .await;
}

/// A plain client turn runs while the agent's own job is held: the own
/// job's end, later, still starts exactly one run with its record.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_client_turn_leaves_the_agents_own_job_end_its_turn() {
    let mut row = Row::open("P4").await;
    let name = row.row;
    let release = row.roots.temp.path().join("RELEASE");

    let (session, job_id) = row.start_own_held_job("own_start", &release).await;
    let turn = row
        .host
        .ok(
            "turn/start",
            json!({ "session_id": session, "prompt": "say ok" }),
        )
        .await;
    println!(
        "OBS {name} the client's turn returned at +{} ms: text {:?}; model requests so far {}",
        row.now(),
        turn["text"],
        row.stand_in.chat_requests()
    );
    assert_eq!(turn["text"], "ok", "the client's turn did not complete");
    let active_between = row.host.is_active(&session).await;
    assert_eq!(active_between, Some(false), "the agent was not idle");
    sleep(HELD_WINDOW).await;

    let end = row.release_and_watch(&session, &release).await;
    row.expect_one_run_with_the_record(&end, &job_id);
    let history = row.expect_committed_record(&session, &job_id).await;
    assert_eq!(
        history_user_texts(&history),
        [START_PROMPT, "say ok"],
        "the committed history holds a user message other than the two prompts"
    );

    row.host.shutdown().await;
}

/// The server is killed while the job-end turn is in flight and has
/// committed nothing: its first model request is unanswered. Started again
/// on the same directories, the server serves the session: the client's
/// next turn completes and no run starts by itself. That one wake is lost
/// with the kill. The new server's log names no repaired tail: there was
/// none to repair.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_server_killed_in_a_job_end_turn_before_a_committed_round_serves_the_session_again()
 {
    let mut row = Row::open("K1").await;
    let (session, job_id) = row
        .kill_in_the_job_end_turn("killed-before-a-committed-round", 0)
        .await;
    row.expect_the_session_serves_after_the_kill(&session, &job_id)
        .await;
    assert!(
        !row.restarted_server_logs_a_repaired_tail(),
        "the new server repaired a tail though the killed turn had committed no round"
    );
    row.expect_the_end_told_once_with_one_event(&session, &job_id, false)
        .await;
    row.host.shutdown().await;
}

/// The server is killed while the job-end turn is in flight after one
/// tool round. That the round was committed is inferred, not read from the
/// store: the request the kill leaves unanswered is the turn's second, and
/// it carries the round's tool answer. The store then holds the run's tail,
/// whose cursor names the turn's input, an input recovery does not keep.
/// Started again on the same directories, the server serves the session:
/// the turn is not continued, the client's next turn completes and no run
/// starts by itself. One fact of the product is read for the tail: the new
/// server's own log names the repair of an interrupted run's tail, which
/// it does only where a committed tail stood.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_server_killed_in_a_job_end_turn_after_a_committed_round_serves_the_session_again()
 {
    let mut row = Row::open("K2").await;
    let (session, job_id) = row
        .kill_in_the_job_end_turn("killed-after-a-committed-round", 1)
        .await;
    row.expect_the_session_serves_after_the_kill(&session, &job_id)
        .await;
    assert!(
        row.restarted_server_logs_a_repaired_tail(),
        "the new server's log names no repaired tail: the killed turn's round was not a committed one"
    );
    row.expect_the_end_told_once_with_one_event(&session, &job_id, true)
        .await;
    row.host.shutdown().await;
}

/// The server is killed while the agent's own job is still running, and
/// started again on the same directories. That the job was running at the
/// kill rests on two facts of the row, not on a read of the job: the kill
/// comes inside the job's timeout, and the file the job waits for does not
/// exist. Nothing of the killed process renews the job's lease any more.
/// The row sends the new server nothing until the lease has ended, and in
/// that time no model request is made and the stand-in makes no shell job
/// call. The client's next turn is then the first model call of the
/// session: its first model request tells the lost job once, beside the
/// client's prompt. The one telling is the host's notice that recovery
/// terminated the job's process, which was still running; the job's own
/// report of a lost worker is not made beside it. A second client turn
/// does not tell the job again, and no run starts besides the two turns.
/// So the end is told at the session's own next model call and by no run
/// before it, and it owes no turn of its own.
///
/// What the row does not show: it does not read the job's stored state, so
/// a step of the new server that ended the job in the store before the
/// client's turn, without a model request, would pass it. Both wordings
/// are matched by their words and counted together: the recovery notice's
/// and the job's own report's; the session has this one job. Whether a
/// telling names the job's id is printed, not asserted.
///
/// In the client's first turn the stand-in reads the job by the id the
/// recovery notice names, and `shell_job_status` answers the job's record
/// as a lost worker.
///
/// The count of tellings was seen red before the recovery notice told the
/// job alone: the first request's new part then held two, the recovery
/// notice and the job's own report beside it. The build of the row's
/// disabled control (the read at a model call switched off) was stopped
/// before the row ran, so its other asserts have been seen green only.
///
/// Real: the server binary, the SIGKILL, the second start, the shell job's
/// process and its lease. A stand-in: the model. The counts are taken after
/// the server was stopped and its output read to the end.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_server_killed_while_the_agents_job_runs_reports_the_lost_job_once_at_the_next_model_call()
 {
    let mut row = Row::open("K3").await;
    let name = row.row;
    let release = row.roots.temp.path().join("RELEASE");
    let asked_at = row.now();
    let (session, job_id) = row
        .start_own_job(
            "own_start",
            json!({
                "command": held_job(&release, RESULT_TOKEN),
                "background": true,
                "timeout_secs": LOST_JOB_TIMEOUT_SECS,
            }),
        )
        .await;
    assert_eq!(
        row.host.is_active(&session).await,
        Some(false),
        "the agent was not idle"
    );
    let requests_at_kill = row.stand_in.chat_requests();
    row.host.kill().await;
    let killed_at = row.now();
    assert!(
        killed_at - asked_at < u128::from(LOST_JOB_TIMEOUT_SECS) * 1000,
        "the kill came {} ms after the start was asked: the job's timeout may have ended it first",
        killed_at - asked_at
    );
    assert!(
        !release.exists(),
        "the job was released before the kill: it was not running"
    );
    let lease_over = Duration::from_millis(u64::try_from(killed_at).expect("the row's clock"))
        + Duration::from_secs(LOST_JOB_TIMEOUT_SECS)
        + LEASE_MARGIN
        + LEASE_SLACK;
    println!(
        "OBS {name} the server was killed at +{killed_at} ms with the agent's job {job_id} running (timeout {LOST_JOB_TIMEOUT_SECS} s, asked at +{asked_at} ms); model requests so far {requests_at_kill}; its lease ends no later than +{} ms",
        lease_over.as_millis() - LEASE_SLACK.as_millis()
    );

    let _ = std::fs::rename(
        row.roots.stderr_path(),
        row.roots.temp.path().join("rkat-rpc.killed.stderr"),
    );
    row.host = RpcHost::spawn(name, row.started, &rkat_rpc_binary(), &row.roots);
    let restarted_at = row.now();

    // The new server is sent nothing until the lease has ended.
    sleep(lease_over.saturating_sub(row.started.elapsed())).await;
    row.host.drain();
    let requests_before = row.stand_in.chat_requests();
    println!(
        "OBS {name} the server started again at +{restarted_at} ms and was sent nothing until +{} ms, past the lease's end: model requests in that time {}; lines it wrote {}; the stand-in's acts {:?}",
        row.now(),
        requests_before - requests_at_kill,
        row.host.notifications.len(),
        row.stand_in.acted()
    );
    assert_eq!(
        requests_before, requests_at_kill,
        "a model request was made before the client's turn: a run started by itself after the restart or at the lease's end"
    );
    assert!(
        row.stand_in.acted().is_empty(),
        "the stand-in made a shell job call before the client's turn"
    );

    // The client's turn: the session's first model call after the restart.
    let turn_sent_at = row.now();
    let turn = row
        .host
        .ok(
            "turn/start",
            json!({ "session_id": session, "prompt": AFTER_KILL_PROMPT }),
        )
        .await;
    let requests_after_first = row.stand_in.chat_requests();
    assert_eq!(turn["text"], "ok", "the client's turn did not complete");
    assert!(
        requests_after_first > requests_before,
        "the client's turn made no model request"
    );
    let (first_at, first_body) = row
        .stand_in
        .request(requests_before)
        .expect("the client's turn's first model request");
    let first_messages = messages_of(&first_body).to_vec();
    println!(
        "OBS {name} the client's turn was sent at +{turn_sent_at} ms; its first model request arrived at +{first_at} ms; model requests of the turn {}; the new part of the first: {}",
        requests_after_first - requests_before,
        clip(&Value::Array(new_part(&first_messages).to_vec()).to_string())
    );
    assert!(
        user_role_texts(new_part(&first_messages))
            .iter()
            .any(|text| text.contains(AFTER_KILL_PROMPT)),
        "the new server's first model request is not the client's turn"
    );
    let told: Vec<usize> = (requests_before..requests_after_first)
        .filter(|index| {
            row.stand_in
                .request(*index)
                .is_some_and(|(_, body)| lost_job_tellings(new_part(messages_of(&body))) > 0)
        })
        .map(|index| index - requests_before)
        .collect();
    let first_new = new_part(&first_messages);
    let names_the_job = |words: &str| {
        user_role_texts(first_new)
            .iter()
            .any(|text| text.contains(words) && text.contains(job_id.as_str()))
    };
    println!(
        "OBS {name} the lost job is told in the new part of the turn's model requests {told:?} (0 is its first); in the first request's new part: the recovery notice's wording {} time(s), the job's own report's wording {} time(s); in the whole first request {} and {}; the job's id {job_id} is named by the recovery notice: {}, by the job's report: {}; the stand-in's acts {:?}",
        times_told(first_new, RECOVERY_KILLED_WORDS),
        times_told(first_new, LOST_WORKER_WORDS),
        times_told(&first_messages, RECOVERY_KILLED_WORDS),
        times_told(&first_messages, LOST_WORKER_WORDS),
        names_the_job(RECOVERY_KILLED_WORDS),
        names_the_job(LOST_WORKER_WORDS),
        row.stand_in.acted()
    );
    assert_eq!(
        lost_job_tellings(first_new),
        1,
        "the client's turn's first model request does not tell the lost job exactly once (the recovery notice's wording and the job's own report's wording counted together)"
    );
    assert_eq!(
        times_told(first_new, RECOVERY_KILLED_WORDS),
        1,
        "the one telling of the lost job is not the host's recovery notice"
    );
    assert_eq!(
        told,
        [0],
        "the lost job is told in a later model request of the turn as well"
    );
    // The stand-in read the job by the id the recovery notice names.
    let status = row.stand_in.answer("stand_in_act_0");
    println!(
        "OBS {name} shell_job_status for the id the recovery notice names answered: {:?}",
        status.as_deref().map(clip)
    );
    assert!(
        status.as_deref().is_some_and(
            |answer| answer.contains(job_id.as_str()) && answer.contains(LOST_WORKER_WORDS)
        ),
        "the job's record is not readable as a lost worker under the id the recovery notice names"
    );

    // A second client turn: the job is not told again.
    let second = row
        .host
        .ok(
            "turn/start",
            json!({ "session_id": session, "prompt": SECOND_AFTER_KILL_PROMPT }),
        )
        .await;
    let requests_after_second = row.stand_in.chat_requests();
    assert_eq!(
        second["text"], "ok",
        "the client's second turn did not complete"
    );
    let mut held: Vec<usize> = Vec::new();
    for index in requests_before + 1..requests_after_second {
        let (_, body) = row.stand_in.request(index).expect("a kept model request");
        assert_eq!(
            lost_job_tellings(new_part(messages_of(&body))),
            0,
            "model request {} after the restart tells the lost job again",
            index - requests_before
        );
        held.push(lost_job_tellings(messages_of(&body)));
    }
    println!(
        "OBS {name} the client's second turn returned at +{} ms: model requests of it {}; tellings of the lost job, both wordings, in the whole of each later request (transcript included): {held:?}",
        row.now(),
        requests_after_second - requests_after_first
    );
    assert!(
        held.iter().all(|count| *count == 1),
        "a later model request does not hold the one telling of the lost job, the recovery notice its transcript keeps, exactly once: {held:?}"
    );

    sleep(QUIET_WINDOW).await;
    let active_after = row.host.is_active(&session).await;
    let history = row.host.history(&session).await;
    row.print_stderr_tail();
    row.host.stop_and_read_to_the_end().await;
    let events = row.host.session_events(&session, 0);
    row.host.print_events(&session, 0);
    let requests_at_the_end = row.stand_in.chat_requests();
    println!(
        "OBS {name} at the end of the new server's output: model requests since the restart {} (the first turn {}, the second {}); runs started {}; background_job_completed events {}; is_active before the stop {active_after:?}; session/history holds {} messages; user messages {:?}; the stand-in's acts {:?}",
        requests_at_the_end - requests_before,
        requests_after_first - requests_before,
        requests_after_second - requests_after_first,
        named(&events, "run_started"),
        named(&events, "background_job_completed"),
        history.len(),
        history_user_texts(&history),
        row.stand_in.acted()
    );
    assert_eq!(
        requests_at_the_end, requests_after_second,
        "a model request followed the client's second turn: something ran after it"
    );
    assert_eq!(
        named(&events, "run_started"),
        2,
        "the new server started a run besides the client's two turns"
    );
    assert_eq!(
        named(&events, "background_job_completed"),
        1,
        "the session did not see exactly one background_job_completed event after the restart"
    );
    assert_eq!(active_after, Some(false), "the session is not idle again");
    assert_eq!(
        history_user_texts(&history),
        [START_PROMPT, AFTER_KILL_PROMPT, SECOND_AFTER_KILL_PROMPT],
        "the committed history holds a user message other than the three prompts"
    );
    // The restarted host's recovery already ended the job's process; this release write is only a tidy-up.
    std::fs::write(&release, b"go").expect("release the job's process");
}
