//! Console sends across real process crashes, from two authenticated
//! principals who use the same idempotency key.
//!
//! Each boot is the shipped `rpc_gateway --persistent` binary over one state
//! directory, with the console served over HTTP under JWT auth, built with
//! the `console-test-faults` feature so a boot can abort at an exact point:
//!
//! - boot A dies after user 1's send is durably accepted and before anything
//!   is submitted (`after_console_reserve`);
//! - boot B dies after user 2's send (same key as user 1's) was admitted
//!   natively and before its frame recorded the delivery
//!   (`after_console_admission`);
//! - boot C serves both users again, with a scheduler wake for the same
//!   identity in between.
//!
//! The model is a loopback chat-completions server run by this test. It
//! records every request, so what reached the model is counted exactly.

#![cfg(feature = "console-test-faults")]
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

const MOB_ID: &str = "console-send-recovery-process";
const MODEL: &str = "console-recovery-test";
const IDENTITY: &str = "agent:specialist";
const SECRET: &str = "console-recovery-signing-key-with-enough-bytes";
const ISSUER: &str = "http://127.0.0.1/meta-gateway";
const AUDIENCE: &str = "persistent-gateway";
const U1_EMAIL: &str = "user-one@example.com";
const U2_EMAIL: &str = "user-two@example.com";
const SHARED_KEY: &str = "shared-key-1";
const U1_TEXT: &str = "U1-ALPHA please check the deploy";
const U2_TEXT: &str = "U2-BETA please check the billing";
const SCHEDULED_TEXT: &str = "SCHEDULED-WAKE run the nightly check";
const U1_PRIVATE_TEXT: &str = "U1-PRIVATE draft the summary";
const U2_GAMMA_TEXT: &str = "U2-GAMMA review the alerts";
const SAME_BODY_TEXT: &str = "SAME-BODY rotate the on-call schedule";
const FINAL_TEXT: &str = "FINAL-CHECK list what you were asked";

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const SETTLE_TIMEOUT: Duration = Duration::from_mins(2);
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
display_name = "Console recovery test model"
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

fn token(subject: &str, email: &str) -> String {
    jsonwebtoken::encode(
        &jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256),
        &json!({
            "iss": ISSUER,
            "aud": AUDIENCE,
            "sub": subject,
            "email": email,
            "exp": chrono::Utc::now().timestamp() + 3600,
        }),
        &jsonwebtoken::EncodingKey::from_secret(SECRET.as_bytes()),
    )
    .expect("sign console token")
}

// ---------------------------------------------------------------------------
// Loopback model
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ModelLog {
    requests: Vec<Value>,
    /// Whether the one request that asks to be held ([`HOLD_ONCE`]) was.
    held: bool,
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

fn last_message_text(request: &Value) -> String {
    request["messages"]
        .as_array()
        .and_then(|all| all.last())
        .map(message_text)
        .unwrap_or_default()
}

/// The messages of one request that carry `marker`. The model only ever
/// answers "ok", so every carrier is an input the identity received.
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

/// A user message that holds this marker asks the model for one tool call:
/// `CALL-TOOL <tool name> <JSON arguments>`.
const CALL_TOOL: &str = "CALL-TOOL ";

/// The tool call the last message of `request` asks for, if it is a user
/// message that holds [`CALL_TOOL`]: the tool's name and its arguments.
fn scripted_call(request: &Value) -> Option<(String, Value)> {
    let last = request["messages"].as_array()?.last()?;
    if last["role"] != "user" {
        return None;
    }
    let text = message_text(last);
    let rest = &text[text.find(CALL_TOOL)? + CALL_TOOL.len()..];
    let (name, arguments) = rest.split_once(' ')?;
    let arguments = serde_json::Deserializer::from_str(arguments)
        .into_iter::<Value>()
        .next()?
        .ok()?;
    Some((name.to_string(), arguments))
}

/// The first request whose last message holds this marker is not answered
/// while its gateway lives: its run is in flight when the gateway dies.
/// Every later request with the marker is answered at once.
const HOLD_ONCE: &str = "HOLD-ONCE";

async fn chat_completions(
    axum::extract::State(log): axum::extract::State<Arc<Mutex<ModelLog>>>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let call = scripted_call(&request);
    let asks_hold = last_message_text(&request).contains(HOLD_ONCE);
    let (number, hold) = {
        let mut log = log.lock().unwrap();
        let hold = asks_hold && !log.held;
        log.held |= hold;
        log.requests.push(request);
        (log.requests.len(), hold)
    };
    if hold {
        tokio::time::sleep(Duration::from_mins(10)).await;
    }
    let payload = match call {
        Some((name, arguments)) => {
            let delta = json!({ "choices": [{ "delta": { "tool_calls": [{
                "index": 0,
                "id": format!("call_scripted_{number}"),
                "type": "function",
                "function": { "name": name, "arguments": arguments.to_string() },
            }] } }] });
            format!(
                "data: {delta}\n\n\
                 data: {{\"choices\":[{{\"finish_reason\":\"tool_calls\"}}],\
                 \"usage\":{{\"prompt_tokens\":1,\"completion_tokens\":1}}}}\n\n\
                 data: [DONE]\n\n"
            )
        }
        None => concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"stop\"}],",
            "\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string(),
    };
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

/// Poll `condition` until it holds or `deadline` passes; `false` on timeout.
fn eventually(deadline: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if condition() {
            return true;
        }
        if start.elapsed() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(100));
    }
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
    http_base_url: String,
}

impl Gateway {
    fn start(label: &str, fault: Option<&str>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .env_remove("RUST_LOG")
            .env_remove("META_CONSOLE_FAULT")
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
        if let Some(point) = fault {
            command.env("META_CONSOLE_FAULT", point);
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
            http_base_url: String::new(),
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

    /// The identity's session, once its materialization has bound one.
    fn session_id(&mut self) -> String {
        let start = Instant::now();
        loop {
            let status = self.call("meta/status_identity", json!({ "identity": IDENTITY }));
            if let Some(session) = status["session_id"].as_str() {
                return session.to_string();
            }
            assert!(
                start.elapsed() < SETTLE_TIMEOUT,
                "[{}] the identity never bound a session: {status}\n{}",
                self.label,
                self.stderr_tail()
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_mins(1))
            .build()
            .expect("HTTP client")
    }

    /// `POST {base}{path}` as `bearer`: the HTTP status and JSON body, or
    /// `None` when the gateway went away before answering.
    fn http(&self, path: &str, bearer: &str, body: &Value) -> Option<(u16, Value)> {
        let response = Self::client()
            .post(format!("{}{}", self.http_base_url, path))
            .bearer_auth(bearer)
            .json(body)
            .send()
            .ok()?;
        let status = response.status().as_u16();
        Some((status, response.json().unwrap_or(Value::Null)))
    }

    /// One console JSON-RPC call over HTTP as `bearer`: the whole response.
    fn console_rpc(&self, bearer: &str, method: &str, params: Value) -> Option<Value> {
        self.http(
            "/console/rpc",
            bearer,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
        )
        .map(|(_, body)| body)
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn boot(label: &str, state: &Path, host_config: &Path, fault: Option<&str>) -> Gateway {
    boot_as(label, state, host_config, fault, false)
}

/// [`boot`], as a candidate launch when `candidate`
/// (`runtime_options.mob_composition.authority = "candidate"`).
fn boot_as(
    label: &str,
    state: &Path,
    host_config: &Path,
    fault: Option<&str>,
    candidate: bool,
) -> Gateway {
    let more = if candidate {
        json!({ "mob_composition": { "authority": "candidate" } })
    } else {
        json!({})
    };
    boot_with(label, state, host_config, fault, &more)
}

/// [`boot`], with the runtime options of `more` beside the launch's own.
fn boot_with(
    label: &str,
    state: &Path,
    host_config: &Path,
    fault: Option<&str>,
    more: &Value,
) -> Gateway {
    let mut gateway = Gateway::start(label, fault);
    let mut runtime_options = json!({
        "meerkat_config_path": host_config,
        "identity_bootstrap_mode": { "mode": "eager_materialize" },
        "http_listen": "127.0.0.1:0",
        "auth_config": {
            "provider": "jwt",
            "shared_secret": SECRET,
            "email_allowlist": [U1_EMAIL, U2_EMAIL]
        }
    });
    for (option, value) in more.as_object().into_iter().flatten() {
        runtime_options[option.as_str()] = value.clone();
    }
    let response = gateway.request(
        "meta/init",
        json!({
            "persistent_state": state,
            "mob_config": mob_config(),
            "has_roster_provider": true,
            "runtime_options": runtime_options
        }),
        INIT_TIMEOUT,
    );
    assert!(
        response.get("error").is_none(),
        "[{label}] init failed: {response}\n{}",
        gateway.stderr_tail()
    );
    gateway.http_base_url = response["result"]["http_base_url"]
        .as_str()
        .expect("HTTP base URL")
        .trim_end_matches('/')
        .to_string();
    gateway
}

fn send_body(text: &str, key: &str) -> Value {
    json!({
        "identity": IDENTITY,
        "content": text,
        "origin": "console",
        "idempotency_key": key,
        "handling_mode": "queue"
    })
}

fn recover_params(key: &str) -> Value {
    json!({ "identity": IDENTITY, "origin": "console", "idempotency_key": key })
}

fn assert_died_at(gateway: &mut Gateway, point: &str) {
    let status = gateway.wait_for_exit(SETTLE_TIMEOUT);
    assert!(
        !status.success(),
        "[{}] must die at the fault point: {status}\n{}",
        gateway.label,
        gateway.stderr_tail()
    );
    let tail = gateway.stderr_tail();
    assert!(
        tail.contains(&format!("console fault point {point}")),
        "[{}] died somewhere else\n{tail}",
        gateway.label
    );
}

/// The statuses of the console sends the Console store under `state`
/// holds, in order, read once the gateway exited.
fn send_frame_statuses(state: &Path) -> Vec<String> {
    let connection = rusqlite::Connection::open_with_flags(
        state.join("meta_console.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the Console store read-only");
    let mut statement = connection
        .prepare(
            "SELECT status FROM console_frames \
             WHERE kind = 'user_input' AND source_kind = 'send' ORDER BY cursor_seq",
        )
        .expect("prepare the send query");
    statement
        .query_map([], |row| row.get(0))
        .expect("query the sends")
        .collect::<Result<Vec<String>, _>>()
        .expect("read the sends")
}

/// A candidate launch settles no console send at startup. User 2's send is
/// admitted natively, and the process dies before its frame records the
/// delivery. A candidate launch over the same state leaves the send
/// unsettled (its startup census counts it) and refuses the recovery that
/// would settle it. The authoritative launch that follows settles it
/// delivered at its startup.
#[test]
fn a_candidate_startup_leaves_an_interrupted_console_send_for_the_authoritative_launch() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let u2 = token("user-two-subject", U2_EMAIL);

    // Boot A: user 2's send is admitted natively, then the process dies
    // before its frame records the delivery.
    let mut boot_a = boot(
        "interrupted-a",
        state.path(),
        &host_config,
        Some("after_console_admission"),
    );
    let _ = boot_a.console_rpc(&u2, "meta/console/send", send_body(U2_TEXT, SHARED_KEY));
    assert_died_at(&mut boot_a, "after_console_admission");
    drop(boot_a);
    let unsettled = send_frame_statuses(state.path());
    assert!(
        unsettled.len() == 1 && unsettled[0] != "delivered",
        "the send stays unsettled: {unsettled:?}"
    );

    // Boot B, a candidate: its startup settles nothing, and its Console
    // refuses the recovery.
    let mut candidate = boot_as("interrupted-b", state.path(), &host_config, None, true);
    let census = eventually(SETTLE_TIMEOUT, || {
        candidate.stderr.lock().is_ok_and(|lines| {
            lines.iter().any(|line| {
                line.contains("candidate launch census") && line.contains("unsettled=1")
            })
        })
    });
    assert!(
        census,
        "the candidate's startup census counts the send\n{}",
        candidate.stderr_tail()
    );
    let refused = candidate
        .http("/console/send/recover", &u2, &recover_params(SHARED_KEY))
        .expect("the candidate answers");
    assert_eq!(
        (refused.0, refused.1["error"].clone()),
        (409, json!("candidate_launch")),
        "{refused:?}"
    );
    candidate.shutdown_and_reap();
    drop(candidate);
    assert_eq!(
        send_frame_statuses(state.path()),
        unsettled,
        "the candidate leaves the send unsettled"
    );

    // Boot C, authoritative: its startup settles the send delivered.
    let mut boot_c = boot("interrupted-c", state.path(), &host_config, None);
    let (status, recovered) = boot_c
        .http("/console/send/recover", &u2, &recover_params(SHARED_KEY))
        .expect("the recovery answers");
    assert_eq!(
        (
            status,
            recovered["status"].clone(),
            recovered["native"]["state"].clone()
        ),
        (200, json!("delivered"), json!("admitted")),
        "{recovered}"
    );
    boot_c.shutdown_and_reap();
}

/// Frame kinds a turn leaves in the Console store that retention removes
/// once they are old, as a condition on a row of that store. A sample of
/// the kinds the rule names, not the rule.
const REMOVED_BY_RETENTION: &str = "kind IN ('text_delta', 'text_complete', 'run_started', \
     'run_completed', 'turn_started', 'turn_completed', 'runtime_notice_snapshot', \
     'assistant_history_snapshot')";

/// One number read from the Console store under `state`. None while the
/// store cannot be read.
fn console_store_number(state: &Path, sql: &str) -> Option<i64> {
    let connection = rusqlite::Connection::open_with_flags(
        state.join("meta_console.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    connection.query_row(sql, [], |row| row.get(0)).ok()
}

/// A frame of the Console store as a comparison holds it: its cursor, key,
/// time, kind, status, version and payload.
type ConsoleFrameRow = (i64, String, i64, String, String, i64, String);

/// The frames the Console store under `state` holds, in cursor order, read
/// once the gateway exited.
fn console_frame_rows(state: &Path) -> Vec<ConsoleFrameRow> {
    let connection = rusqlite::Connection::open_with_flags(
        state.join("meta_console.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the Console store read-only");
    let mut statement = connection
        .prepare(
            "SELECT cursor_seq, dedupe_key, timestamp_ms, kind, status, frame_version, \
             payload_json FROM console_frames ORDER BY cursor_seq",
        )
        .expect("prepare the frame query");
    statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        })
        .expect("query the frames")
        .collect::<Result<Vec<ConsoleFrameRow>, _>>()
        .expect("read the frames")
}

/// The number a candidate's census line gives for `would_remove`, once the
/// line is in `lines`.
fn census_would_remove(lines: &[String]) -> Option<i64> {
    let line = lines
        .iter()
        .find(|line| line.contains("candidate launch census") && line.contains("would_remove="))?;
    let number = line.split("would_remove=").nth(1)?;
    number
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

/// A launch that declares a console log retention removes the frames older
/// than it and keeps the send's record. A candidate launch over the same
/// state, with the same retention, removes none: its startup census counts
/// what the authoritative launch will remove, and every frame the store
/// held is there as it was when it exits, with no record of a run.
#[test]
fn a_console_log_retention_removes_old_frames_and_a_candidate_launch_removes_none() {
    const HOUR_MS: i64 = 60 * 60 * 1_000;
    const KEY: &str = "retention-key-1";
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let u1 = token("user-one-subject", U1_EMAIL);

    // Boot A declares no retention: a send runs a turn, and the log holds
    // the send's record and the turn's rows.
    let mut boot_a = boot("retention-a", state.path(), &host_config, None);
    let (status, sent) = boot_a
        .http("/console/send", &u1, &send_body(U1_TEXT, KEY))
        .expect("the send answers");
    assert_eq!(status, 200, "{sent}");
    assert!(
        eventually(SETTLE_TIMEOUT, || {
            boot_a
                .console_rpc(&u1, "meta/console/recover_send", recover_params(KEY))
                .is_some_and(|response| response["result"]["status"] == "delivered")
        }),
        "the send is delivered\n{}",
        boot_a.stderr_tail()
    );
    assert!(
        eventually(SETTLE_TIMEOUT, || model_saw(&log, "U1-ALPHA")),
        "the member's turn ran\n{}",
        boot_a.stderr_tail()
    );
    boot_a.shutdown_and_reap();
    drop(boot_a);

    // With the gateway stopped, every frame of the log is made two hours
    // older: older than the retention the next launches declare.
    let aged_before_ms = {
        let connection = rusqlite::Connection::open(state.path().join("meta_console.sqlite3"))
            .expect("open the Console store");
        connection
            .execute(
                "UPDATE console_frames SET timestamp_ms = timestamp_ms - ?1",
                [2 * HOUR_MS],
            )
            .expect("age the frames");
        connection
            .query_row(
                "SELECT MAX(timestamp_ms) + 1 FROM console_frames",
                [],
                |row| row.get::<_, i64>(0),
            )
            .expect("the newest aged frame")
    };
    let old_of_a_removed_kind = format!(
        "SELECT COUNT(*) FROM console_frames \
         WHERE timestamp_ms < {aged_before_ms} AND {REMOVED_BY_RETENTION}"
    );
    assert!(
        console_store_number(state.path(), &old_of_a_removed_kind).expect("read the store") > 0,
        "the turn left rows retention removes"
    );
    let sends = send_frame_statuses(state.path());
    assert_eq!(
        sends.len(),
        1,
        "the store holds the send's record: {sends:?}"
    );
    let held = console_frame_rows(state.path());

    // Boot B, a candidate with a retention of one hour: it counts and
    // removes nothing.
    let retention = json!({ "retention_ms": HOUR_MS });
    let mut candidate = boot_with(
        "retention-b",
        state.path(),
        &host_config,
        None,
        &json!({
            "mob_composition": { "authority": "candidate" },
            "console_log": retention
        }),
    );
    let mut would_remove = None;
    let census = eventually(SETTLE_TIMEOUT, || {
        would_remove = candidate
            .stderr
            .lock()
            .ok()
            .and_then(|lines| census_would_remove(&lines));
        would_remove.is_some()
    });
    assert!(
        census,
        "the candidate logs its census\n{}",
        candidate.stderr_tail()
    );
    let would_remove = would_remove.expect("asserted above");
    assert!(
        would_remove > 0,
        "the census counts frames the authoritative launch will remove"
    );
    candidate.shutdown_and_reap();
    drop(candidate);
    let recorded = "SELECT COUNT(*) FROM console_frames WHERE kind = 'console_log_pruned'";
    let after_candidate = console_frame_rows(state.path());
    for frame in &held {
        assert!(
            after_candidate.contains(frame),
            "the candidate removed or changed the frame {} ({})",
            frame.1,
            frame.3
        );
    }
    assert_eq!(
        console_store_number(state.path(), recorded),
        Some(0),
        "the candidate leaves no record of a run"
    );

    // Boot C, authoritative with the same retention: its first run removes
    // the old rows and leaves its record.
    let mut boot_c = boot_with(
        "retention-c",
        state.path(),
        &host_config,
        None,
        &json!({ "console_log": retention }),
    );
    assert!(
        eventually(SETTLE_TIMEOUT, || {
            console_store_number(state.path(), recorded).is_some_and(|records| records > 0)
        }),
        "the launch's first run leaves its record\n{}",
        boot_c.stderr_tail()
    );
    boot_c.shutdown_and_reap();
    drop(boot_c);
    assert_eq!(
        console_store_number(state.path(), &old_of_a_removed_kind),
        Some(0),
        "no row of a removed kind that is older than the retention is left"
    );
    assert_eq!(
        console_store_number(
            state.path(),
            "SELECT json_extract(payload_json, '$.removed') FROM console_frames \
             WHERE kind = 'console_log_pruned' ORDER BY cursor_seq LIMIT 1",
        ),
        Some(would_remove),
        "the record counts what the run removed, which is what the candidate counted"
    );
    let left: Vec<i64> = console_frame_rows(state.path())
        .into_iter()
        .map(|frame| frame.0)
        .collect();
    let gone = held.iter().filter(|frame| !left.contains(&frame.0)).count();
    assert_eq!(
        i64::try_from(gone).ok(),
        Some(would_remove),
        "as many of the frames the store held are gone"
    );
    assert_eq!(
        send_frame_statuses(state.path()),
        sends,
        "the send's record is kept as it was"
    );
}

#[test]
fn two_principals_one_key_and_two_crashes_deliver_each_send_exactly_once() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let u1 = token("user-one-subject", U1_EMAIL);
    let u2 = token("user-two-subject", U2_EMAIL);

    // Boot A: user 1's send is accepted, then the process dies before
    // anything is submitted.
    let mut boot_a = boot(
        "boot-a",
        state.path(),
        &host_config,
        Some("after_console_reserve"),
    );
    let session = boot_a.session_id();
    let lost = boot_a.http("/console/send", &u1, &send_body(U1_TEXT, SHARED_KEY));
    assert!(
        lost.is_none(),
        "boot A answered a send it should have died in: {lost:?}"
    );
    assert_died_at(&mut boot_a, "after_console_reserve");
    drop(boot_a);

    // Boot B: user 2 sends under the SAME key. It is a different send; it is
    // admitted natively, then the process dies before recording delivery.
    let mut boot_b = boot(
        "boot-b",
        state.path(),
        &host_config,
        Some("after_console_admission"),
    );
    assert_eq!(boot_b.session_id(), session, "one session lineage");
    let u2_first = boot_b.console_rpc(&u2, "meta/console/send", send_body(U2_TEXT, SHARED_KEY));
    if let Some(answer) = &u2_first {
        assert!(
            answer.get("error").is_none_or(Value::is_null),
            "user 2's send under the key user 1 used must be its own send: {answer}"
        );
    }
    assert_died_at(&mut boot_b, "after_console_admission");
    drop(boot_b);

    // Boot C: no fault.
    let mut boot_c = boot("boot-c", state.path(), &host_config, None);
    assert_eq!(boot_c.session_id(), session, "one session lineage");

    // A scheduler wake for the same identity, under the same key string.
    boot_c.call(
        "meta/dispatch",
        json!({
            "identity": IDENTITY,
            "dispatch_input": {
                "content": SCHEDULED_TEXT,
                "origin": "scheduler",
                "idempotency_key": SHARED_KEY,
                "correlation_id": "3b241101-e2bb-4255-8caf-4136c566a962"
            }
        }),
    );

    // User 2's admitted send settled at boot from native evidence (REST).
    let (status, u2_recovered) = boot_c
        .http("/console/send/recover", &u2, &recover_params(SHARED_KEY))
        .expect("u2 recovery answered");
    let u2_settled = status == 200
        && u2_recovered["status"] == "delivered"
        && u2_recovered["native"]["state"] == "admitted";

    // User 1's resend of the interrupted send dispatches it once.
    let u1_before = boot_c
        .console_rpc(&u1, "meta/console/recover_send", recover_params(SHARED_KEY))
        .expect("u1 recovery answered");
    let u1_absent_before = u1_before["result"]["native"]["state"] == "absent"
        && u1_before["result"]["status"] == "accepted";
    let (status, u1_resent) = boot_c
        .http("/console/send", &u1, &send_body(U1_TEXT, SHARED_KEY))
        .expect("u1 resend answered");
    assert_eq!(status, 200, "u1 resend: {u1_resent}");
    let u1_delivered = eventually(SETTLE_TIMEOUT, || {
        boot_c
            .console_rpc(&u1, "meta/console/recover_send", recover_params(SHARED_KEY))
            .is_some_and(|response| response["result"]["status"] == "delivered")
    });
    let u1_recovered = boot_c
        .console_rpc(&u1, "meta/console/recover_send", recover_params(SHARED_KEY))
        .expect("u1 recovery answered");

    // The two principals' sends under one key are two sends.
    assert_ne!(
        u1_recovered["result"]["input_frame_id"], u2_recovered["input_frame_id"],
        "{u1_recovered} {u2_recovered}"
    );
    assert_ne!(
        u1_recovered["result"]["interaction_id"], u2_recovered["interaction_id"],
        "{u1_recovered} {u2_recovered}"
    );
    assert_eq!(
        u1_resent["input_frame_id"], u1_recovered["result"]["input_frame_id"],
        "the resend replays user 1's own send"
    );
    if let Some(first) = &u2_first
        && first.get("result").is_some()
    {
        assert_eq!(
            first["result"]["input_frame_id"],
            u2_recovered["input_frame_id"]
        );
    }

    // User 2's resend replays its own settled send: nothing is dispatched.
    let u2_resend = boot_c
        .console_rpc(&u2, "meta/console/send", send_body(U2_TEXT, SHARED_KEY))
        .expect("u2 resend answered");
    assert_eq!(
        u2_resend["result"]["input_frame_id"], u2_recovered["input_frame_id"],
        "{u2_resend}"
    );

    // Same-principal replay and distinct-principal isolation on a key only
    // user 1 used.
    let private = boot_c
        .console_rpc(
            &u1,
            "meta/console/send",
            send_body(U1_PRIVATE_TEXT, "u1-only"),
        )
        .expect("u1 private send");
    let private_again = boot_c
        .console_rpc(
            &u1,
            "meta/console/send",
            send_body(U1_PRIVATE_TEXT, "u1-only"),
        )
        .expect("u1 private replay");
    assert_eq!(
        private["result"]["input_frame_id"], private_again["result"]["input_frame_id"],
        "{private} {private_again}"
    );
    assert_eq!(
        private["result"]["interaction_id"],
        private_again["result"]["interaction_id"]
    );

    // recover_send authorization: user 2 asking for user 1's key gets the
    // same not_found as a key nobody used, over RPC and over REST.
    let foreign_rpc = boot_c
        .console_rpc(&u2, "meta/console/recover_send", recover_params("u1-only"))
        .expect("foreign recovery answered");
    let missing_rpc = boot_c
        .console_rpc(
            &u2,
            "meta/console/recover_send",
            recover_params("never-used"),
        )
        .expect("missing recovery answered");
    assert_eq!(foreign_rpc["error"], missing_rpc["error"]);
    assert_eq!(foreign_rpc["error"]["data"]["kind"], "send_not_found");
    assert!(foreign_rpc.get("result").is_none_or(Value::is_null));
    let foreign_rest = boot_c
        .http("/console/send/recover", &u2, &recover_params("u1-only"))
        .expect("foreign REST recovery answered");
    let missing_rest = boot_c
        .http("/console/send/recover", &u2, &recover_params("never-used"))
        .expect("missing REST recovery answered");
    assert_eq!(foreign_rest, missing_rest);
    assert_eq!(foreign_rest.0, 404);
    assert_eq!(foreign_rest.1["error"], "send_not_found");
    // Neither the returned ids nor the key reach another principal's send.
    let by_ids = boot_c
        .console_rpc(
            &u2,
            "meta/console/recover_send",
            json!({
                "identity": IDENTITY,
                "origin": "console",
                "idempotency_key": "u1-only",
                "input_frame_id": private["result"]["input_frame_id"],
                "interaction_id": private["result"]["interaction_id"],
            }),
        )
        .expect("recovery by ids answered");
    assert_eq!(by_ids["error"]["code"], -32602, "{by_ids}");

    // User 2 under user 1's key, with its own body: its own new send.
    let gamma = boot_c
        .console_rpc(
            &u2,
            "meta/console/send",
            send_body(U2_GAMMA_TEXT, "u1-only"),
        )
        .expect("u2 send under u1's key");
    assert!(gamma.get("error").is_none_or(Value::is_null), "{gamma}");
    assert_ne!(
        gamma["result"]["input_frame_id"],
        private["result"]["input_frame_id"]
    );

    // The same body under the same key from both principals: two sends, so
    // neither receives the other's acceptance.
    let mine = boot_c
        .console_rpc(
            &u1,
            "meta/console/send",
            send_body(SAME_BODY_TEXT, "same-body"),
        )
        .expect("u1 same-body send");
    let theirs = boot_c
        .console_rpc(
            &u2,
            "meta/console/send",
            send_body(SAME_BODY_TEXT, "same-body"),
        )
        .expect("u2 same-body send");
    assert!(mine.get("error").is_none_or(Value::is_null), "{mine}");
    assert!(theirs.get("error").is_none_or(Value::is_null), "{theirs}");
    assert_ne!(
        mine["result"]["input_frame_id"], theirs["result"]["input_frame_id"],
        "{mine} {theirs}"
    );
    assert_ne!(
        mine["result"]["interaction_id"],
        theirs["result"]["interaction_id"]
    );

    // One more turn shows the whole transcript the identity holds.
    boot_c
        .console_rpc(&u1, "meta/console/send", send_body(FINAL_TEXT, "final"))
        .expect("final send");
    let final_seen = eventually(SETTLE_TIMEOUT, || {
        log.lock()
            .unwrap()
            .requests
            .iter()
            .any(|request| last_message_text(request).contains("FINAL-CHECK"))
    });
    assert!(final_seen, "the final turn never reached the model");
    let transcript = log
        .lock()
        .unwrap()
        .requests
        .iter()
        .rev()
        .find(|request| last_message_text(request).contains("FINAL-CHECK"))
        .cloned()
        .expect("final request");
    let count = |marker: &str| messages_with(&transcript, marker);
    let delivered_once = [
        ("U1-ALPHA", count("U1-ALPHA")),
        ("U2-BETA", count("U2-BETA")),
        ("SCHEDULED-WAKE", count("SCHEDULED-WAKE")),
        ("U1-PRIVATE", count("U1-PRIVATE")),
        ("U2-GAMMA", count("U2-GAMMA")),
    ];
    let same_body = count("SAME-BODY");
    let model_requests = log.lock().unwrap().requests.len();
    let session_after = boot_c.session_id();

    let evidence = format!(
        "u2_settled_at_boot={u2_settled} u1_absent_before_resend={u1_absent_before} \
         u1_delivered_after_resend={u1_delivered} transcript={delivered_once:?} \
         same_body_sends={same_body} model_requests={model_requests} session_unchanged={}",
        session_after == session
    );
    eprintln!("console send recovery evidence: {evidence}");
    assert!(
        u2_settled,
        "user 2's admitted send settles delivered: {evidence}"
    );
    assert!(
        u1_absent_before,
        "user 1's interrupted send was never admitted: {evidence}"
    );
    assert!(u1_delivered, "user 1's resend delivers it: {evidence}");
    assert!(
        delivered_once.iter().all(|(_, count)| *count == 1),
        "every send reaches the identity exactly once: {evidence}"
    );
    assert_eq!(
        same_body, 2,
        "one delivery per principal's send: {evidence}"
    );
    assert_eq!(session_after, session, "one session lineage: {evidence}");

    boot_c.shutdown_and_reap();
}

// ---------------------------------------------------------------------------
// A side chat that is built while its mob starts
// ---------------------------------------------------------------------------

const SIDE: &str = "side-kept";
const SIDE_NOTE: &str = "SIDE-START-NOTE";

fn mob_config_with_agent_memory() -> String {
    format!("{}memory = true\n", mob_config())
}

/// [`boot`] with agent memory on and no agent loaded at the start.
fn boot_with_agent_memory(
    label: &str,
    state: &Path,
    host_config: &Path,
    fault: Option<&str>,
    personal_accounts: bool,
) -> Gateway {
    let mut gateway = Gateway::start(label, fault);
    let mut auth_config = json!({
        "provider": "jwt",
        "shared_secret": SECRET,
        "email_allowlist": [U1_EMAIL, U2_EMAIL]
    });
    if personal_accounts {
        // Each token names one person: a side chat that person forks on
        // the Console is private to them.
        auth_config["accounts"] = json!("personal");
    }
    let response = gateway.request(
        "meta/init",
        json!({
            "persistent_state": state,
            "mob_config": mob_config_with_agent_memory(),
            "has_roster_provider": true,
            "runtime_options": {
                "meerkat_config_path": host_config,
                "identity_bootstrap_mode": { "mode": "lazy_materialize" },
                "agent_memory": true,
                "http_listen": "127.0.0.1:0",
                "auth_config": auth_config
            }
        }),
        INIT_TIMEOUT,
    );
    assert!(
        response.get("error").is_none(),
        "[{label}] init failed: {response}\n{}",
        gateway.stderr_tail()
    );
    gateway.http_base_url = response["result"]["http_base_url"]
        .as_str()
        .expect("HTTP base URL")
        .trim_end_matches('/')
        .to_string();
    gateway
}

fn send_to(member: &str, text: &str, key: &str) -> Value {
    json!({
        "identity": member,
        "content": text,
        "origin": "console",
        "idempotency_key": key,
        "handling_mode": "queue"
    })
}

/// Whether the model was sent a request that carries `marker`.
fn model_saw(log: &Arc<Mutex<ModelLog>>, marker: &str) -> bool {
    log.lock()
        .unwrap()
        .requests
        .iter()
        .any(|request| messages_with(request, marker) > 0)
}

/// One Console send of `text` to `member` as `bearer`, until the model was
/// sent it and answered: `marker` names the send in the model's log.
fn console_turn(
    gateway: &mut Gateway,
    log: &Arc<Mutex<ModelLog>>,
    bearer: &str,
    member: &str,
    text: &str,
    marker: &str,
) {
    let sent = gateway
        .console_rpc(bearer, "meta/console/send", send_to(member, text, marker))
        .unwrap_or_else(|| panic!("[{}] the send {marker} answered", gateway.label));
    assert!(
        sent.get("error").is_none_or(Value::is_null),
        "[{}] the send {marker} is accepted: {sent}\n{}",
        gateway.label,
        gateway.stderr_tail()
    );
    let delivered = eventually(SETTLE_TIMEOUT, || {
        gateway.pump();
        model_saw(log, marker)
            && gateway
                .console_rpc(
                    bearer,
                    "meta/console/recover_send",
                    json!({ "identity": member, "origin": "console", "idempotency_key": marker }),
                )
                .is_some_and(|response| response["result"]["status"] == "delivered")
    });
    assert!(
        delivered,
        "[{}] the send {marker} reaches the model and is delivered\n{}",
        gateway.label,
        gateway.stderr_tail()
    );
}

/// The scope keys of the agent memory records titled `title` that the
/// store under `state` holds, read once the gateway exited.
fn note_scope_keys(state: &Path, title: &str) -> Vec<String> {
    let connection = rusqlite::Connection::open_with_flags(
        state.join("agent-memory").join("default.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the agent memory store read-only");
    let mut statement = connection
        .prepare("SELECT scope_key FROM records WHERE title = ?1 ORDER BY created_at_ms")
        .expect("prepare the note query");
    statement
        .query_map([title], |row| row.get(0))
        .expect("query the notes")
        .collect::<Result<Vec<String>, _>>()
        .expect("read the notes")
}

/// A side chat that owes work when its gateway starts is built while the
/// mob starts, before its source agent. Once the agent has run, a note the
/// side chat stores with its `memory` tool is kept under the side chat's
/// own key.
///
/// - boot A: the agent runs, and a side chat of it is forked on the
///   Console;
/// - boot B dies after a send to the side chat was admitted natively, so
///   the side chat owes that work at the next start;
/// - boot C starts with the side chat's work owed; the agent runs after it;
///   then the side chat is asked to store a note.
#[test]
fn a_side_chat_built_while_its_mob_starts_keeps_its_notes_under_its_own_key() {
    side_chat_built_while_its_mob_starts(false, false);
}

/// The same, with the side chat's source agent owing work at that start
/// too (a run of the agent is in flight when boot B dies): both are built
/// while the mob starts, the agent before its side chat.
#[test]
fn a_side_chat_built_with_its_source_while_their_mob_starts_keeps_its_notes_under_its_own_key() {
    side_chat_built_while_its_mob_starts(true, false);
}

/// The same again, on a Console whose sign-in names one person per token:
/// the side chat is private to the person who forked it, and its note is
/// kept under that person and the side chat's name.
#[test]
fn a_side_chat_built_with_its_source_while_their_mob_starts_keeps_a_private_note_under_its_owner() {
    side_chat_built_while_its_mob_starts(true, true);
}

fn side_chat_built_while_its_mob_starts(agent_owes_work: bool, private: bool) {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let u1 = token("user-one-subject", U1_EMAIL);

    // Boot A: the agent runs; a side chat of it is forked on the Console.
    let mut boot_a = boot_with_agent_memory("start-a", state.path(), &host_config, None, private);
    console_turn(
        &mut boot_a,
        &log,
        &u1,
        IDENTITY,
        "AGENT-FIRST say hello",
        "AGENT-FIRST",
    );
    let mut forked = None;
    for _ in 0..100 {
        forked = boot_a.console_rpc(
            &u1,
            "meta/fork_member",
            json!({ "source_member_id": IDENTITY, "agent_identity": SIDE }),
        );
        let unavailable = forked.as_ref().is_some_and(|answer| {
            answer["error"]["data"]["kind"] == json!("fork_source_unavailable")
        });
        if !unavailable {
            break;
        }
        boot_a.pump();
        thread::sleep(Duration::from_millis(100));
    }
    let forked = forked.expect("the fork answered");
    assert!(
        forked.get("error").is_none_or(Value::is_null),
        "the side chat is forked on the Console: {forked}\n{}",
        boot_a.stderr_tail()
    );
    boot_a.shutdown_and_reap();
    drop(boot_a);

    // Boot B: a send to the side chat is admitted natively, then the
    // process dies: the side chat owes that work.
    let mut boot_b = boot_with_agent_memory(
        "start-b",
        state.path(),
        &host_config,
        Some("after_console_admission"),
        private,
    );
    if agent_owes_work {
        // A run of the agent that the model does not answer while this
        // gateway lives: it is in flight when the gateway dies.
        boot_b.call(
            "meta/send",
            json!({ "identity": IDENTITY, "content": format!("AGENT-HELD {HOLD_ONCE} wait") }),
        );
        let held = eventually(SETTLE_TIMEOUT, || {
            boot_b.pump();
            model_saw(&log, "AGENT-HELD")
        });
        assert!(
            held,
            "the agent's run reaches the model before the gateway dies\n{}",
            boot_b.stderr_tail()
        );
    }
    let owed = boot_b.console_rpc(
        &u1,
        "meta/console/send",
        send_to(SIDE, "SIDE-OWED carry on", "SIDE-OWED"),
    );
    if let Some(answer) = &owed {
        assert!(
            answer.get("error").is_none_or(Value::is_null),
            "the send to the side chat is its own send: {answer}"
        );
    }
    assert_died_at(&mut boot_b, "after_console_admission");
    drop(boot_b);

    // Boot C: the side chat's work is owed at the start. Then the agent
    // runs, then the side chat is asked to store a note.
    let mut boot_c = boot_with_agent_memory("start-c", state.path(), &host_config, None, private);
    let owed_ran = eventually(SETTLE_TIMEOUT, || {
        boot_c.pump();
        model_saw(&log, "SIDE-OWED")
    });
    assert!(
        owed_ran,
        "the side chat runs the work it owed at the start\n{}",
        boot_c.stderr_tail()
    );
    console_turn(
        &mut boot_c,
        &log,
        &u1,
        IDENTITY,
        "AGENT-SECOND say hello again",
        "AGENT-SECOND",
    );
    console_turn(
        &mut boot_c,
        &log,
        &u1,
        SIDE,
        "SIDE-AFTER-AGENT carry on",
        "SIDE-AFTER-AGENT",
    );
    let remember = json!({
        "action": "remember",
        "kind": "fact",
        "title": SIDE_NOTE,
        "description": "a note made in a side chat",
        "body": "The side chat stored this note after its mob's start.",
        "tags": [],
    });
    console_turn(
        &mut boot_c,
        &log,
        &u1,
        SIDE,
        &format!("SIDE-REMEMBER {CALL_TOOL}memory {remember}"),
        "SIDE-REMEMBER",
    );
    // The turn that called the tool ends with the request that carries the
    // tool's answer.
    let answered = eventually(SETTLE_TIMEOUT, || {
        boot_c.pump();
        log.lock().unwrap().requests.iter().any(|request| {
            messages_with(request, "SIDE-REMEMBER") > 0
                && request["messages"]
                    .as_array()
                    .and_then(|messages| messages.last())
                    .is_some_and(|last| last["role"] == "tool")
        })
    });
    assert!(
        answered,
        "the side chat's `memory` call is answered\n{}",
        boot_c.stderr_tail()
    );
    // The tools the model was offered in the newest request that carries
    // each step's marker, in the order of the steps.
    let offered_at = |marker: &str| -> Vec<String> {
        log.lock()
            .unwrap()
            .requests
            .iter()
            .rev()
            .find(|request| messages_with(request, marker) > 0)
            .and_then(|request| request["tools"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_string))
            .collect()
    };
    let steps: Vec<(&str, Vec<String>)> = [
        "SIDE-OWED",
        "AGENT-SECOND",
        "SIDE-AFTER-AGENT",
        "SIDE-REMEMBER",
    ]
    .into_iter()
    .map(|marker| (marker, offered_at(marker)))
    .collect();
    let offered = offered_at("SIDE-REMEMBER");
    boot_c.shutdown_and_reap();

    let keys = note_scope_keys(state.path(), SIDE_NOTE);
    eprintln!(
        "side chat start evidence: agent_owes_work={agent_owes_work} private={private} \
         note_scope_keys={keys:?} offered_by_step={steps:?}"
    );
    assert!(
        keys.len() == 1 && keys[0] != IDENTITY && keys[0].contains(SIDE),
        "the side chat's note is kept under the side chat's own key: scope keys {keys:?}, \
         offered {offered:?}"
    );
    if private {
        // A private member's key: `private/<its owner>/<its name>`.
        assert!(
            keys[0].starts_with("private/") && keys[0].ends_with(&format!("/{SIDE}")),
            "a private side chat's note is kept under its owner and its name: {keys:?}"
        );
    } else {
        assert_eq!(
            keys[0], SIDE,
            "a shared side chat's note is kept under its name"
        );
    }
}

// ---------------------------------------------------------------------------
// A shared skill document declared in the host configuration
// ---------------------------------------------------------------------------

const TEAM_SOURCE: &str = "dc256086-0d2f-4f61-a307-320d4148107f";
const OTHER_SOURCE: &str = "a93d587d-8f44-438f-8189-6e8cf549f6e7";
const LIST_RESOURCES: &str = "skill_list_resources";
const READ_RESOURCE: &str = "skill_read_resource";
/// The listed name of the plugin's document `docs/conventions.md`.
const SHARED_DOCUMENT: &str = "shared/docs/conventions.md";
/// The listed name of the reference the skill `alpha` has of its own.
const OWN_REFERENCE: &str = "references/guide.md";
const CONVENTIONS_BODY: &str = "CONVENTIONS-BODY";
const CONVENTIONS: &str = "# Conventions\n\nCONVENTIONS-BODY read by two skills of one plugin\n";
const GUIDE: &str = "# Guide\n\nGUIDE-BODY a reference of one skill\n";

/// Two plugin directories under `root`: `team`, whose skills `alpha` and
/// `beta` sit beside one document (`docs/conventions.md`), `alpha` with a
/// reference of its own, and `other`, with the skill `gamma`.
fn write_plugins(root: &Path) {
    for (plugin, skill) in [("team", "alpha"), ("team", "beta"), ("other", "gamma")] {
        let dir = root.join(plugin).join("skills").join(skill);
        std::fs::create_dir_all(&dir).expect("skill directory");
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {skill}\ndescription: the skill {skill}\n---\nBody of {skill}.\n"),
        )
        .expect("write the skill");
    }
    let team = root.join("team");
    let references = team.join("skills").join("alpha").join("references");
    std::fs::create_dir_all(&references).expect("references directory");
    std::fs::write(references.join("guide.md"), GUIDE).expect("write the reference");
    std::fs::create_dir_all(team.join("docs")).expect("docs directory");
    std::fs::write(team.join("docs").join("conventions.md"), CONVENTIONS)
        .expect("write the shared document");
}

/// [`host_config_text`] with what the row's host says of skills: the two
/// plugins' skills directories as filesystem repositories, `alpha` named
/// for its own references and, when `shared_document` is given, the
/// document of the plugin `team` at that path declared for `alpha` and
/// `beta`.
fn host_config_with_skills(
    base_url: &str,
    plugins: &Path,
    shared_document: Option<&str>,
) -> String {
    let team = plugins.join("team");
    let repositories = format!(
        r#"
[[skills.repositories]]
name = "team"
source_uuid = "{TEAM_SOURCE}"
type = "filesystem"
path = "{team_skills}"

[[skills.repositories]]
name = "other"
source_uuid = "{OTHER_SOURCE}"
type = "filesystem"
path = "{other_skills}"

[skills.resources]
skills = [{{ source_uuid = "{TEAM_SOURCE}", skill_name = "alpha" }}]
"#,
        team_skills = team.join("skills").display(),
        other_skills = plugins.join("other").join("skills").display(),
    );
    let shared = shared_document.map_or_else(String::new, |document| {
        format!(
            r#"
[[skills.resources.shared_documents]]
plugin_root = "{plugin_root}"
document = "{document}"
skills = [
  {{ source_uuid = "{TEAM_SOURCE}", skill_name = "alpha" }},
  {{ source_uuid = "{TEAM_SOURCE}", skill_name = "beta" }},
]
"#,
            plugin_root = team.display(),
        )
    });
    format!("{}{repositories}{shared}", host_config_text(base_url))
}

/// [`boot`] for a mob whose agent has the builtin tools on
/// (`[profiles.specialist.tools] builtins = true`).
fn boot_with_builtin_tools(label: &str, state: &Path, host_config: &Path) -> Gateway {
    let mut gateway = Gateway::start(label, None);
    let response = gateway.request(
        "meta/init",
        json!({
            "persistent_state": state,
            "mob_config": format!("{}builtins = true\n", mob_config()),
            "has_roster_provider": true,
            "runtime_options": {
                "meerkat_config_path": host_config,
                "identity_bootstrap_mode": { "mode": "eager_materialize" },
                "http_listen": "127.0.0.1:0",
                "auth_config": {
                    "provider": "jwt",
                    "shared_secret": SECRET,
                    "email_allowlist": [U1_EMAIL, U2_EMAIL]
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
    gateway.http_base_url = response["result"]["http_base_url"]
        .as_str()
        .expect("HTTP base URL")
        .trim_end_matches('/')
        .to_string();
    gateway
}

fn skill_key(source: &str, skill: &str) -> Value {
    json!({ "source_uuid": source, "skill_name": skill })
}

fn resource_at(source: &str, skill: &str, path: &str) -> Value {
    json!({ "source_uuid": source, "skill_name": skill, "path": path })
}

/// What one call of a skill resource tool came to: the tools the model was
/// offered in the request that carried the call's result (the next request
/// of that turn), and the text of that result.
struct ResourceAnswer {
    offered: Vec<String>,
    text: String,
}

impl ResourceAnswer {
    fn offers(&self, tool: &str) -> bool {
        self.offered.iter().any(|name| name == tool)
    }

    fn json(&self) -> Option<Value> {
        serde_json::from_str(&self.text).ok()
    }

    /// The paths the answer lists, sorted, when it is a listing.
    fn listed(&self) -> Option<Vec<String>> {
        let answer = self.json()?;
        let mut paths: Vec<String> = answer["artifacts"]
            .as_array()?
            .iter()
            .filter_map(|artifact| artifact["path"].as_str().map(str::to_string))
            .collect();
        paths.sort();
        Some(paths)
    }

    /// The content the answer holds, when it is a resource that was read.
    fn content(&self) -> Option<String> {
        self.json()?["artifact"]["content"]
            .as_str()
            .map(str::to_string)
    }

    /// Whether this is the answer for a skill the session may load that is
    /// served no resource: an empty listing, or the listing tool's
    /// statement that the skill is listed and no source returned a listing
    /// for it. A skill the session cannot load is answered as not found.
    fn lists_nothing_for_a_listed_skill(&self) -> bool {
        self.listed().is_some_and(|paths| paths.is_empty())
            || self
                .text
                .contains("is listed, but no source returned a resource listing")
    }

    /// Whether the answer holds nothing of the shared document: no content
    /// was read, and the document's text is not in the answer.
    fn holds_nothing_of_the_document(&self) -> bool {
        self.content().is_none() && !self.text.contains(CONVENTIONS_BODY)
    }
}

/// One Console send that asks the agent's model for one call of `tool`
/// with `arguments`, and what the model was sent back for it: the tool
/// message that ends the next request of that turn. `marker` names the send
/// in the model's log, so it must be no part of another send's marker.
fn resource_call(
    gateway: &mut Gateway,
    log: &Arc<Mutex<ModelLog>>,
    bearer: &str,
    marker: &str,
    tool: &str,
    arguments: Value,
) -> ResourceAnswer {
    console_turn(
        gateway,
        log,
        bearer,
        IDENTITY,
        &format!("{marker} {CALL_TOOL}{tool} {arguments}"),
        marker,
    );
    let mut answer = None;
    let answered = eventually(SETTLE_TIMEOUT, || {
        gateway.pump();
        answer = log.lock().unwrap().requests.iter().find_map(|request| {
            let messages = request["messages"].as_array()?;
            let last = messages.last()?;
            if last["role"] != "tool" {
                return None;
            }
            // A result belongs to the turn of the newest user message
            // before it.
            let asked = messages
                .iter()
                .rev()
                .find(|message| message["role"] == "user")?;
            if !message_text(asked).contains(marker) {
                return None;
            }
            let offered: Vec<String> = request["tools"]
                .as_array()
                .map(|tools| {
                    tools
                        .iter()
                        .filter_map(|offer| offer["function"]["name"].as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            Some(ResourceAnswer {
                offered,
                text: message_text(last),
            })
        });
        answer.is_some()
    });
    assert!(
        answered,
        "[{}] the call {marker} of {tool} is answered\n{}",
        gateway.label,
        gateway.stderr_tail()
    );
    answer.expect("the answer was found")
}

/// The lines of the gateway's log that name a shared document of
/// `[skills.resources]` by its configuration key.
fn shared_document_log_lines(gateway: &Gateway) -> Vec<String> {
    gateway
        .stderr
        .lock()
        .map(|lines| {
            lines
                .iter()
                .filter(|line| line.contains("skills.resources.shared_documents["))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// With the document declared for `alpha` and `beta`: the agent's model is
/// offered the two skill resource tools, each of the two skills lists the
/// document and reads it, and `gamma`, a skill of another plugin, is served
/// nothing of it. The sends are named `<prefix>-1` to `<prefix>-6`. Returns
/// what `alpha` and `beta` listed.
fn assert_the_declared_document_is_served(
    gateway: &mut Gateway,
    log: &Arc<Mutex<ModelLog>>,
    bearer: &str,
    prefix: &str,
) -> (ResourceAnswer, ResourceAnswer) {
    let marker = |step: usize| format!("{prefix}-{step}");
    let alpha = resource_call(
        gateway,
        log,
        bearer,
        &marker(1),
        LIST_RESOURCES,
        skill_key(TEAM_SOURCE, "alpha"),
    );
    assert!(
        alpha.offers(LIST_RESOURCES) && alpha.offers(READ_RESOURCE),
        "the agent's model is offered the two skill resource tools: {:?}",
        alpha.offered
    );
    assert_eq!(
        alpha.listed(),
        Some(vec![OWN_REFERENCE.to_string(), SHARED_DOCUMENT.to_string()]),
        "`alpha` lists its own reference and the shared document: {}",
        alpha.text
    );
    let beta = resource_call(
        gateway,
        log,
        bearer,
        &marker(2),
        LIST_RESOURCES,
        skill_key(TEAM_SOURCE, "beta"),
    );
    assert_eq!(
        beta.listed(),
        Some(vec![SHARED_DOCUMENT.to_string()]),
        "`beta` lists the shared document and nothing else: {}",
        beta.text
    );
    for (step, skill) in [(3, "alpha"), (4, "beta")] {
        let read = resource_call(
            gateway,
            log,
            bearer,
            &marker(step),
            READ_RESOURCE,
            resource_at(TEAM_SOURCE, skill, SHARED_DOCUMENT),
        );
        assert_eq!(
            read.content().as_deref(),
            Some(CONVENTIONS),
            "`{skill}` reads the shared document: {}",
            read.text
        );
    }
    let gamma = resource_call(
        gateway,
        log,
        bearer,
        &marker(5),
        LIST_RESOURCES,
        skill_key(OTHER_SOURCE, "gamma"),
    );
    assert!(
        gamma.lists_nothing_for_a_listed_skill(),
        "`gamma`, a skill of another plugin, loads and is served no resource: {}",
        gamma.text
    );
    let read = resource_call(
        gateway,
        log,
        bearer,
        &marker(6),
        READ_RESOURCE,
        resource_at(OTHER_SOURCE, "gamma", SHARED_DOCUMENT),
    );
    assert!(
        read.holds_nothing_of_the_document(),
        "`gamma` reads nothing of the shared document: {}",
        read.text
    );
    (alpha, beta)
}

/// A document of a plugin that the host configuration declares for two of
/// the plugin's skills is listed and read by each of them through the
/// gateway, by an agent whose profile has the builtin tools on.
///
/// - boot A: the host configuration declares the document for `alpha` and
///   `beta`. Each of them lists it and reads it; `gamma`, a skill of
///   another plugin, is served nothing of it.
/// - boot B: the same state, after the declaration was taken out of the
///   file. Neither skill is served the document any more.
/// - boot C: the same state, with the document declared by a path that has
///   a parent step. The gateway logs the declaration by its configuration
///   key and serves nothing for it, while the skills still load and
///   `alpha` still reads the reference of its own.
#[test]
fn a_shared_skill_document_declared_in_the_host_configuration_is_served_through_the_gateway() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let plugins_dir = tempfile::tempdir().expect("plugins dir");
    let plugins = plugins_dir
        .path()
        .canonicalize()
        .expect("canonical plugins dir");
    write_plugins(&plugins);
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    let declare = |shared_document: Option<&str>| {
        std::fs::write(
            &host_config,
            host_config_with_skills(&base_url, &plugins, shared_document),
        )
        .expect("write host config");
    };
    let u1 = token("user-one-subject", U1_EMAIL);
    let team = |skill: &str| skill_key(TEAM_SOURCE, skill);
    let shared_of = |skill: &str| resource_at(TEAM_SOURCE, skill, SHARED_DOCUMENT);

    // Boot A: the document is declared for `alpha` and `beta`.
    declare(Some("docs/conventions.md"));
    let mut boot_a = boot_with_builtin_tools("skills-a", state.path(), &host_config);
    let (alpha_declared, beta_declared) =
        assert_the_declared_document_is_served(&mut boot_a, &log, &u1, "RES-A");
    boot_a.shutdown_and_reap();
    let logged = shared_document_log_lines(&boot_a);
    assert!(
        logged.is_empty(),
        "a declaration that is served is not logged as one that is not: {logged:?}"
    );
    drop(boot_a);

    // Boot B: the same state; the file no longer declares the document.
    declare(None);
    let mut boot_b = boot_with_builtin_tools("skills-b", state.path(), &host_config);
    let alpha_removed = resource_call(
        &mut boot_b,
        &log,
        &u1,
        "RES-B-1",
        LIST_RESOURCES,
        team("alpha"),
    );
    assert_eq!(
        alpha_removed.listed(),
        Some(vec![OWN_REFERENCE.to_string()]),
        "once the declaration is gone `alpha` lists its own reference only: {}",
        alpha_removed.text
    );
    let beta_removed = resource_call(
        &mut boot_b,
        &log,
        &u1,
        "RES-B-2",
        LIST_RESOURCES,
        team("beta"),
    );
    assert!(
        beta_removed.lists_nothing_for_a_listed_skill(),
        "once the declaration is gone `beta` still loads and is served no resource: {}",
        beta_removed.text
    );
    for (marker, skill) in [("RES-B-3", "alpha"), ("RES-B-4", "beta")] {
        let read = resource_call(
            &mut boot_b,
            &log,
            &u1,
            marker,
            READ_RESOURCE,
            shared_of(skill),
        );
        assert!(
            read.holds_nothing_of_the_document(),
            "once the declaration is gone `{skill}` reads nothing of the document: {}",
            read.text
        );
    }
    boot_b.shutdown_and_reap();
    drop(boot_b);

    // Boot C: the same state; the document is declared by a path with a
    // parent step, which names the same file.
    declare(Some("../team/docs/conventions.md"));
    let mut boot_c = boot_with_builtin_tools("skills-c", state.path(), &host_config);
    let alpha_refused = resource_call(
        &mut boot_c,
        &log,
        &u1,
        "RES-C-1",
        LIST_RESOURCES,
        team("alpha"),
    );
    assert_eq!(
        alpha_refused.listed(),
        Some(vec![OWN_REFERENCE.to_string()]),
        "a refused declaration lists nothing for `alpha` beside its own reference: {}",
        alpha_refused.text
    );
    let read = resource_call(
        &mut boot_c,
        &log,
        &u1,
        "RES-C-2",
        READ_RESOURCE,
        resource_at(TEAM_SOURCE, "alpha", OWN_REFERENCE),
    );
    assert_eq!(
        read.content().as_deref(),
        Some(GUIDE),
        "the declaration beside the refused one is served: `alpha` reads its own reference: {}",
        read.text
    );
    for (marker, skill, source) in [
        ("RES-C-3", "beta", TEAM_SOURCE),
        ("RES-C-4", "gamma", OTHER_SOURCE),
    ] {
        let listing = resource_call(
            &mut boot_c,
            &log,
            &u1,
            marker,
            LIST_RESOURCES,
            skill_key(source, skill),
        );
        assert!(
            listing.lists_nothing_for_a_listed_skill(),
            "beside a refused declaration `{skill}` still loads and is served no resource: {}",
            listing.text
        );
    }
    for (marker, skill) in [("RES-C-5", "alpha"), ("RES-C-6", "beta")] {
        let read = resource_call(
            &mut boot_c,
            &log,
            &u1,
            marker,
            READ_RESOURCE,
            shared_of(skill),
        );
        assert!(
            read.holds_nothing_of_the_document(),
            "a refused declaration serves `{skill}` nothing of the document: {}",
            read.text
        );
    }
    let mut refused = Vec::new();
    let logged = eventually(Duration::from_secs(30), || {
        refused = shared_document_log_lines(&boot_c);
        !refused.is_empty()
    });
    assert!(
        logged
            && refused
                .iter()
                .all(|line| line.contains("skills.resources.shared_documents[0]")),
        "the gateway logs the refused declaration by its configuration key: {refused:?}\n{}",
        boot_c.stderr_tail()
    );
    boot_c.shutdown_and_reap();

    eprintln!(
        "shared skill document evidence: declared: alpha lists {:?}, beta lists {:?}; \
         declaration removed: alpha lists {:?}; declaration refused: alpha lists {:?}, \
         logged {:?}",
        alpha_declared.listed(),
        beta_declared.listed(),
        alpha_removed.listed(),
        alpha_refused.listed(),
        refused.first()
    );
}

/// A `meta_gateway` over `workspace`, with its output collected as
/// [`Gateway::start`] collects an `rpc_gateway`'s. The workspace's
/// `config/mob.toml` is the mob of these rows with the builtin tools on,
/// the gateway's home lies under the workspace, and the host configuration
/// file is the one its init parameter `meerkat_config_path` names.
fn boot_meta_gateway_with_builtin_tools(
    label: &str,
    workspace: &Path,
    host_config: &Path,
) -> Gateway {
    let definition = workspace.join("config");
    std::fs::create_dir_all(&definition).expect("workspace config directory");
    std::fs::write(
        definition.join("mob.toml"),
        format!("{}builtins = true\n", mob_config()),
    )
    .expect("write the mob definition");
    let mut command = Command::new(env!("CARGO_BIN_EXE_meta_gateway"));
    command
        .current_dir(workspace)
        .env("XDG_STATE_HOME", workspace.join("xdg-state"))
        .env("XDG_CONFIG_HOME", workspace.join("xdg-config"))
        .env_remove("RUST_LOG")
        .env_remove("META_CONSOLE_FAULT")
        .env_remove("META_HTTP_LISTEN_ADDR")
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
    let mut child = command.spawn().expect("spawn meta_gateway");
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
    let mut gateway = Gateway {
        label: label.to_string(),
        child,
        stdin: Some(stdin),
        lines: rx,
        stderr,
        next_id: 0,
        http_base_url: String::new(),
    };
    let response = gateway.request(
        "meta/init",
        json!({
            "workspace_root": workspace,
            "persistent_sessions": true,
            "identity_roster": [{ "identity": IDENTITY, "profile": "specialist" }],
            "meerkat_config_path": host_config,
            "http_listen": "127.0.0.1:0",
            "auth_config": {
                "provider": "jwt",
                "shared_secret": SECRET,
                "email_allowlist": [U1_EMAIL, U2_EMAIL]
            }
        }),
        INIT_TIMEOUT,
    );
    assert!(
        response.get("error").is_none(),
        "[{label}] init failed: {response}\n{}",
        gateway.stderr_tail()
    );
    gateway.http_base_url = response["result"]["http_base_url"]
        .as_str()
        .expect("HTTP base URL")
        .trim_end_matches('/')
        .to_string();
    gateway
}

/// The same through `meta_gateway`, which is given the host configuration
/// file by its init parameter `meerkat_config_path`: each of the two skills
/// lists the declared document and reads it, and the other plugin's skill
/// is served nothing of it.
#[test]
fn a_shared_skill_document_declared_in_the_host_configuration_is_served_through_meta_gateway() {
    let workspace_dir = tempfile::tempdir().expect("workspace dir");
    let workspace = workspace_dir
        .path()
        .canonicalize()
        .expect("canonical workspace dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let plugins_dir = tempfile::tempdir().expect("plugins dir");
    let plugins = plugins_dir
        .path()
        .canonicalize()
        .expect("canonical plugins dir");
    write_plugins(&plugins);
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("gateway-config.toml");
    std::fs::write(
        &host_config,
        host_config_with_skills(&base_url, &plugins, Some("docs/conventions.md")),
    )
    .expect("write host config");
    let u1 = token("user-one-subject", U1_EMAIL);

    let mut gateway = boot_meta_gateway_with_builtin_tools("skills-meta", &workspace, &host_config);
    let (alpha, beta) = assert_the_declared_document_is_served(&mut gateway, &log, &u1, "RES-M");
    let logged = shared_document_log_lines(&gateway);
    assert!(
        logged.is_empty(),
        "a declaration that is served is not logged as one that is not: {logged:?}"
    );

    eprintln!(
        "shared skill document evidence (meta_gateway): alpha lists {:?}, beta lists {:?}",
        alpha.listed(),
        beta.listed()
    );
}
