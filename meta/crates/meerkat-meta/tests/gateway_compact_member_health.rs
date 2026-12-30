//! `meta/compact_member` on a fresh persistent gateway keeps the identity
//! healthy.
//!
//! The shipped `rpc_gateway --persistent` binary runs over a new state
//! directory with a roster provider and a loopback chat-completions model
//! that reports a provider input cost above the verb's floor on every
//! request. One identity takes three turns; the operator verb then forces one
//! compaction. The identity must stay active on its session: the verb reports
//! the compaction applied, the next turn completes and reaches the model with
//! the compacted transcript, and after a restart the identity resumes that
//! session, still compacted.
//!
//! A second row kills the gateway while the verb's temporary threshold is on
//! the identity's seat: the loopback model holds the first request the
//! maintenance turn sends, and the process is killed there. The state
//! directory's metadata store then lists one record of that threshold. A
//! gateway started over the same directory runs the maintenance turn the
//! killed call left, its compaction included, and takes the threshold off at
//! the first delivery that finds the member without work: the identity is
//! seated once more, the turns after it run without a compaction, and the
//! record is gone.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const MOB_ID: &str = "compact-member-health";
const MODEL: &str = "compact-member-health-model";
const IDENTITY: &str = "agent:compacted";
const FIRST_TURN_TEXT: &str = "FIRST-TURN describe the release checklist";
const AFTER_VERB_TEXT: &str = "AFTER-VERB what is left to do";
const AFTER_RESTART_TEXT: &str = "AFTER-RESTART summarize the open items";
const COMPACTED_MARKER: &str = "[Context compacted]";

/// The provider input cost the loopback model reports for every request:
/// above the verb's floor, far below the auto-compaction threshold.
const REPORTED_PROMPT_TOKENS: u64 = 5_000;
const COMPACTION_FLOOR_TOKENS: u64 = 256;
const AUTO_COMPACT_THRESHOLD: u64 = 1_000_000;

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const VERB_TIMEOUT: Duration = Duration::from_mins(3);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);

fn mob_config() -> String {
    format!(
        r#"
[mob]
id = "{MOB_ID}"

[profiles.specialist]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.specialist.tools]
comms = true
"#
    )
}

fn realm_binding(realm: &str) -> String {
    format!(
        r#"
[realm."{realm}"]
default_binding = "loop"

[realm."{realm}".backend.loop]
provider = "self_hosted"
backend_kind = "self_hosted"

[realm."{realm}".auth.loop]
provider = "self_hosted"
auth_method = "none"
source = {{ kind = "platform_default" }}

[realm."{realm}".binding.loop]
backend_profile = "loop"
auth_profile = "loop"
default_model = "{MODEL}"
provider_default = true
"#
    )
}

fn host_config_text(base_url: &str) -> String {
    let mut config = format!(
        r#"
[self_hosted]
default_model = "{MODEL}"

[self_hosted.servers.loop]
base_url = "{base_url}"

[self_hosted.models."{MODEL}"]
server = "loop"
remote_model = "{MODEL}"
display_name = "Compact member health test model"
family = "{MODEL}"
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{MOB_ID}")));
    config
}

fn roster_spec() -> Value {
    json!({
        "identity": IDENTITY,
        "profile": "specialist",
        "addressability": "addressable",
        "display_name": null,
        "labels": {},
        "context": null,
        "additional_instructions": []
    })
}

// ---------------------------------------------------------------------------
// Loopback model
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ModelLog {
    requests: Vec<Value>,
    /// While set, a request waits here once it is logged, until the row
    /// releases it or the gateway that sent it is gone.
    hold: Option<Arc<tokio::sync::Notify>>,
    /// The requests that reached the hold.
    held: usize,
}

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

/// The messages of one request that carry `marker`.
fn messages_with(request: &Value, marker: &str) -> usize {
    request["messages"]
        .as_array()
        .map(|messages| {
            messages
                .iter()
                .filter(|message| message_text(message).contains(marker))
                .count()
        })
        .unwrap_or_default()
}

async fn chat_completions(
    axum::extract::State(log): axum::extract::State<Arc<Mutex<ModelLog>>>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let hold = {
        let mut log = log.lock().unwrap();
        log.requests.push(request);
        let hold = log.hold.clone();
        if hold.is_some() {
            log.held += 1;
        }
        hold
    };
    if let Some(hold) = hold {
        hold.notified().await;
    }
    let payload = format!(
        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"ok\"}}}}]}}\n\n\
         data: {{\"choices\":[{{\"finish_reason\":\"stop\"}}],\
         \"usage\":{{\"prompt_tokens\":{REPORTED_PROMPT_TOKENS},\"completion_tokens\":1}}}}\n\n\
         data: [DONE]\n\n"
    );
    ([("content-type", "text/event-stream")], payload)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

fn start_model(log: Arc<Mutex<ModelLog>>) -> String {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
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
                .with_state(log);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind loopback model");
            tx.send(listener.local_addr().expect("model address"))
                .expect("report model address");
            axum::serve(listener, app)
                .await
                .expect("serve loopback model");
        });
    });
    let address = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("loopback model address");
    format!("http://{address}")
}

/// The first request after `from` that carries `text`: the one that answered
/// the turn which sent it.
fn request_carrying(log: &Mutex<ModelLog>, from: usize, text: &str) -> Value {
    let log = log.lock().unwrap();
    log.requests[from..]
        .iter()
        .find(|request| messages_with(request, text) > 0)
        .cloned()
        .unwrap_or_else(|| panic!("no model request after #{from} carried {text:?}"))
}

// ---------------------------------------------------------------------------
// Child gateway process
// ---------------------------------------------------------------------------

struct Gateway {
    label: String,
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    next_id: u64,
}

impl Gateway {
    fn start(label: &str) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .env_remove("RUST_LOG")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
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
        let mut child = command.spawn().expect("spawn rpc_gateway --persistent");
        let stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        let child_stderr = child.stderr.take().expect("gateway stderr");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&stderr);
        thread::spawn(move || {
            for line in BufReader::new(child_stderr).lines() {
                let Ok(line) = line else { break };
                let Ok(mut sink) = sink.lock() else { break };
                if sink.len() < 4_000 {
                    sink.push(line);
                }
            }
        });
        Self {
            label: label.to_string(),
            child,
            stdin: Some(stdin),
            lines: rx,
            stderr,
            next_id: 0,
        }
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(stdin, "{}", serde_json::to_string(value).expect("encode"))
            .expect("write request");
        stdin.flush().expect("flush request");
    }

    fn stderr_tail(&self) -> String {
        let Ok(sink) = self.stderr.lock() else {
            return "[stderr unavailable]".to_string();
        };
        let start = sink.len().saturating_sub(60);
        format!(
            "--- [{}] gateway stderr (last {} lines) ---\n{}",
            self.label,
            sink.len() - start,
            sink[start..].join("\n")
        )
    }

    fn request(&mut self, method: &str, params: Value, deadline: Duration) -> Value {
        self.next_id += 1;
        let id = format!("{}-{}", self.label, self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let start = Instant::now();
        loop {
            let Some(remaining) = deadline.checked_sub(start.elapsed()) else {
                panic!(
                    "[{}] no response to {method} within {deadline:?}\n{}",
                    self.label,
                    self.stderr_tail()
                );
            };
            let Ok(line) = self.lines.recv_timeout(remaining) else {
                panic!(
                    "[{}] no response to {method} within {deadline:?}\n{}",
                    self.label,
                    self.stderr_tail()
                );
            };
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

    fn call(&mut self, method: &str, params: Value) -> Value {
        let response = self.request(method, params, RPC_TIMEOUT);
        assert!(
            response.get("error").is_none(),
            "[{}] {method} failed: {response}\n{}",
            self.label,
            self.stderr_tail()
        );
        response["result"].clone()
    }

    /// Send a request and do not wait for its answer.
    fn send_unanswered(&mut self, method: &str, params: Value) {
        self.next_id += 1;
        let id = format!("{}-{}", self.label, self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
    }

    /// Kill the gateway process where it stands, as a host's failure does.
    fn kill(&mut self) {
        self.child.kill().expect("kill the gateway");
        self.child.wait().expect("reap the killed gateway");
        drop(self.stdin.take());
    }

    /// The generation of Core's last binding of the identity.
    fn generation(&mut self) -> u64 {
        let status = self.status();
        status["generation"]
            .as_u64()
            .unwrap_or_else(|| panic!("[{}] the identity has no generation: {status}", self.label))
    }

    fn answer_callback(&mut self, message: &Value) {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return;
        };
        let Some(id) = message.get("id").cloned() else {
            return;
        };
        match method {
            "callback/roster_provider/roster" => {
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": [roster_spec()] }));
            }
            other if other.starts_with("callback/") => panic!(
                "[{}] unexpected host callback {other}: this harness provides only a roster",
                self.label
            ),
            _ => {}
        }
    }

    fn pump(&mut self) {
        while let Ok(line) = self.lines.try_recv() {
            if let Ok(message) = serde_json::from_str::<Value>(line.trim()) {
                self.answer_callback(&message);
            }
        }
    }

    fn wait_for_exit(&mut self, deadline: Duration) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("poll gateway exit") {
                return status;
            }
            if start.elapsed() >= deadline {
                let tail = self.stderr_tail();
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!(
                    "[{}] gateway did not exit within {deadline:?}\n{tail}",
                    self.label
                );
            }
            self.pump();
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn shutdown_and_reap(&mut self) {
        let response = self.request("meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        gateway_shutdown::assert_persistent_shutdown_completed(
            &response,
            &format!("[{}] shutdown\n{}", self.label, self.stderr_tail()),
        );
        drop(self.stdin.take());
        let status = self.wait_for_exit(EXIT_TIMEOUT);
        assert!(
            status.success(),
            "[{}] gateway exited with {status}\n{}",
            self.label,
            self.stderr_tail()
        );
    }

    fn status(&mut self) -> Value {
        self.call("meta/status_identity", json!({ "identity": IDENTITY }))
    }

    /// One tracked turn, waited until it ends: the wait's answer.
    fn turn_end(&mut self, text: &str) -> Value {
        let sent = self.call(
            "meta/send",
            json!({ "identity": IDENTITY, "content": text, "track_turn": true }),
        );
        let ticket = sent["turn"]["ticket"]
            .as_str()
            .unwrap_or_else(|| panic!("[{}] untracked turn: {sent}", self.label))
            .to_string();
        self.request(
            "meta/wait_for_turn",
            json!({ "identity": IDENTITY, "ticket": ticket, "timeout_ms": 90_000 }),
            Duration::from_mins(2),
        )
    }

    /// One tracked turn, waited until it completes.
    fn turn(&mut self, text: &str) {
        let waited = self.turn_end(text);
        assert_eq!(
            waited["result"]["state"],
            json!("completed"),
            "[{}] the turn {text:?} must complete: {waited}\n{}",
            self.label,
            self.stderr_tail()
        );
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn boot(label: &str, state: &Path, host_config: &Path) -> Gateway {
    let mut gateway = Gateway::start(label);
    let response = gateway.request(
        "meta/init",
        json!({
            "persistent_state": state,
            "mob_config": mob_config(),
            "has_roster_provider": true,
            "runtime_options": {
                "meerkat_config_path": host_config,
                "identity_bootstrap_mode": { "mode": "eager_materialize" },
                "compaction": {
                    "auto_compact_threshold": AUTO_COMPACT_THRESHOLD,
                    "recent_turn_budget": 1
                }
            }
        }),
        INIT_TIMEOUT,
    );
    assert!(
        response.get("error").is_none(),
        "[{label}] init failed: {response}\n{}",
        gateway.stderr_tail()
    );
    gateway
}

/// The identity is active on `session`.
fn assert_active_on(gateway: &mut Gateway, session: &str, when: &str) {
    let status = gateway.status();
    assert_eq!(
        status["state"],
        json!("active"),
        "[{}] {when}: the identity must stay active: {status}\n{}",
        gateway.label,
        gateway.stderr_tail()
    );
    assert_eq!(
        status["session_id"],
        json!(session),
        "[{}] {when}: the identity must keep its session: {status}",
        gateway.label
    );
}

/// The request that answered the turn which sent `text` carries the
/// compaction summary and no longer carries the first turn's prompt.
fn assert_turn_saw_the_compacted_transcript(log: &Mutex<ModelLog>, from: usize, text: &str) {
    let request = request_carrying(log, from, text);
    assert!(
        messages_with(&request, COMPACTED_MARKER) > 0,
        "the turn {text:?} must reach the model with the compaction summary: {request}"
    );
    assert_eq!(
        messages_with(&request, FIRST_TURN_TEXT),
        0,
        "the turn {text:?} must not carry the compacted-away first turn: {request}"
    );
}

#[test]
fn compact_member_on_a_fresh_gateway_keeps_the_identity_healthy() {
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let scratch = tempfile::tempdir().expect("scratch dir");
    let state = scratch.path().join("state");
    let host_config = scratch.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    let mut gateway = boot("boot-1", &state, &host_config);
    gateway.turn(FIRST_TURN_TEXT);
    gateway.turn("SECOND-TURN list the blockers");
    gateway.turn("THIRD-TURN name the owners");
    let session = gateway.status()["session_id"]
        .as_str()
        .expect("the identity has a session after three turns")
        .to_string();

    let response = gateway.request(
        "meta/compact_member",
        json!({
            "identity": IDENTITY,
            "floor_tokens": COMPACTION_FLOOR_TOKENS,
            "timeout_ms": 60_000
        }),
        VERB_TIMEOUT,
    );
    assert!(
        response.get("error").is_none(),
        "compact_member must succeed on a fresh gateway: {response}\n{}",
        gateway.stderr_tail()
    );
    let result = &response["result"];
    assert_eq!(result["compaction_applied"], json!(true), "{result}");
    let before = result["messages_before"].as_u64().expect("messages_before");
    let after = result["messages_after"].as_u64().expect("messages_after");
    assert!(
        after < before,
        "the compaction must shrink the transcript: {result}"
    );
    assert_active_on(&mut gateway, &session, "after compact_member");

    let from = log.lock().unwrap().requests.len();
    gateway.turn(AFTER_VERB_TEXT);
    assert_turn_saw_the_compacted_transcript(&log, from, AFTER_VERB_TEXT);
    assert_active_on(&mut gateway, &session, "after the next turn");
    gateway.shutdown_and_reap();

    let mut gateway = boot("boot-2", &state, &host_config);
    assert_active_on(&mut gateway, &session, "after a restart");
    let from = log.lock().unwrap().requests.len();
    gateway.turn(AFTER_RESTART_TEXT);
    assert_turn_saw_the_compacted_transcript(&log, from, AFTER_RESTART_TEXT);
    gateway.shutdown_and_reap();
}

/// The metadata database a persistent gateway keeps under `state`.
fn metadata_db(state: &Path) -> std::path::PathBuf {
    let mut pending = vec![state.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("read a state directory") {
            let path = entry.expect("a state directory entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path
                .file_name()
                .is_some_and(|name| name == "meta_metadata.sqlite3")
            {
                return path;
            }
        }
    }
    panic!(
        "no metadata database under the state directory {}",
        state.display()
    )
}

/// (identity, threshold) of every record of a temporary compaction
/// threshold the gateway's metadata store under `state` lists for the mob.
/// Read while no gateway runs over the directory.
fn recorded_thresholds(state: &Path) -> Vec<(String, u64)> {
    use meerkat_meta::PersistentMetadataStore as _;
    let store = meerkat_meta::SqliteMetadataStore::open(metadata_db(state))
        .expect("open the gateway's metadata store");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime for the store read");
    // The record type is named through the crate root, as a host with a
    // store of its own names it.
    let records: Vec<meerkat_meta::CompactionFloorRecord> = runtime
        .block_on(store.compaction_floor_records(MOB_ID))
        .expect("the compaction floor records list");
    records
        .into_iter()
        .map(|record| (record.identity, record.floor.get()))
        .collect()
}

/// A gateway that is killed while `meta/compact_member` has its temporary
/// threshold on the identity's seat leaves a threshold the next gateway
/// takes off. The loopback model holds the first request the maintenance
/// turn sends, and the gateway process is killed at that point: between the
/// call's two rebuilds, with the member seated on the threshold. The state
/// directory's metadata store lists one record, for the identity and the
/// threshold.
///
/// A gateway started over the same directory keeps the identity active on
/// its session and runs the maintenance turn the killed call left, its
/// compaction included: the first delivery after the start reaches the
/// model with the compaction's summary, which the killed gateway never
/// received. The first delivery that finds the member without work seats it
/// once more, without the threshold: the four turns after it ask the model
/// once each, so no compaction runs, the identity is not seated again, and
/// the store lists no record once the gateway has stopped.
///
/// RED without the read of a stopped gateway's records: the identity is not
/// seated again by any delivery.
#[test]
fn a_gateway_killed_inside_compact_member_leaves_a_threshold_the_next_gateway_takes_off() {
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let scratch = tempfile::tempdir().expect("scratch dir");
    let state = scratch.path().join("state");
    let host_config = scratch.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    let mut gateway = boot("kill-1", &state, &host_config);
    gateway.turn(FIRST_TURN_TEXT);
    gateway.turn("SECOND-TURN list the blockers");
    gateway.turn("THIRD-TURN name the owners");
    let session = gateway.status()["session_id"]
        .as_str()
        .expect("the identity has a session after three turns")
        .to_string();

    // The model holds the next request it gets: the first one of the verb's
    // maintenance turn, which runs on the seat with the threshold.
    let hold = Arc::new(tokio::sync::Notify::new());
    log.lock().unwrap().hold = Some(Arc::clone(&hold));
    gateway.send_unanswered(
        "meta/compact_member",
        json!({
            "identity": IDENTITY,
            "floor_tokens": COMPACTION_FLOOR_TOKENS,
            "timeout_ms": 60_000
        }),
    );
    let asked = Instant::now();
    while log.lock().unwrap().held == 0 {
        assert!(
            asked.elapsed() < VERB_TIMEOUT,
            "the maintenance turn must reach the model within {VERB_TIMEOUT:?}\n{}",
            gateway.stderr_tail()
        );
        gateway.pump();
        thread::sleep(Duration::from_millis(25));
    }
    gateway.kill();
    log.lock().unwrap().hold = None;
    hold.notify_waiters();
    drop(gateway);

    assert_eq!(
        recorded_thresholds(&state),
        vec![(IDENTITY.to_string(), COMPACTION_FLOOR_TOKENS)],
        "(identity, threshold) of each record the killed gateway's metadata store lists"
    );

    let at_restart = log.lock().unwrap().requests.len();
    let mut gateway = boot("kill-2", &state, &host_config);
    assert_active_on(&mut gateway, &session, "after the kill and a restart");
    let seated = gateway.generation();
    // Deliveries until one finds the member without work: that one seats
    // the identity once more, without the threshold.
    let mut delivered = Vec::new();
    while gateway.generation() == seated {
        assert!(
            delivered.len() < 4,
            "no delivery of {} seated the identity again, so the threshold is still on its \
             seat; (model requests, end) of each delivery: {delivered:?}\n{}",
            delivered.len(),
            gateway.stderr_tail()
        );
        let from = log.lock().unwrap().requests.len();
        let end = gateway.turn_end(&format!("AFTER-KILL turn {}", delivered.len()));
        let asked = log.lock().unwrap().requests.len() - from;
        delivered.push((asked, end["result"]["state"].clone()));
    }
    let reseated = gateway.generation();
    assert_eq!(
        reseated,
        seated + 1,
        "the removal seats the identity exactly once more; (model requests, end) of each \
         delivery before it: {delivered:?}"
    );
    assert!(
        delivered.iter().all(|(_, end)| end == &json!("completed")),
        "every delivery after the start completes; (model requests, end) of each: {delivered:?}\n{}",
        gateway.stderr_tail()
    );
    // The compaction the killed call asked for was carried out by this
    // gateway: the killed one never received the summary.
    assert_turn_saw_the_compacted_transcript(&log, at_restart, "AFTER-KILL turn 0");

    let mut asked_per_turn = Vec::new();
    for turn in 0..4 {
        let from = log.lock().unwrap().requests.len();
        gateway.turn(&format!("SETTLED turn {turn}"));
        asked_per_turn.push(log.lock().unwrap().requests.len() - from);
    }
    assert_eq!(
        (asked_per_turn, gateway.generation()),
        (vec![1, 1, 1, 1], reseated),
        "(the model requests of each of four turns after the removal: one each, so no \
         compaction ran; the identity's generation: not seated again)"
    );
    assert_active_on(&mut gateway, &session, "after the removal");
    gateway.shutdown_and_reap();

    assert_eq!(
        recorded_thresholds(&state),
        Vec::<(String, u64)>::new(),
        "(identity, threshold) of each record the metadata store lists after the removal"
    );
}
