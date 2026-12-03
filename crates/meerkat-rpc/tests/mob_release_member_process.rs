//! Real-process rows: a host releases a mob member whose seating member was
//! retired, on the stock `rkat-rpc` server.
//!
//! One `rkat-rpc` process serves one realm from a state root in a temporary
//! directory, with an emptied environment and no provider key. Its model is a
//! scripted chat-completions server on loopback that keeps every request it
//! is sent. The rows read typed answers of the server and count the requests
//! at the model's port; no row asserts on the text of a refusal.
//!
//! The state the process rows start from is made by the host's own calls and
//! by an agent's own tool calls. The host creates a mob and spawns the
//! seating member in it (`mob/create`, `mob/spawn`). The seating member's
//! turn creates a mob of its own with `mob_create` and seats the survivor in
//! it with `mob_spawn_member`, so the survivor reports its work to the
//! seating member's session. The survivor does work A (`mob/member_send`).
//! On this server a member the host spawned is refused the member tool
//! `spawn_member` in the host's mob (it holds no spawn scope there), so a
//! mob the seating member created is where its own tools seat a member.
//!
//! - The release row: the host retires the seating member (`mob/retire`). A
//!   send of work B to the survivor is refused with the data kind
//!   `member_operation_owner_ended`, and the model is asked nothing.
//!   `mob/release_member` answers the member it was asked for, and that
//!   this release recorded the mob as kept (`mob_kept`: true for the first
//!   release in a mob whose creator was retired, false for every other
//!   release in these rows). A send of
//!   work C is then admitted on the session the survivor had before, at the
//!   generation it had before, and the model is asked exactly once, with
//!   work A in the request and work B in none.
//! - The released-then-restart row: the release row, then the server process
//!   is killed and started again on the same state root. The release kept
//!   the mob, so after the restart it is listed, the survivor is on its
//!   session and generation, and a send with no further release is served
//!   with the earlier work in one request
//!   (`A_MOB_A_RELEASE_KEPT_STANDS_AFTER_A_RESTART`).
//! - The restart-then-release row: the process is killed and started again
//!   between the retire and the release. No release recorded a keep, so
//!   the mob that the retired member created has ended at that start: it
//!   is not listed, and the reads, the send and the release are refused as
//!   for a mob that is not found, with no data kind
//!   (`A_MOB_NO_RELEASE_KEPT_STANDS_AFTER_A_RESTART`).
//! - The in-flight row: the survivor's work D is in flight (its model request
//!   is held at the model's port) when the seating member is retired. A
//!   release is refused with the retryable data kind
//!   `mob_lifecycle_operation_pending`. Work D then ends once, in the
//!   survivor's history; the release answers; work C is admitted as in the
//!   release row, with work A and work D in its request.
//! - The chain row: the survivor itself seated a member the same way.
//!   After the seating member's retire that member still serves. From the
//!   survivor's release on, a send to it is refused typed, also after the
//!   survivor is woken, until the host releases that member too; each then
//!   serves on its own session and generation. A kill and restart follows:
//!   the survivor's release kept the mob the retired member created, and
//!   the mob the survivor created stands with it, so both members serve as
//!   in the released-then-restart row.
//! - The released-chain row: the same chain with nobody retired, released
//!   from its root down. After a kill and restart of the server, with no
//!   further release, the created mobs are still listed and each of the
//!   three members serves on its own session and generation.
//! - The two waited-dispatch rows: a dispatch its caller waits on
//!   (`mob/turn_start`, and `mob/submit_work` with a read of the member's
//!   status) is held at the model while the seating member is retired, or
//!   while the member that seated its target is released. The caller's wait
//!   holds the turn's text once, the target's history holds it once, and
//!   the model was asked once.
//! - The released-seating row: nobody is retired. The host releases the
//!   seating member; work sent to the survivor before that release ends
//!   once after it; from that release on a send to the survivor is refused
//!   typed, also after the seating member is woken, until the host releases
//!   the survivor too. After a kill and restart of the server the mob the
//!   seating member created is still listed and each of the two serves on
//!   its own session and generation with no further release.
//! - The tool surface row: neither the tools a mob member is offered nor the
//!   tools a session with the mob tools is offered hold a release.
//! - The scope row is in-process: the stock servers bind every caller as the
//!   owner, so no process has a caller without the retire scope. The row
//!   calls the server's own handler of `mob/release_member` on a state bound
//!   to another principal and reads the typed scope refusal.
//!
//! The binary is the one `RKAT_TEST_BIN_RKAT_RPC` names, else the one Cargo
//! built beside this test.

#![cfg(any(target_os = "linux", target_os = "macos"))]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::large_futures,
    clippy::disallowed_methods
)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{mpsc, watch};
use tokio::time::{Duration, sleep, timeout};

const MODEL: &str = "release-rows-model";
const REALM: &str = "release-rows";
/// The mob the host creates: the seating member's.
const MOB: &str = "release-rows-mob";
/// The mob the seating member creates with its own tools: the survivor's.
const CREATED_MOB: &str = "release-rows-created-mob";
/// The mob the survivor creates with its own tools, in the chain row.
const SECOND_MOB: &str = "release-rows-second-mob";
/// The profile every member is seated under.
const ROLE: &str = "participant";
/// The seating member's own turn: the one that seats the survivor.
const WORK_P: &str = "ROW-WORK-P";
/// Work the survivor does before the seating member is retired.
const WORK_A: &str = "ROW-WORK-A";
/// The send refused the survivor after the seating member is retired.
const WORK_B: &str = "ROW-WORK-B";
/// Work sent to the survivor after its release.
const WORK_C: &str = "ROW-WORK-C";
/// Work in flight at the seating member's retire and at the first release.
const WORK_D: &str = "ROW-WORK-D";
/// Work sent after a restart.
const WORK_E: &str = "ROW-WORK-E";
/// The survivor's turn that seats a member of its own, in the chain row.
const WORK_Q: &str = "ROW-WORK-Q";
/// Work the member the survivor seated does before the retire.
const WORK_G: &str = "ROW-WORK-G";
/// The send refused that member after the survivor's release.
const WORK_H: &str = "ROW-WORK-H";
/// The send refused that member after the survivor is woken.
const WORK_I: &str = "ROW-WORK-I";
/// Work sent to that member before the survivor's release.
const WORK_J: &str = "ROW-WORK-J";
/// Work sent to that member after a restart.
const WORK_Y: &str = "ROW-WORK-Y";
/// A dispatch its caller waits on, in the waited-dispatch rows.
const WORK_T: &str = "ROW-WORK-T";
/// Work sent to that member after its own release.
const WORK_K: &str = "ROW-WORK-K";
/// Work sent to the seating member after its release, in the
/// released-seating row.
const WORK_W: &str = "ROW-WORK-W";
/// Work sent to the seating member after a restart, in that row.
const WORK_X: &str = "ROW-WORK-X";
/// The first turn of the session of the tool surface row.
const WORK_S: &str = "ROW-WORK-S";
/// Whether a mob that a member created still stands after that member was
/// retired and the host was started again, when the host released a member
/// of the mob before the restart. It does: that release records that the
/// mob is kept (`mob_kept` in its answer), and a mob a member of it created
/// stands with it. The members are on their sessions and generations, and
/// a send with no further release is served with the earlier work.
const A_MOB_A_RELEASE_KEPT_STANDS_AFTER_A_RESTART: bool = true;
/// The same, when the host released no member of the mob before the
/// restart. It does not: the mob ends at the host's next start, a release
/// of its member after that start answers that the mob is not found, and
/// so does every other call for it.
const A_MOB_NO_RELEASE_KEPT_STANDS_AFTER_A_RESTART: bool = false;
/// A request to the server must answer within this.
const CALL_DEADLINE: Duration = Duration::from_mins(2);
/// A send's work must reach the model, and a turn must end, within this.
const WORK_BOUND: Duration = Duration::from_mins(1);
/// How long a row keeps watching the model's port after the thing it waited
/// for: a second request, or a request nobody is owed, would show there.
const QUIET_WINDOW: Duration = Duration::from_secs(3);
/// The period of a row's reads of its own counters.
const SAMPLE: Duration = Duration::from_millis(25);
/// The most characters of one text a row prints.
const PRINTED_CHARS: usize = 900;
/// The most characters of the server's own log a row prints.
const SERVER_LOG_CHARS: usize = 1200;
/// The path every model request of the server goes to.
const CHAT_PATH: &str = "/v1/chat/completions";
/// The search path the server process is given.
const SERVER_PATH: &str = "/usr/bin:/bin";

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

/// The texts of the user-role messages of `messages`, in order.
fn user_role_texts(messages: &[Value]) -> Vec<String> {
    messages
        .iter()
        .filter(|message| message["role"] == "user")
        .map(|message| text_of(&message["content"]))
        .collect()
}

/// Whether a user-role message of `messages` holds `mark`.
fn holds(messages: &[Value], mark: &str) -> bool {
    user_role_texts(messages)
        .iter()
        .any(|text| text.contains(mark))
}

/// The prefix of every work mark of the rows.
const MARK_PREFIX: &str = "ROW-WORK-";

/// The model's plain reply to work `mark`: the text of that work's turn.
fn reply_to(mark: &str) -> String {
    format!("done {mark}")
}

/// The model's plain reply to a request: it names the newest work mark a
/// user-role message of the new part holds, when one does.
fn plain_reply(fresh: &[Value]) -> String {
    user_role_texts(fresh)
        .iter()
        .rev()
        .find_map(|text| {
            text.find(MARK_PREFIX).map(|at| {
                let mark: String = text[at..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
                    .collect();
                reply_to(&mark)
            })
        })
        .unwrap_or_else(|| "done".to_string())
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

/// What a planned call waits for in the new part of a request.
enum Trigger {
    /// A user-role message that holds this mark.
    Mark(&'static str),
    /// The answer to the call with this id.
    AnswerOf(String),
}

impl Trigger {
    fn fires(&self, fresh: &[Value]) -> bool {
        match self {
            Self::Mark(mark) => holds(fresh, mark),
            Self::AnswerOf(call_id) => fresh
                .iter()
                .any(|message| message["role"] == "tool" && message["tool_call_id"] == *call_id),
        }
    }
}

#[derive(Default)]
struct Script {
    /// Calls the row planned: each is given once, to the first request
    /// whose new part its trigger fires on.
    planned: Vec<(Trigger, ScriptedCall)>,
    /// Every chat request, with the time it arrived.
    requests: Vec<(u128, Value)>,
    /// Every other request the listener was sent, by request line.
    other: Vec<String>,
    /// A request whose new part holds this mark is answered only once the
    /// gate is open.
    held_mark: Option<&'static str>,
}

/// The stand-in model: an OpenAI-compatible chat-completions server on
/// loopback.
struct StandIn {
    script: Arc<Mutex<Script>>,
    gate: watch::Sender<bool>,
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

/// Keeps `body` and builds its answer: a planned call whose mark the new
/// part holds, else plain text. The second value says whether the answer
/// waits for the gate.
fn chat_reply(script: &Mutex<Script>, body: Value, at_ms: u128) -> (String, bool) {
    let mut script = script.lock().expect("script");
    let fresh = new_part(messages_of(&body)).to_vec();
    let planned = script
        .planned
        .iter()
        .position(|(trigger, _)| trigger.fires(&fresh));
    let next = planned.map(|at| script.planned.remove(at).1);
    let held = script.held_mark.is_some_and(|mark| holds(&fresh, mark));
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
                "choices": [{ "delta": { "content": plain_reply(&fresh) }, "finish_reason": null }]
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
    (reply, held)
}

async fn serve(
    mut socket: tokio::net::TcpStream,
    script: Arc<Mutex<Script>>,
    mut gate: watch::Receiver<bool>,
    started: Instant,
) {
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
        let (reply, held) = chat_reply(&script, body, started.elapsed().as_millis());
        if held && gate.wait_for(|open| *open).await.is_err() {
            return;
        }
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
        let (gate, gate_reader) = watch::channel(false);
        let task = tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(serve(
                    socket,
                    Arc::clone(&shared),
                    gate_reader.clone(),
                    started,
                ));
            }
        });
        Self {
            script,
            gate,
            port,
            task,
        }
    }

    /// Plans one call for the first request whose new part holds `mark`.
    fn plan(&self, mark: &'static str, id: &str, name: &'static str, args: Value) {
        self.script
            .lock()
            .expect("script")
            .planned
            .push((Trigger::Mark(mark), (id.to_string(), name, args)));
    }

    /// Plans one call for the request that carries the answer to the call
    /// `earlier`.
    fn plan_after(&self, earlier: &str, id: &str, name: &'static str, args: Value) {
        self.script.lock().expect("script").planned.push((
            Trigger::AnswerOf(earlier.to_string()),
            (id.to_string(), name, args),
        ));
    }

    /// From now on a request whose new part holds `mark` waits for the gate.
    fn hold(&self, mark: &'static str) {
        self.script.lock().expect("script").held_mark = Some(mark);
    }

    /// Answers every held request, and holds none from now on.
    fn open_gate(&self) {
        self.script.lock().expect("script").held_mark = None;
        let _ = self.gate.send(true);
    }

    /// How many requests of any path the listener was sent so far.
    fn requests(&self) -> usize {
        let script = self.script.lock().expect("script");
        script.requests.len() + script.other.len()
    }

    /// How many model requests were made so far.
    fn chat_requests(&self) -> usize {
        self.script.lock().expect("script").requests.len()
    }

    fn other_requests(&self) -> Vec<String> {
        self.script.lock().expect("script").other.clone()
    }

    /// The model requests so far with a user-role message that holds `mark`.
    fn holding(&self, mark: &str) -> Vec<Value> {
        let script = self.script.lock().expect("script");
        script
            .requests
            .iter()
            .filter(|(_, body)| holds(messages_of(body), mark))
            .map(|(_, body)| body.clone())
            .collect()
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

    /// The realm document: this server as the realm's model.
    fn realm_doc(&self) -> String {
        let port = self.port;
        let mut doc = format!(
            r#"[self_hosted.servers.scripted]
base_url = "http://127.0.0.1:{port}/v1"

[self_hosted.models."{MODEL}"]
server = "scripted"
remote_model = "{MODEL}"
"#
        );
        // A mob's members bind on the chain of the realm `mob.<mob id>`.
        for realm in [
            REALM.to_string(),
            format!("mob.{MOB}"),
            format!("mob.{CREATED_MOB}"),
            format!("mob.{SECOND_MOB}"),
        ] {
            doc.push_str(&format!(
                r#"
[realm."{realm}"]
default_binding = "scripted"

[realm."{realm}".backend.scripted]
provider = "self_hosted"
backend_kind = "self_hosted"
server = "scripted"

[realm."{realm}".auth.scripted]
provider = "self_hosted"
auth_method = "none"
source = {{ kind = "platform_default" }}

[realm."{realm}".binding.scripted]
backend_profile = "scripted"
auth_profile = "scripted"
"#
            ));
        }
        doc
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

    /// The file the server process of launch `launch` writes its standard
    /// error to.
    fn stderr_path(&self, launch: usize) -> PathBuf {
        self.temp.path().join(format!("rkat-rpc.{launch}.stderr"))
    }
}

/// A JSON-RPC client over one `rkat-rpc` process's stdio.
struct RpcHost {
    child: Child,
    stdin: ChildStdin,
    lines: mpsc::UnboundedReceiver<String>,
    next_id: u64,
    /// Answers read while another request was waited for, by request id.
    parked: Vec<(u64, Result<Value, Value>)>,
}

impl RpcHost {
    /// Starts the server with an emptied environment: only the home and
    /// config directories of the row and a fixed search path.
    fn spawn(row: &str, launch: usize, started: Instant, binary: &Path, roots: &Roots) -> Self {
        let stderr = std::fs::File::create(roots.stderr_path(launch)).expect("stderr file");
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
                if sender.send(line).is_err() {
                    return;
                }
            }
        });
        println!(
            "OBS {row} server launch {launch}: {} (pid {:?}) at +{} ms with an emptied environment",
            binary.display(),
            child.id(),
            started.elapsed().as_millis()
        );
        Self {
            child,
            stdin,
            lines,
            next_id: 1,
            parked: Vec::new(),
        }
    }

    /// Sends one request and returns its id without waiting for its answer.
    async fn start(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .expect("write request");
        self.stdin.flush().await.expect("flush request");
        id
    }

    /// Waits for the answer to request `id`: the result, or the error
    /// object. Answers to other requests read meanwhile are kept.
    async fn finish(&mut self, id: u64, method: &str) -> Result<Value, Value> {
        if let Some(at) = self.parked.iter().position(|(parked, _)| *parked == id) {
            return self.parked.remove(at).1;
        }
        let lines = &mut self.lines;
        let parked = &mut self.parked;
        let wait = async {
            loop {
                let line = lines
                    .recv()
                    .await
                    .unwrap_or_else(|| panic!("rkat-rpc closed stdout during {method}"));
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                // A notification or a request of the server is not an answer.
                if message.get("method").is_some() {
                    continue;
                }
                let Some(answered) = message["id"].as_u64() else {
                    continue;
                };
                let answer = match message.get("error") {
                    Some(error) if !error.is_null() => Err(error.clone()),
                    _ => Ok(message["result"].clone()),
                };
                if answered == id {
                    return answer;
                }
                parked.push((answered, answer));
            }
        };
        timeout(CALL_DEADLINE, wait)
            .await
            .unwrap_or_else(|_| panic!("{method} did not answer in time"))
    }

    /// Sends one request and waits for its answer.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.start(method, params).await;
        self.finish(id, method).await
    }

    async fn ok(&mut self, method: &str, params: Value) -> Value {
        self.call(method, params)
            .await
            .unwrap_or_else(|error| panic!("{method} failed: {error}"))
    }

    /// Kills the server process (SIGKILL) and waits for it to be gone.
    async fn kill(&mut self) -> Option<i32> {
        let _ = self.child.start_kill();
        let status = self.child.wait().await.ok();
        status.and_then(|status| {
            use std::os::unix::process::ExitStatusExt;
            status.signal()
        })
    }
}

/// What the host reads of a member's seat: the session `mob/member_status`
/// names, the generation and the message count `mob/member_history` names,
/// and the status.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seat {
    session: Option<String>,
    generation: Option<u64>,
    status: String,
    messages: Option<u64>,
}

/// How a send was answered.
#[derive(Debug)]
enum Sent {
    /// Admitted, by the session the answer names.
    Admitted { session: Option<String> },
    /// Refused: the error's code, its data and its message. The rows assert
    /// on the data; the code and the message are printed only.
    #[expect(dead_code, reason = "printed by the rows, not asserted")]
    Refused {
        code: i64,
        data: Value,
        message: String,
    },
}

/// The data kind of a refusal, when it carries one.
fn refusal_kind(error: &Value) -> Option<String> {
    error["data"]["kind"].as_str().map(str::to_owned)
}

/// A member a row addresses: its mob and its identity.
#[derive(Debug, Clone, Copy)]
struct Member {
    mob: &'static str,
    identity: &'static str,
}

impl Member {
    fn params(self) -> Value {
        json!({ "mob_id": self.mob, "agent_identity": self.identity })
    }
}

/// The member the host spawns, in the host's mob: it seats the survivor and
/// is then retired.
const SEATING: Member = Member {
    mob: MOB,
    identity: "seating",
};
/// The member the seating member seats, in the mob the seating member
/// created.
const SURVIVOR: Member = Member {
    mob: CREATED_MOB,
    identity: "survivor",
};
/// The member the survivor seats, in the mob the survivor created.
const SEATED: Member = Member {
    mob: SECOND_MOB,
    identity: "seated",
};

/// The inline profile of every mob of the rows.
fn profile() -> Value {
    json!({
        "model": MODEL,
        "provider": "self_hosted",
        "external_addressable": true,
        "runtime_mode": "turn_driven",
        "tools": { "mob": true, "comms": true },
    })
}

/// What a host reads of a member's mob and seat.
#[derive(Debug)]
struct Reach {
    /// The mob ids `mob/list` holds, or its error.
    mobs: Result<Vec<String>, Value>,
    /// The members `mob/members` holds for the member's mob, or its error.
    members: Result<Vec<String>, Value>,
    seat: Seat,
}

/// One row's server, stand-in model and directories.
struct Row {
    row: &'static str,
    started: Instant,
    stand_in: StandIn,
    roots: Roots,
    host: RpcHost,
    launches: usize,
}

impl Row {
    async fn open(row: &'static str) -> Self {
        let started = Instant::now();
        let stand_in = StandIn::start(started).await;
        let roots = Roots::new(&stand_in.realm_doc()).await;
        let host = RpcHost::spawn(row, 1, started, &rkat_rpc_binary(), &roots);
        Self {
            row,
            started,
            stand_in,
            roots,
            host,
            launches: 1,
        }
    }

    fn now(&self) -> u128 {
        self.started.elapsed().as_millis()
    }

    /// Kills the server process and starts a new one on the same state root.
    async fn restart(&mut self) {
        let signal = self.host.kill().await;
        println!(
            "OBS {} server launch {} killed at +{} ms (signal {signal:?})",
            self.row,
            self.launches,
            self.now()
        );
        self.print_stderr_tail();
        self.launches += 1;
        self.host = RpcHost::spawn(
            self.row,
            self.launches,
            self.started,
            &rkat_rpc_binary(),
            &self.roots,
        );
    }

    /// One send of `work` to `member` through `mob/member_send`.
    async fn send(&mut self, member: Member, work: &str) -> Sent {
        let params =
            json!({ "mob_id": member.mob, "agent_identity": member.identity, "content": work });
        match self.host.call("mob/member_send", params).await {
            Ok(result) => Sent::Admitted {
                session: result["admission"]["session_id"]
                    .as_str()
                    .map(str::to_owned),
            },
            Err(error) => Sent::Refused {
                code: error["code"].as_i64().unwrap_or_default(),
                data: error["data"].clone(),
                message: clip(error["message"].as_str().unwrap_or_default()),
            },
        }
    }

    /// Waits, up to `bound`, for a model request that holds `mark`.
    async fn await_request(&self, mark: &str, bound: Duration) -> bool {
        let deadline = Instant::now() + bound;
        while self.stand_in.holding(mark).is_empty() && Instant::now() < deadline {
            sleep(SAMPLE).await;
        }
        !self.stand_in.holding(mark).is_empty()
    }

    /// What the host reads of `member`'s seat now.
    async fn seat(&mut self, member: Member) -> Seat {
        let status = self.host.call("mob/member_status", member.params()).await;
        let history = self
            .host
            .call(
                "mob/member_history",
                json!({ "mob_id": member.mob, "agent_identity": member.identity, "limit": 1 }),
            )
            .await;
        Seat {
            session: status
                .as_ref()
                .ok()
                .and_then(|status| status["current_session_id"].as_str().map(str::to_owned)),
            generation: history
                .as_ref()
                .ok()
                .and_then(|history| history["generation"].as_u64()),
            status: match &status {
                Ok(status) => status["status"].to_string(),
                Err(error) => format!("no status (code {})", error["code"]),
            },
            messages: history
                .as_ref()
                .ok()
                .and_then(|history| history["page"]["message_count"].as_u64()),
        }
    }

    /// The members `mob/members` lists for `mob`, by identity, or the error
    /// it answers.
    async fn members_of(&mut self, mob: &str) -> Result<Vec<String>, Value> {
        let listed = self
            .host
            .call("mob/members", json!({ "mob_id": mob }))
            .await?;
        Ok(listed["members"]
            .as_array()
            .map(|members| {
                members
                    .iter()
                    .filter_map(|member| member["agent_identity"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// The mobs `mob/list` lists, by id, or the error it answers.
    async fn mobs(&mut self) -> Result<Vec<String>, Value> {
        let listed = self.host.call("mob/list", json!({})).await?;
        Ok(listed["mobs"]
            .as_array()
            .map(|mobs| {
                mobs.iter()
                    .filter_map(|mob| mob["mob_id"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// What the host reads of `member`'s mob and seat now.
    async fn reach(&mut self, member: Member) -> Reach {
        let mobs = self.mobs().await;
        let members = self.members_of(member.mob).await;
        let seat = self.seat(member).await;
        Reach {
            mobs,
            members,
            seat,
        }
    }

    /// Waits, up to `bound`, until the server says no turn runs on `session`.
    async fn idle(&mut self, session: &str, bound: Duration) -> bool {
        let deadline = Instant::now() + bound;
        loop {
            let read = self
                .host
                .call("session/read", json!({ "session_id": session }))
                .await;
            if read
                .as_ref()
                .is_ok_and(|read| read["is_active"] == json!(false))
            {
                return true;
            }
            if Instant::now() >= deadline {
                println!(
                    "OBS {} session/read of {session} at the bound: {}",
                    self.row,
                    clip(&format!("{read:?}"))
                );
                return false;
            }
            sleep(SAMPLE).await;
        }
    }

    /// A send the setup needs admitted and done: a model request holds
    /// `work` and the member's session is idle again.
    async fn done(&mut self, member: Member, work: &'static str) {
        let sent = self.send(member, work).await;
        assert!(
            matches!(sent, Sent::Admitted { .. }),
            "setup: the send of {work} to {member:?} was {sent:?}"
        );
        assert!(
            self.await_request(work, WORK_BOUND).await,
            "setup: no model request holds {work}"
        );
        let seat = self.seat(member).await;
        let session = seat
            .session
            .unwrap_or_else(|| panic!("setup: {member:?} is bound to no session"));
        assert!(
            self.idle(&session, WORK_BOUND).await,
            "setup: the session of {member:?} did not go idle after {work}"
        );
    }

    /// The turn of `creator` for `work` creates the mob of `member` with
    /// `mob_create` and seats `member` in it with `mob_spawn_member`, by the
    /// agent's own tool calls.
    async fn seats(&mut self, creator: Member, work: &'static str, member: Member) {
        let create = format!("create_{}", member.mob);
        let spawn = format!("seat_{}", member.identity);
        self.stand_in.plan(
            work,
            &create,
            "mob_create",
            json!({ "definition": { "id": member.mob, "profiles": { ROLE: profile() } } }),
        );
        self.stand_in.plan_after(
            &create,
            &spawn,
            "mob_spawn_member",
            json!({
                "mob_id": member.mob,
                "profile": ROLE,
                "member_id": member.identity,
                "runtime_mode": "turn_driven",
            }),
        );
        self.done(creator, work).await;
        let offered = self
            .stand_in
            .holding(work)
            .first()
            .map(offered_tools)
            .unwrap_or_default();
        let create_answer = self.stand_in.answer(&create);
        let spawn_answer = self.stand_in.answer(&spawn);
        let reach = self.reach(member).await;
        println!(
            "OBS {} the turn of {} for {work} made {} model requests; mob_create answered: {}; mob_spawn_member answered: {}; the host reads: {reach:?}",
            self.row,
            creator.identity,
            self.stand_in.holding(work).len(),
            clip(&format!("{create_answer:?}")),
            clip(&format!("{spawn_answer:?}"))
        );
        assert!(
            offered.iter().any(|tool| tool == "mob_create")
                && offered.iter().any(|tool| tool == "mob_spawn_member"),
            "setup: {} was not offered mob_create and mob_spawn_member: {offered:?}",
            creator.identity
        );
        assert!(
            reach
                .members
                .as_ref()
                .is_ok_and(|members| members.iter().any(|seated| seated == member.identity)),
            "setup: the calls of {} seated no {} in a mob of its own",
            creator.identity,
            member.identity
        );
    }

    /// The state the rows start from. The host created its mob and spawned
    /// the seating member (`mob/create`, `mob/spawn`). The seating member's
    /// turn created a mob of its own and seated the survivor in it, by its
    /// own `mob_create` and `mob_spawn_member` calls. The survivor did work
    /// A.
    async fn seated(row: &'static str) -> Self {
        let mut this = Self::open(row).await;
        this.host
            .ok(
                "mob/create",
                json!({ "definition": { "id": MOB, "profiles": { ROLE: profile() } } }),
            )
            .await;
        this.host
            .ok(
                "mob/spawn",
                json!({
                    "mob_id": SEATING.mob,
                    "profile": ROLE,
                    "agent_identity": SEATING.identity,
                    "runtime_mode": "turn_driven",
                }),
            )
            .await;
        this.seats(SEATING, WORK_P, SURVIVOR).await;
        this.done(SURVIVOR, WORK_A).await;
        println!(
            "OBS {row} setup done at +{} ms: model requests so far {}, holding work A {}",
            this.now(),
            this.stand_in.chat_requests(),
            this.stand_in.holding(WORK_A).len()
        );
        this
    }

    /// Retires the seating member through `mob/retire`.
    async fn retire_seating(&mut self) -> Result<Value, Value> {
        let answer = self.host.call("mob/retire", SEATING.params()).await;
        println!(
            "OBS {} mob/retire of the seating member at +{} ms: {}",
            self.row,
            self.now(),
            clip(&format!("{answer:?}"))
        );
        answer
    }

    /// Sends `work` to `member` and asserts the typed refusal of a member
    /// whose operation owner ended, with no request to the model's port.
    async fn refused_send(&mut self, member: Member, work: &'static str) {
        let requests_before = self.stand_in.requests();
        let sent = self.send(member, work).await;
        sleep(QUIET_WINDOW).await;
        let asked = self.stand_in.requests() - requests_before;
        println!(
            "OBS {} send of {work} to {}: {sent:?}; requests to the model's port in the window after it: {asked}",
            self.row, member.identity
        );
        match sent {
            Sent::Refused { data, .. } => {
                assert_eq!(
                    data["kind"], "member_operation_owner_ended",
                    "the refusal of {work} is not the typed one of an ended operation owner"
                );
                assert_eq!(data["retryable"], json!(false));
            }
            Sent::Admitted { .. } => {
                panic!("{work} was admitted for {}", member.identity)
            }
        }
        assert_eq!(asked, 0, "the refused send of {work} asked the model");
    }

    /// `mob/release_member` for `member`.
    async fn release(&mut self, member: Member) -> Result<Value, Value> {
        let answer = self.host.call("mob/release_member", member.params()).await;
        println!(
            "OBS {} mob/release_member of {} at +{} ms: {}",
            self.row,
            member.identity,
            self.now(),
            clip(&format!("{answer:?}"))
        );
        answer
    }

    /// Sends `work` to `member` and reads what became of it: the row's
    /// printed line and the facts the row asserts. `earlier` is the work the
    /// member did before, `refused` the work that was refused it.
    async fn work_after(
        &mut self,
        member: Member,
        work: &'static str,
        before: &Seat,
        earlier: &[&str],
        refused: &[&str],
    ) -> Observed {
        let chat_before = self.stand_in.chat_requests();
        let sent = self.send(member, work).await;
        let admitted_by = match &sent {
            Sent::Admitted { session } => session.clone(),
            Sent::Refused { .. } => None,
        };
        let admitted = matches!(sent, Sent::Admitted { .. });
        if admitted {
            self.await_request(work, WORK_BOUND).await;
            if let Some(session) = &before.session {
                self.idle(session, WORK_BOUND).await;
            }
        }
        sleep(QUIET_WINDOW).await;
        let after = self.seat(member).await;
        let holding = self.stand_in.holding(work);
        let new_requests = self.stand_in.chat_requests() - chat_before;
        let with_earlier: Vec<bool> = earlier
            .iter()
            .map(|mark| {
                holding
                    .iter()
                    .all(|request| holds(messages_of(request), mark))
            })
            .collect();
        let with_refused: usize = refused
            .iter()
            .map(|mark| self.stand_in.holding(mark).len())
            .sum();
        let host_mob = self.members_of(MOB).await;
        let observed = Observed {
            admitted,
            admitted_by_same_session: before.session.is_some() && admitted_by == before.session,
            same_session: before.session.is_some() && after.session == before.session,
            same_generation: before.generation.is_some() && after.generation == before.generation,
            new_requests,
            with_work: holding.len(),
            with_earlier: !holding.is_empty() && with_earlier.iter().all(|held| *held),
            with_refused,
            seating_listed: host_mob
                .as_ref()
                .is_ok_and(|members| members.iter().any(|listed| listed == SEATING.identity)),
        };
        println!(
            "ROW {} | {} | send {work}: {sent:?} | session before={:?} admitted_by={admitted_by:?} after={:?} same={} | generation before={:?} after={:?} same={} | status after={} | messages before={:?} after={:?} | model requests since the send={new_requests}, holding {work}={}, each with {earlier:?}={with_earlier:?} | requests holding the refused {refused:?}={with_refused} | members of the host's mob={host_mob:?} | other requests to the model's port={:?}",
            self.row,
            member.identity,
            before.session,
            after.session,
            observed.same_session,
            before.generation,
            after.generation,
            observed.same_generation,
            after.status,
            before.messages,
            after.messages,
            observed.with_work,
            self.stand_in.other_requests()
        );
        observed
    }

    /// What the host reads of `member` after a kill and restart that
    /// followed the retire of the member that created `member`'s mob:
    /// `stands` says whether the mob stands after it.
    async fn reach_after_restart(&mut self, member: Member, before: &Seat, stands: bool) {
        let reach = self.reach(member).await;
        println!(
            "ROW {} | {} | after the kill and restart the host reads: {reach:?}",
            self.row, member.identity
        );
        let listed = reach
            .mobs
            .as_ref()
            .is_ok_and(|mobs| mobs.iter().any(|mob| mob == member.mob));
        if stands {
            assert!(listed, "the mob of {} is not listed", member.identity);
            assert!(
                reach
                    .members
                    .as_ref()
                    .is_ok_and(|members| members.iter().any(|seated| seated == member.identity)),
                "{} is not a member of its mob after the restart",
                member.identity
            );
            assert_eq!(
                (reach.seat.session.as_ref(), reach.seat.generation),
                (before.session.as_ref(), before.generation),
                "{} is not on its session and generation after the restart",
                member.identity
            );
        } else {
            assert!(
                reach.mobs.is_ok() && !listed,
                "the mob of {} is listed after the restart",
                member.identity
            );
            let refusal = reach
                .members
                .expect_err("mob/members answered for a mob that is not hosted");
            assert_not_hosted(&refusal, "mob/members");
            assert_eq!(
                reach.seat.session, None,
                "mob/member_status names a session for a member of a mob that is not hosted"
            );
        }
    }

    /// One send of `work` to `member` after such a restart: the mob stands
    /// (`stands`) and the send is served on the member's session, or the
    /// mob is not hosted and the send is refused and asks the model nothing.
    async fn send_after_restart(
        &mut self,
        member: Member,
        work: &'static str,
        before: &Seat,
        earlier: &[&str],
        refused: &[&str],
        stands: bool,
    ) {
        if stands {
            let read = self
                .work_after(member, work, before, earlier, refused)
                .await;
            assert_kept(&read, "the restart");
            return;
        }
        let requests_before = self.stand_in.requests();
        let sent = self.send(member, work).await;
        sleep(QUIET_WINDOW).await;
        let asked = self.stand_in.requests() - requests_before;
        println!(
            "ROW {} | {} | send {work} after the kill and restart: {sent:?}; requests to the model's port in the window after it: {asked}",
            self.row, member.identity
        );
        match sent {
            Sent::Refused { code, data, .. } => {
                assert_not_hosted(&json!({ "code": code, "data": data }), "the send");
            }
            Sent::Admitted { .. } => panic!(
                "{work} was admitted for a member of a mob that is not hosted after the restart"
            ),
        }
        assert_eq!(asked, 0, "the refused send of {work} asked the model");
    }

    /// A release of `member` after such a restart: answered when the mob
    /// stands (`stands`), refused as for a mob that is not hosted when it
    /// does not.
    async fn release_after_restart(&mut self, member: Member, stands: bool) {
        let answer = self.release(member).await;
        if stands {
            assert_released(&answer, member, &[], false);
        } else {
            let refusal =
                answer.expect_err("a release answered for a member of a mob that is not hosted");
            assert_not_hosted(&refusal, "mob/release_member");
        }
    }

    /// Dispatches `work` to `member` through `door`. A turn start stays
    /// pending until its turn ends; a submit answers at once.
    async fn dispatch(&mut self, door: Door, member: Member, work: &str) -> Dispatched {
        match door {
            Door::TurnStart => Dispatched::Turn(
                self.host
                    .start(
                        "mob/turn_start",
                        json!({
                            "mob_id": member.mob,
                            "agent_identity": member.identity,
                            "prompt": work,
                        }),
                    )
                    .await,
            ),
            Door::SubmitWork => {
                let status = self.host.ok("mob/member_status", member.params()).await;
                let answer = self
                    .host
                    .call(
                        "mob/submit_work",
                        json!({
                            "member_ref": status["member_ref"],
                            "content": work,
                            "origin": "external",
                        }),
                    )
                    .await;
                Dispatched::Work(answer)
            }
        }
    }

    /// How many assistant rows of `member`'s history hold `text`.
    async fn history_holding(&mut self, member: Member, text: &str) -> usize {
        let history = self
            .host
            .call(
                "mob/member_history",
                json!({ "mob_id": member.mob, "agent_identity": member.identity, "limit": 200 }),
            )
            .await;
        history
            .ok()
            .and_then(|history| history["page"]["messages"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter(|row| {
                // An assistant row's wire role is `assistant` or
                // `block_assistant`.
                row["role"]
                    .as_str()
                    .is_some_and(|role| role.ends_with("assistant"))
                    && row.to_string().contains(text)
            })
            .count()
    }

    /// What the caller that dispatched `work` receives once its turn is
    /// let go: the answer of the pending turn start, or, for submitted work,
    /// the submit's answer and the member's status read until it holds the
    /// turn's text or the bound passes. Also read: the member's history and
    /// the model's port.
    async fn waited(&mut self, dispatched: Dispatched, member: Member, work: &str) -> Waited {
        let reply = reply_to(work);
        let (received, in_answer) = match dispatched {
            Dispatched::Turn(id) => match self.host.finish(id, "mob/turn_start").await {
                Ok(result) => {
                    let text = result["text"].as_str().unwrap_or_default().to_owned();
                    let held = text.matches(&reply).count();
                    (format!("mob/turn_start answered text {text:?}"), held)
                }
                Err(error) => (format!("mob/turn_start answered the error {error}"), 0),
            },
            Dispatched::Work(Err(error)) => {
                (format!("mob/submit_work answered the error {error}"), 0)
            }
            Dispatched::Work(Ok(answer)) => {
                let deadline = Instant::now() + WORK_BOUND;
                let preview = loop {
                    let status = self.host.call("mob/member_status", member.params()).await;
                    let preview = status
                        .ok()
                        .and_then(|status| status["output_preview"].as_str().map(str::to_owned));
                    if preview.as_ref().is_some_and(|text| text.contains(&reply))
                        || Instant::now() >= deadline
                    {
                        break preview;
                    }
                    sleep(SAMPLE).await;
                };
                let held = preview
                    .as_ref()
                    .map_or(0, |text| text.matches(&reply).count());
                (
                    format!(
                        "mob/submit_work answered {answer}; mob/member_status output_preview {preview:?}"
                    ),
                    held,
                )
            }
        };
        let session = self.seat(member).await.session;
        if let Some(session) = &session {
            self.idle(session, WORK_BOUND).await;
        }
        sleep(QUIET_WINDOW).await;
        let waited = Waited {
            in_answer,
            in_history: self.history_holding(member, &reply).await,
            requests: self.stand_in.holding(work).len(),
        };
        println!(
            "ROW {} | {} | the caller of {work} received: {} | the turn's text {reply:?} in what the caller received={} | assistant rows of the member's history holding it={} | model requests holding {work}={}",
            self.row,
            member.identity,
            clip(&received),
            waited.in_answer,
            waited.in_history,
            waited.requests
        );
        waited
    }

    /// The end of what the current server process wrote to its standard
    /// error.
    fn print_stderr_tail(&self) {
        let text =
            std::fs::read_to_string(self.roots.stderr_path(self.launches)).unwrap_or_default();
        let tail: String = {
            let chars: Vec<char> = text.chars().collect();
            let from = chars.len().saturating_sub(SERVER_LOG_CHARS);
            chars[from..].iter().collect()
        };
        println!(
            "OBS {} server launch {} standard error ({} bytes), its end: {tail:?}",
            self.row,
            self.launches,
            text.len()
        );
    }

    async fn finish(mut self) {
        self.print_stderr_tail();
        let _ = self.host.kill().await;
    }
}

/// A door a caller dispatches work through and waits on.
#[derive(Debug, Clone, Copy)]
enum Door {
    /// `mob/turn_start`: the call answers when its turn ends, with the
    /// turn's text.
    TurnStart,
    /// `mob/submit_work`: the call answers a work reference at once. This
    /// server has no read of a result by that reference, so the caller
    /// reads the member's status until it holds the turn's text.
    SubmitWork,
}

/// What a dispatch left its caller with: a pending turn start, by request
/// id, or the answer of a submit.
enum Dispatched {
    Turn(u64),
    Work(Result<Value, Value>),
}

/// What a row read of a dispatch its caller waited on: how often the turn's
/// text is in what the caller received and in the member's history, and how
/// many model requests hold the work.
struct Waited {
    in_answer: usize,
    in_history: usize,
    requests: usize,
}

/// What the waited-dispatch rows assert. A wait that did not receive the
/// turn's text is printed as a finding and nothing further is asserted of
/// that dispatch.
fn assert_waited(read: &Waited, what: &str) {
    if read.in_answer != 1 {
        println!(
            "FINDING {what}: the caller's wait holds the turn's text {} times, not once; nothing further is asserted of this dispatch",
            read.in_answer
        );
        return;
    }
    assert_eq!(
        read.in_history, 1,
        "{what}: the member's history does not hold the turn's text once"
    );
    assert_eq!(
        read.requests, 1,
        "{what}: the model was not asked exactly once"
    );
}

/// The refusal a call for a mob that is not hosted answers today: invalid
/// params, with no data kind.
fn assert_not_hosted(refusal: &Value, what: &str) {
    assert_eq!(
        refusal["code"],
        json!(-32602),
        "{what} was not refused as for a mob that is not hosted: {refusal}"
    );
    assert!(
        refusal["data"]["kind"].is_null(),
        "{what} was refused with a data kind: {refusal}"
    );
}

/// What a row read of one send after a release.
struct Observed {
    admitted: bool,
    admitted_by_same_session: bool,
    same_session: bool,
    same_generation: bool,
    new_requests: usize,
    with_work: usize,
    with_earlier: bool,
    with_refused: usize,
    seating_listed: bool,
}

/// What the rows assert of a send after a release or a restart: admitted by
/// the session the member had before, the member still on that session and
/// at that generation, the model asked exactly once, with the member's
/// earlier work in the request, and the refused work in no request.
fn assert_served(read: &Observed, after: &str) {
    assert!(read.admitted, "the send was not admitted after {after}");
    assert!(
        read.admitted_by_same_session,
        "the send was not admitted by the session the member had before {after}"
    );
    assert!(
        read.same_session,
        "the member did not keep its session over {after}"
    );
    assert!(
        read.same_generation,
        "the member did not keep its generation over {after}"
    );
    assert_eq!(
        read.new_requests, 1,
        "the model was not asked exactly once after {after}"
    );
    assert_eq!(
        read.with_work, 1,
        "not exactly one model request holds the work sent after {after}"
    );
    assert!(
        read.with_earlier,
        "the request for the work sent after {after} does not hold the member's earlier work"
    );
    assert_eq!(read.with_refused, 0, "a model request holds refused work");
}

/// [`assert_served`] in a row that retired the seating member: it also
/// stays retired.
fn assert_kept(read: &Observed, after: &str) {
    assert_served(read, after);
    assert!(
        !read.seating_listed,
        "the seating member is listed again after {after}"
    );
}

/// The listing a release or a retire answers: the members whose work
/// reported to the member the call was for.
fn listing(reporting: &[Member]) -> Value {
    Value::Array(reporting.iter().map(|member| member.params()).collect())
}

/// What a release answers: the member it was asked for, that it released
/// it (`release`), the session the member is on (`session_id`), the members
/// whose work reported to it, which the release leaves refused until the
/// host releases each, and whether this release recorded that the member's
/// mob stands although the session of the member that created it is
/// archived (`kept`: the first release in a mob whose creator was retired).
/// The session is asserted to be named; which session it is, is what each
/// row reads of the member before and after.
fn assert_released(
    answer: &Result<Value, Value>,
    member: Member,
    reporting: &[Member],
    kept: bool,
) {
    let mut expected = member.params();
    expected["release"] = json!("released");
    expected["reporting_members"] = listing(reporting);
    expected["mob_kept"] = json!(kept);
    let mut answered = answer.as_ref().ok().cloned();
    let session = answered
        .as_mut()
        .and_then(Value::as_object_mut)
        .and_then(|object| object.remove("session_id"));
    assert!(
        session
            .as_ref()
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty()),
        "the release did not name the session of the member it released: {answer:?}"
    );
    assert_eq!(
        answered.as_ref(),
        Some(&expected),
        "the release did not answer the member it was asked for, that it released it, the \
         members that report to it and whether it kept the mob"
    );
}

/// What a retire answers: that it retired, and the members whose work
/// reported to the retired member and were not retired with it.
fn assert_retired(answer: &Result<Value, Value>, reporting: &[Member]) {
    assert_eq!(
        answer.as_ref().ok(),
        Some(&json!({ "retired": true, "reporting_members": listing(reporting) })),
        "the retire did not answer the members that report to the retired member"
    );
}

/// A release by the host. The survivor was seated by the seating member's
/// own tool calls, in a mob the seating member created. After the seating
/// member's retire a send to the survivor is refused typed and asks the
/// model nothing; the release answers; one send is then admitted on the
/// same session and at the same generation, with exactly one model request
/// that holds the earlier work.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_release_lets_a_survivor_of_a_retired_seating_member_serve_on_its_session()
 {
    let mut row = Row::seated("RELEASE").await;
    let before = row.seat(SURVIVOR).await;
    println!("OBS RELEASE the survivor before the retire: {before:?}");

    let retired = row.retire_seating().await;
    assert_retired(&retired, &[SURVIVOR]);
    row.refused_send(SURVIVOR, WORK_B).await;

    let released = row.release(SURVIVOR).await;
    let read = row
        .work_after(SURVIVOR, WORK_C, &before, &[WORK_A], &[WORK_B])
        .await;
    row.finish().await;
    assert_released(&released, SURVIVOR, &[], true);
    assert_kept(&read, "the release");
}

/// The release row, then the server process is killed and started again on
/// the same state root. The row asserts the release row's facts. After the
/// restart it asserts what a host reads of the survivor's mob and how one
/// more send is answered, from
/// [`A_MOB_A_RELEASE_KEPT_STANDS_AFTER_A_RESTART`]: the release kept the
/// mob.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_released_survivor_and_then_a_kill_and_restart_of_the_host() {
    let mut row = Row::seated("RELEASE-RESTART").await;
    let before = row.seat(SURVIVOR).await;
    println!("OBS RELEASE-RESTART the survivor before the retire: {before:?}");

    let retired = row.retire_seating().await;
    assert_retired(&retired, &[SURVIVOR]);
    row.refused_send(SURVIVOR, WORK_B).await;
    let released = row.release(SURVIVOR).await;
    let read = row
        .work_after(SURVIVOR, WORK_C, &before, &[WORK_A], &[WORK_B])
        .await;
    let kept = row.reach(SURVIVOR).await;
    println!("ROW RELEASE-RESTART | before the restart the host reads: {kept:?}");
    assert_released(&released, SURVIVOR, &[], true);
    assert_kept(&read, "the release");

    row.restart().await;
    let stands = A_MOB_A_RELEASE_KEPT_STANDS_AFTER_A_RESTART;
    row.reach_after_restart(SURVIVOR, &before, stands).await;
    row.send_after_restart(
        SURVIVOR,
        WORK_E,
        &before,
        &[WORK_A, WORK_C],
        &[WORK_B],
        stands,
    )
    .await;
    row.finish().await;
}

/// The server process is killed and started again on the same state root
/// between the seating member's retire and the release. The row asserts the
/// refusal before the restart. After it, from
/// [`A_MOB_NO_RELEASE_KEPT_STANDS_AFTER_A_RESTART`] (no release recorded
/// that the mob is kept), it asserts what a host reads of the survivor's
/// mob, how a send with no release is answered, how the release is
/// answered and how one more send is answered.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_kill_and_restart_of_the_host_between_the_retire_and_the_release() {
    let mut row = Row::seated("RESTART-RELEASE").await;
    let before = row.seat(SURVIVOR).await;
    println!("OBS RESTART-RELEASE the survivor before the retire: {before:?}");

    let retired = row.retire_seating().await;
    assert_retired(&retired, &[SURVIVOR]);
    row.refused_send(SURVIVOR, WORK_B).await;

    row.restart().await;
    let stands = A_MOB_NO_RELEASE_KEPT_STANDS_AFTER_A_RESTART;
    row.reach_after_restart(SURVIVOR, &before, stands).await;
    row.send_after_restart(SURVIVOR, WORK_C, &before, &[WORK_A], &[WORK_B], stands)
        .await;
    row.release_after_restart(SURVIVOR, stands).await;
    row.send_after_restart(
        SURVIVOR,
        WORK_E,
        &before,
        &[WORK_A, WORK_C],
        &[WORK_B],
        stands,
    )
    .await;
    row.finish().await;
}

/// A release while the survivor's work is in flight is refused typed, and
/// nothing is stranded. Work D is admitted and held at the model's port
/// when the seating member is retired. The release is refused as a pending
/// lifecycle operation and moves nothing. Work D then ends once, in the
/// survivor's history. The release then answers, and the next send is
/// admitted on the same session and generation with work A and work D in
/// its one request.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_release_with_the_survivors_work_in_flight_is_refused_and_strands_nothing()
 {
    let mut row = Row::seated("IN-FLIGHT").await;
    let before = row.seat(SURVIVOR).await;
    println!("OBS IN-FLIGHT the survivor before work D: {before:?}");

    row.stand_in.hold(WORK_D);
    let sent = row.send(SURVIVOR, WORK_D).await;
    assert!(
        matches!(sent, Sent::Admitted { .. }),
        "work D was not admitted: {sent:?}"
    );
    assert!(
        row.await_request(WORK_D, WORK_BOUND).await,
        "work D did not reach the model"
    );

    let retired = row.retire_seating().await;
    let refused = row.release(SURVIVOR).await;
    let in_flight = row.seat(SURVIVOR).await;
    println!("OBS IN-FLIGHT the survivor with work D held: {in_flight:?}");

    // The model answers work D.
    let chat_before = row.stand_in.chat_requests();
    row.stand_in.open_gate();
    let session = before.session.clone().expect("the survivor's session");
    let idle = row.idle(&session, WORK_BOUND).await;
    sleep(QUIET_WINDOW).await;
    let settled = row.seat(SURVIVOR).await;
    let with_d = row.stand_in.holding(WORK_D).len();
    println!(
        "ROW IN-FLIGHT | after the model answered work D: idle={idle}; the survivor: {settled:?}; model requests holding D={with_d}; new model requests since the gate opened={}",
        row.stand_in.chat_requests() - chat_before
    );

    let released = row.release(SURVIVOR).await;
    let read = row
        .work_after(SURVIVOR, WORK_C, &before, &[WORK_A, WORK_D], &[])
        .await;
    row.finish().await;

    assert_retired(&retired, &[SURVIVOR]);
    let refusal = refused.expect_err("a release with work in flight answered ok");
    assert_eq!(
        refusal_kind(&refusal).as_deref(),
        Some("mob_lifecycle_operation_pending"),
        "the release with work in flight was not refused as a pending lifecycle operation: {refusal}"
    );
    assert_eq!(refusal["data"]["retryable"], json!(true));
    assert_eq!(
        (in_flight.session.as_ref(), in_flight.generation),
        (before.session.as_ref(), before.generation),
        "the refused release moved the survivor"
    );
    assert!(idle, "work D did not end");
    assert_eq!(with_d, 1, "work D was not asked of the model exactly once");
    assert!(
        settled.messages > before.messages,
        "work D is not in the survivor's history"
    );
    assert_released(&released, SURVIVOR, &[], true);
    assert_kept(&read, "the refused release and the release");
}

/// The host recovers the survivor and the member the survivor seated, each
/// by its own release. The survivor seated a member with its own tool
/// calls, in a mob it created. After the seating member's retire a send to
/// the member the survivor seated is still admitted. The host releases the
/// survivor. From that release on a send to the member the survivor seated
/// is refused typed, also after the survivor is woken by a send of its own,
/// until the host releases that member too. Each of the two then serves on
/// its session, at its generation, with its earlier work in its one
/// request. After a kill and restart of the server the row asserts what a
/// host reads of the two created mobs and how a send to each of the two
/// members is answered, from
/// [`A_MOB_A_RELEASE_KEPT_STANDS_AFTER_A_RESTART`]: the survivor's release
/// kept the mob the retired member created, and the mob the survivor
/// created stands with it.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_the_host_releases_a_survivor_and_then_the_member_the_survivor_seated()
{
    let mut row = Row::seated("CHAIN").await;
    row.seats(SURVIVOR, WORK_Q, SEATED).await;
    row.done(SEATED, WORK_G).await;
    let survivor_before = row.seat(SURVIVOR).await;
    let seated_before = row.seat(SEATED).await;
    println!(
        "OBS CHAIN before the retire: the survivor {survivor_before:?}; the member it seated {seated_before:?}"
    );

    let retired = row.retire_seating().await;
    assert_retired(&retired, &[SURVIVOR]);
    row.refused_send(SURVIVOR, WORK_B).await;
    let seated_first = row
        .work_after(SEATED, WORK_J, &seated_before, &[WORK_G], &[])
        .await;

    let survivor_released = row.release(SURVIVOR).await;
    row.refused_send(SEATED, WORK_H).await;
    let survivor_read = row
        .work_after(
            SURVIVOR,
            WORK_C,
            &survivor_before,
            &[WORK_A, WORK_Q],
            &[WORK_B],
        )
        .await;
    row.refused_send(SEATED, WORK_I).await;

    let seated_released = row.release(SEATED).await;
    let seated_read = row
        .work_after(
            SEATED,
            WORK_K,
            &seated_before,
            &[WORK_G, WORK_J],
            &[WORK_H, WORK_I],
        )
        .await;

    assert_kept(&seated_first, "the seating member's retire");
    assert_released(&survivor_released, SURVIVOR, &[SEATED], true);
    assert_kept(&survivor_read, "the survivor's release");
    // The mob of the member the survivor seated was created by the
    // survivor, whose session is not archived: its release keeps nothing.
    assert_released(&seated_released, SEATED, &[], false);
    assert_kept(&seated_read, "its own release");

    row.restart().await;
    let stands = A_MOB_A_RELEASE_KEPT_STANDS_AFTER_A_RESTART;
    row.reach_after_restart(SURVIVOR, &survivor_before, stands)
        .await;
    row.send_after_restart(
        SURVIVOR,
        WORK_E,
        &survivor_before,
        &[WORK_A, WORK_Q, WORK_C],
        &[WORK_B],
        stands,
    )
    .await;
    row.reach_after_restart(SEATED, &seated_before, stands)
        .await;
    row.send_after_restart(
        SEATED,
        WORK_Y,
        &seated_before,
        &[WORK_G, WORK_J, WORK_K],
        &[WORK_H, WORK_I],
        stands,
    )
    .await;
    row.finish().await;
}

/// Nobody is retired: the host releases the seating member, which strands
/// the member it seated, and recovers that member by its own release; a
/// kill and restart of the host then leaves each of them serving on its own
/// session.
///
/// Work D is sent to the survivor before the seating member's release and
/// is held at the model's port over that release. It ends once, in the
/// survivor's history. From the seating member's release on, a send to the
/// survivor is refused typed, also after the seating member is woken by a
/// send of its own. The host's release of the survivor then answers and
/// its next send is admitted on its session and generation, with work A
/// and work D in its one request. After the kill and restart the mob the
/// seating member created is still listed, and a send to the survivor and
/// a send to the seating member are each admitted on the session and at
/// the generation the member had, with no release after the restart, each
/// with one model request that holds the member's earlier work.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_release_of_the_seating_member_strands_the_survivor_until_its_own_release()
 {
    let mut row = Row::seated("RELEASED-SEATING").await;
    let seating_before = row.seat(SEATING).await;
    let survivor_before = row.seat(SURVIVOR).await;
    println!(
        "OBS RELEASED-SEATING before the release: the seating member {seating_before:?}; the survivor {survivor_before:?}"
    );

    // Work D is dispatched before the release and held at the model.
    row.stand_in.hold(WORK_D);
    let sent = row.send(SURVIVOR, WORK_D).await;
    assert!(
        matches!(sent, Sent::Admitted { .. }),
        "work D was not admitted: {sent:?}"
    );
    assert!(
        row.await_request(WORK_D, WORK_BOUND).await,
        "work D did not reach the model"
    );

    let seating_released = row.release(SEATING).await;
    row.stand_in.open_gate();
    let session = survivor_before
        .session
        .clone()
        .expect("the survivor's session");
    let idle = row.idle(&session, WORK_BOUND).await;
    sleep(QUIET_WINDOW).await;
    let settled = row.seat(SURVIVOR).await;
    let with_d = row.stand_in.holding(WORK_D).len();
    println!(
        "ROW RELEASED-SEATING | work D, sent before the seating member's release and answered after it: idle={idle}; the survivor: {settled:?}; model requests holding D={with_d}"
    );

    row.refused_send(SURVIVOR, WORK_B).await;
    let seating_read = row
        .work_after(SEATING, WORK_W, &seating_before, &[WORK_P], &[])
        .await;
    row.refused_send(SURVIVOR, WORK_H).await;

    let survivor_released = row.release(SURVIVOR).await;
    let survivor_read = row
        .work_after(
            SURVIVOR,
            WORK_C,
            &survivor_before,
            &[WORK_A, WORK_D],
            &[WORK_B, WORK_H],
        )
        .await;

    row.restart().await;
    let reopened = row.reach(SURVIVOR).await;
    println!("ROW RELEASED-SEATING | after the kill and restart the host reads: {reopened:?}");
    let survivor_restarted = row
        .work_after(
            SURVIVOR,
            WORK_E,
            &survivor_before,
            &[WORK_A, WORK_D, WORK_C],
            &[WORK_B, WORK_H],
        )
        .await;
    let seating_restarted = row
        .work_after(SEATING, WORK_X, &seating_before, &[WORK_P, WORK_W], &[])
        .await;
    row.finish().await;

    assert_released(&seating_released, SEATING, &[SURVIVOR], false);
    assert!(idle, "work D did not end");
    assert_eq!(with_d, 1, "work D was not asked of the model exactly once");
    assert!(
        settled.messages > survivor_before.messages,
        "work D is not in the survivor's history"
    );
    assert_served(&seating_read, "its release");
    assert_released(&survivor_released, SURVIVOR, &[], false);
    assert_served(&survivor_read, "its own release");
    assert!(
        reopened
            .mobs
            .as_ref()
            .is_ok_and(|mobs| mobs.iter().any(|mob| mob == SURVIVOR.mob)),
        "the mob the seating member created is not listed after the restart"
    );
    assert_served(&survivor_restarted, "the restart");
    assert_served(&seating_restarted, "the restart");
}

/// Nobody is retired, three members in a chain: the seating member seated
/// the survivor and the survivor seated a member, each with its own tool
/// calls in a mob it created. The host releases the seating member: a send
/// to the survivor is refused typed, and the member the survivor seated
/// still serves. The host releases the survivor: it serves again, and from
/// that release on the member it seated is refused typed, also after the
/// survivor is woken, until the host releases that member too. After a kill
/// and restart of the server, with no further release, the two created
/// mobs are still listed and each of the three members is admitted on the
/// session and at the generation it had, with one model request that holds
/// its earlier work.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_releases_down_a_chain_and_a_restart_leave_each_member_on_its_session()
{
    let mut row = Row::seated("CHAIN-RELEASED").await;
    row.seats(SURVIVOR, WORK_Q, SEATED).await;
    row.done(SEATED, WORK_G).await;
    let seating_before = row.seat(SEATING).await;
    let survivor_before = row.seat(SURVIVOR).await;
    let seated_before = row.seat(SEATED).await;
    println!(
        "OBS CHAIN-RELEASED before the releases: the seating member {seating_before:?}; the survivor {survivor_before:?}; the member it seated {seated_before:?}"
    );

    let seating_released = row.release(SEATING).await;
    row.refused_send(SURVIVOR, WORK_B).await;
    let seated_first = row
        .work_after(SEATED, WORK_J, &seated_before, &[WORK_G], &[])
        .await;

    let survivor_released = row.release(SURVIVOR).await;
    row.refused_send(SEATED, WORK_H).await;
    let survivor_read = row
        .work_after(
            SURVIVOR,
            WORK_C,
            &survivor_before,
            &[WORK_A, WORK_Q],
            &[WORK_B],
        )
        .await;
    row.refused_send(SEATED, WORK_I).await;

    let seated_released = row.release(SEATED).await;
    let seated_read = row
        .work_after(
            SEATED,
            WORK_K,
            &seated_before,
            &[WORK_G, WORK_J],
            &[WORK_H, WORK_I],
        )
        .await;

    row.restart().await;
    let reopened_survivor = row.reach(SURVIVOR).await;
    let reopened_seated = row.reach(SEATED).await;
    println!(
        "ROW CHAIN-RELEASED | after the kill and restart the host reads: the survivor {reopened_survivor:?}; the member it seated {reopened_seated:?}"
    );
    let survivor_restarted = row
        .work_after(
            SURVIVOR,
            WORK_E,
            &survivor_before,
            &[WORK_A, WORK_Q, WORK_C],
            &[WORK_B],
        )
        .await;
    let seated_restarted = row
        .work_after(
            SEATED,
            WORK_Y,
            &seated_before,
            &[WORK_G, WORK_J, WORK_K],
            &[WORK_H, WORK_I],
        )
        .await;
    let seating_restarted = row
        .work_after(SEATING, WORK_X, &seating_before, &[WORK_P], &[])
        .await;
    row.finish().await;

    assert_released(&seating_released, SEATING, &[SURVIVOR], false);
    assert_served(&seated_first, "the seating member's release");
    assert_released(&survivor_released, SURVIVOR, &[SEATED], false);
    assert_served(&survivor_read, "the survivor's release");
    assert_released(&seated_released, SEATED, &[], false);
    assert_served(&seated_read, "its own release");
    for (reach, member) in [(&reopened_survivor, SURVIVOR), (&reopened_seated, SEATED)] {
        assert!(
            reach
                .mobs
                .as_ref()
                .is_ok_and(|mobs| mobs.iter().any(|mob| mob == member.mob)),
            "the mob of {} is not listed after the restart",
            member.identity
        );
    }
    assert_served(&survivor_restarted, "the restart");
    assert_served(&seated_restarted, "the restart");
    assert_served(&seating_restarted, "the restart");
}

/// One dispatch to the survivor that its caller waits on, made before the
/// seating member's retire and let go after it, through `door`.
async fn waited_over_the_retire(label: &'static str, door: Door) -> Waited {
    let mut row = Row::seated(label).await;
    row.stand_in.hold(WORK_T);
    let dispatched = row.dispatch(door, SURVIVOR, WORK_T).await;
    let reached = row.await_request(WORK_T, WORK_BOUND).await;
    let retired = row.retire_seating().await;
    row.stand_in.open_gate();
    let read = row.waited(dispatched, SURVIVOR, WORK_T).await;
    row.finish().await;
    assert!(reached, "{label}: the dispatch did not reach the model");
    assert_retired(&retired, &[SURVIVOR]);
    read
}

/// A dispatch its caller waits on reaches that caller over the seating
/// member's retire. The caller dispatches to the survivor, the model
/// request is held, the seating member is retired, the request is let go:
/// the caller's own wait holds the turn's text once, the survivor's history
/// holds it once, and the model was asked once. Once through
/// `mob/turn_start` and once through `mob/submit_work`, each on a server of
/// its own.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_waited_dispatch_reaches_its_caller_over_the_seating_members_retire()
{
    let turn = waited_over_the_retire("WAITED-RETIRE turn_start", Door::TurnStart).await;
    let work = waited_over_the_retire("WAITED-RETIRE submit_work", Door::SubmitWork).await;
    assert_waited(&turn, "mob/turn_start over the retire");
    assert_waited(&work, "mob/submit_work over the retire");
}

/// One dispatch to the member the survivor seated that its caller waits on,
/// made before the survivor's release and let go after it, through `door`.
async fn waited_over_the_release(label: &'static str, door: Door) -> Waited {
    let mut row = Row::seated(label).await;
    row.seats(SURVIVOR, WORK_Q, SEATED).await;
    row.done(SEATED, WORK_G).await;
    row.stand_in.hold(WORK_T);
    let dispatched = row.dispatch(door, SEATED, WORK_T).await;
    let reached = row.await_request(WORK_T, WORK_BOUND).await;
    let released = row.release(SURVIVOR).await;
    row.stand_in.open_gate();
    let read = row.waited(dispatched, SEATED, WORK_T).await;
    row.finish().await;
    assert!(reached, "{label}: the dispatch did not reach the model");
    assert_released(&released, SURVIVOR, &[SEATED], false);
    read
}

/// A dispatch its caller waits on reaches that caller over the release of
/// the member that seated its target. The caller dispatches to the member
/// the survivor seated, the model request is held, the host releases the
/// survivor (it is idle, so the release answers), the request is let go:
/// the caller's own wait holds the turn's text once, that member's history
/// holds it once, and the model was asked once. Once through
/// `mob/turn_start` and once through `mob/submit_work`, each on a server of
/// its own.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_a_waited_dispatch_reaches_its_caller_over_the_release_of_its_targets_seater()
 {
    let turn = waited_over_the_release("WAITED-RELEASE turn_start", Door::TurnStart).await;
    let work = waited_over_the_release("WAITED-RELEASE submit_work", Door::SubmitWork).await;
    assert_waited(&turn, "mob/turn_start over the release");
    assert_waited(&work, "mob/submit_work over the release");
}

/// Whether a tool name is a release of a member.
fn names_a_release(tool: &str) -> bool {
    tool.contains("release")
}

/// No agent is offered a release: not the mob members, which are offered
/// the mob tools, and not a session with the mob tools.
#[tokio::test]
#[ignore = "lane:e2e-system"]
async fn integration_real_rpc_no_agent_tool_surface_offers_the_release() {
    let mut row = Row::seated("TOOLS").await;
    let seating = row
        .stand_in
        .holding(WORK_P)
        .first()
        .map(offered_tools)
        .unwrap_or_default();
    let survivor = row
        .stand_in
        .holding(WORK_A)
        .first()
        .map(offered_tools)
        .unwrap_or_default();

    // A session of the same server with the mob tools switched on.
    let created = row
        .host
        .call(
            "session/create",
            json!({
                "prompt": WORK_S,
                "model": MODEL,
                "provider": "self_hosted",
                "enable_mob": true,
            }),
        )
        .await;
    let session = row
        .stand_in
        .holding(WORK_S)
        .first()
        .map(offered_tools)
        .unwrap_or_default();
    println!(
        "ROW TOOLS | seating member offered {} tools: {seating:?} | survivor offered {} tools: {survivor:?} | session/create answered ok={} | mob session offered {} tools: {session:?}",
        seating.len(),
        survivor.len(),
        created.is_ok(),
        session.len()
    );
    row.finish().await;

    assert!(created.is_ok(), "session/create failed: {created:?}");
    // Each list is one that holds the neighbouring member verb.
    for (who, tools) in [
        ("the seating member", &seating),
        ("the survivor", &survivor),
        ("the mob session", &session),
    ] {
        assert!(
            tools.iter().any(|tool| tool == "mob_retire_member"),
            "{who} was not offered mob_retire_member: {tools:?}"
        );
        let releases: Vec<&String> = tools.iter().filter(|tool| names_a_release(tool)).collect();
        assert!(
            releases.is_empty(),
            "{who} was offered a release: {releases:?}"
        );
    }
}

/// In-process, not a server process: the stock servers bind every caller as
/// the owner (`MobControlPrincipal::Owner`), so no process has a caller
/// without the retire scope. This row calls the server's own handler of
/// `mob/release_member` on a state bound to another principal: the release
/// is refused with the typed scope refusal that names the retire scope, and
/// once the owner grants that principal the retire scope the same call is
/// answered as the owner's is.
#[tokio::test]
async fn in_process_the_release_handler_refuses_a_caller_without_the_retire_scope_typed() {
    use meerkat_mob::MobControlPrincipal;
    use meerkat_mob_mcp::MobMcpState;
    use meerkat_rpc::handlers::mob::{handle_create, handle_grant_scopes, handle_release_member};
    use meerkat_rpc::protocol::{RpcId, RpcResponse};

    fn raw(value: &Value) -> Box<serde_json::value::RawValue> {
        serde_json::value::RawValue::from_string(value.to_string()).expect("params")
    }
    /// The error of a response: its code and its data.
    fn refusal(response: &RpcResponse) -> Option<(i32, Option<Value>)> {
        response
            .error
            .as_ref()
            .map(|error| (error.code, error.data.clone()))
    }

    let mob = "release-scope-row";
    let owner = MobMcpState::new_in_memory_as(MobControlPrincipal::Owner);
    let created = handle_create(
        Some(RpcId::Num(1)),
        Some(&raw(&json!({
            "definition": {
                "id": mob,
                "profiles": { "worker": { "model": "gpt-5.4", "tools": { "comms": true } } }
            }
        }))),
        &owner,
    )
    .await;
    assert!(
        created.error.is_none(),
        "the owner's create failed: {:?}",
        created.error
    );
    let mob_id = meerkat_mob::MobId::from(mob);
    let viewer = MobMcpState::new_in_memory_as(MobControlPrincipal::External(
        meerkat_core::auth::PrincipalId::new("viewer").expect("principal id"),
    ));
    let handle = owner.handle_for(&mob_id).await.expect("the owner's handle");
    viewer.mob_insert_handle(mob_id, handle).await;

    let member = raw(&json!({ "mob_id": mob, "agent_identity": "nobody" }));
    let by_owner = handle_release_member(Some(RpcId::Num(2)), Some(&member), &owner).await;
    let denied = handle_release_member(Some(RpcId::Num(3)), Some(&member), &viewer).await;
    let granted = handle_grant_scopes(
        Some(RpcId::Num(4)),
        Some(&raw(
            &json!({ "mob_id": mob, "principal": "viewer", "scopes": ["retire"] }),
        )),
        &owner,
    )
    .await;
    let after_grant = handle_release_member(Some(RpcId::Num(5)), Some(&member), &viewer).await;
    println!(
        "ROW SCOPE | owner: {:?} | caller without the scope: {:?} | grant ok={} | caller with the retire scope: {:?}",
        refusal(&by_owner),
        refusal(&denied),
        granted.error.is_none(),
        refusal(&after_grant)
    );

    let scope_denied = meerkat_contracts::ErrorCode::ScopeDenied.jsonrpc_code();
    assert_eq!(
        refusal(&denied),
        Some((
            scope_denied,
            Some(json!({ "required": "retire", "presented": [] }))
        )),
        "a caller without the retire scope was not refused with the typed scope refusal"
    );
    assert!(
        granted.error.is_none(),
        "the owner's grant failed: {:?}",
        granted.error
    );
    // The member is one the mob does not hold, so the owner's call is an
    // error too: one that is not a scope refusal.
    let owners = refusal(&by_owner).expect("a release of a member the mob does not hold answers");
    assert_ne!(owners.0, scope_denied, "the owner was refused for a scope");
    assert_eq!(
        refusal(&after_grant),
        Some(owners),
        "with the retire scope the caller is not answered as the owner is"
    );
}
