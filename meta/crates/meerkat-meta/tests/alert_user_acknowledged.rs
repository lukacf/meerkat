//! An agent's alert to a person, and a person's acknowledgement of it, over
//! the real gateway process.
//!
//! One `rpc_gateway --persistent` process is launched with its launch mob
//! and two members, `control` and `desk`. The Console is served over HTTP
//! under JWT sign-in with access control enforced: the viewer may view
//! and address `control`, the outsider may view `desk` only, and both hold
//! `gating.view` and `gating.decide`. The model is a loopback
//! chat-completions server run by this test, which records every request:
//! no provider is called.
//!
//! The row:
//!
//! 1. `control` raises an alert to a person with its own tool, and the
//!    tool's answer says it is raised and names it by an id;
//! 2. the viewer lists the alert with the alerts read, and the question
//!    read does not list it;
//! 3. the outsider is told nothing: its list is empty, and its
//!    acknowledgement answers what an acknowledgement of an id nobody
//!    raised answers, byte for byte, and changes nothing;
//! 4. the viewer's reject is refused, and its acknowledgement is answered
//!    with the outcome and its time;
//! 5. `control` is told once, by the alert's id, that the alert was
//!    acknowledged and when, and never by whom.
//!

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const LAUNCH_MOB: &str = "agent-alert-launch";
const MODEL: &str = "agent-alert-test";
const CONTROL: &str = "control";
/// A second member, which the outsider may view.
const DESK: &str = "desk";
const SECRET: &str = "agent-alert-signing-key-with-enough-bytes";
const ISSUER: &str = "http://127.0.0.1/meta-gateway";
const AUDIENCE: &str = "persistent-gateway";
const ADMIN_EMAIL: &str = "root@example.com";
/// The person who may view and address `control`.
const VIEWER_EMAIL: &str = "viewer@example.com";
const VIEWER_SUBJECT: &str = "viewer-subject";
/// A signed-in person who may not view `control`.
const OUTSIDER_EMAIL: &str = "outsider@example.com";

/// The member's tool that raises an alert to a person.
const RAISE_TOOL: &str = "alert_user";
/// The read that lists the open alerts.
const ALERTS_READ: &str = "meta/gating/alerts";
/// The read that lists the open question sets.
const QUESTIONS_READ: &str = "meta/gating/questions";
/// The door that decides a pending entry.
const DECIDE: &str = "meta/gating/decide";
/// The `kind` of the door's answer for an alert.
const ALERT_RESULT_KIND: &str = "alert";

const ALERT_TEXT: &str = "ALERT the nightly export wrote no rows";
const RAISE_KEY: &str = "raise-prompt-key-1";
/// A user message with this marker is answered with one call of
/// [`RAISE_TOOL`] carrying [`ALERT_TEXT`].
const CALL_RAISE: &str = "CALL-THE-RAISE-TOOL";
/// An id of a pending entry's shape that nobody holds.
const NO_SUCH_PENDING: &str =
    "decision:0000000000000000000000000000000000000000000000000000000000000000";

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const SETTLE_TIMEOUT: Duration = Duration::from_mins(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);

fn mob_config(mob_id: &str) -> String {
    format!(
        r#"
[mob]
id = "{mob_id}"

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
display_name = "Agent alert test model"
family = "{MODEL}"
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{LAUNCH_MOB}")));
    config
}

fn roster_spec(identity: &str) -> Value {
    json!({
        "identity": identity,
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

/// What the model serves from: the log of every request it received.
#[derive(Clone, Default)]
struct Model {
    log: Arc<Mutex<Vec<Value>>>,
}

/// The distinct texts of the messages of `role` the model's requests
/// carried, in the order they first appeared.
fn messages_of(log: &Arc<Mutex<Vec<Value>>>, role: &str) -> Vec<String> {
    let mut texts: Vec<String> = Vec::new();
    for request in log.lock().unwrap().iter() {
        for message in request["messages"].as_array().into_iter().flatten() {
            if message["role"] == role {
                let text = message_text(message);
                if !texts.contains(&text) {
                    texts.push(text);
                }
            }
        }
    }
    texts
}

/// The answers the member's tools gave the model: each is the text of a
/// `tool` message.
fn tool_answers(log: &Arc<Mutex<Vec<Value>>>) -> Vec<String> {
    messages_of(log, "tool")
}

/// Every message a model request carried that is not a tool's answer and
/// names `alert_id`: where the member is told of the alert's end.
fn told_of(log: &Arc<Mutex<Vec<Value>>>, alert_id: &str) -> Vec<String> {
    ["user", "system", "developer"]
        .iter()
        .flat_map(|role| messages_of(log, role))
        .filter(|text| text.contains(alert_id))
        .collect()
}

/// The id a tool answer names under `"alert_id"`, when it is JSON that says
/// `"outcome": "raised"` and names the time the alert waits until.
fn raised_id_of(answer: &str) -> Option<String> {
    let value = serde_json::from_str::<Value>(answer).ok()?;
    (value["outcome"] == json!("raised") && value["acknowledge_by"].is_string()).then_some(())?;
    value["alert_id"].as_str().map(str::to_string)
}

/// The JSON object a telling carries: the text from its first `{` to its
/// last `}`, when that is an object.
fn result_in(telling: &str) -> Option<serde_json::Map<String, Value>> {
    let start = telling.find('{')?;
    let end = telling.rfind('}')?;
    match serde_json::from_str::<Value>(telling.get(start..=end)?).ok()? {
        Value::Object(members) => Some(members),
        _ => None,
    }
}

fn tool_call(number: usize, name: &str, arguments: &Value) -> String {
    let delta = json!({ "choices": [{ "delta": { "tool_calls": [{
        "index": 0,
        "id": format!("call_{name}_{number}"),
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

async fn chat_completions(
    axum::extract::State(model): axum::extract::State<Model>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let asks_raise = request["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .is_some_and(|last| last["role"] == "user" && message_text(last).contains(CALL_RAISE));
    let number = {
        let mut log = model.log.lock().unwrap();
        log.push(request);
        log.len()
    };
    let payload = if asks_raise {
        tool_call(number, RAISE_TOOL, &json!({ "text": ALERT_TEXT }))
    } else {
        concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"stop\"}],",
            "\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":1}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string()
    };
    ([("content-type", "text/event-stream")], payload)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

/// Start the model; returns its base URL.
fn start_model(model: Model) -> String {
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
                .with_state(model);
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
    /// One gateway process. Its session identities go below `xdg_state`, a
    /// directory of this test, and no provider key reaches it.
    fn start(label: &str, xdg_state: &Path) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .env_remove("RUST_LOG")
            .env("XDG_STATE_HOME", xdg_state)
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
            "RKAT_GOOGLE_API_KEY",
            "GOOGLE_API_KEY",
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

    /// One request of the stdio host: the whole response.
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

    /// The launch's roster callback is answered with the launch mob's one
    /// member.
    fn answer_callback(&mut self, message: &Value) {
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            return;
        };
        let Some(id) = message.get("id").cloned() else {
            return;
        };
        match method {
            "callback/roster_provider/roster" => {
                self.send(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": [roster_spec(CONTROL), roster_spec(DESK)],
                }));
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

    fn shutdown_and_reap(&mut self) {
        let response = self.request("meta/shutdown", json!({}), SHUTDOWN_TIMEOUT);
        gateway_shutdown::assert_persistent_shutdown_completed(
            &response,
            &format!("[{}] shutdown\n{}", self.label, self.stderr_tail()),
        );
        drop(self.stdin.take());
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("poll gateway exit") {
                break status;
            }
            if start.elapsed() >= EXIT_TIMEOUT {
                let tail = self.stderr_tail();
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!(
                    "[{}] gateway did not exit within {EXIT_TIMEOUT:?}\n{tail}",
                    self.label
                );
            }
            self.pump();
            thread::sleep(Duration::from_millis(25));
        };
        assert!(
            status.success(),
            "[{}] gateway exited with {status}\n{}",
            self.label,
            self.stderr_tail()
        );
    }

    /// One Console JSON-RPC request over HTTP as `bearer`, through the
    /// Console's own request door: the whole response body.
    fn console_rpc(&self, bearer: &str, method: &str, params: Value) -> Value {
        let response = reqwest::blocking::Client::builder()
            .timeout(Duration::from_mins(1))
            .build()
            .expect("HTTP client")
            .post(format!("{}/console/rpc", self.http_base_url))
            .bearer_auth(bearer)
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
            .send()
            .unwrap_or_else(|error| {
                panic!(
                    "[{}] the Console did not answer {method}: {error}\n{}",
                    self.label,
                    self.stderr_tail()
                )
            });
        response.json().unwrap_or(Value::Null)
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The access configuration of the row: the viewer may view and address
/// `control`, the outsider may view `desk` only, and both may read and
/// decide what is pending.
fn access_config_text() -> String {
    format!(
        r#"
enabled = true
admins = ["{ADMIN_EMAIL}"]

[[rules]]
id = "viewer-control"
subjects = ["{VIEWER_EMAIL}"]
actions = ["agent.view", "agent.send"]
agents = ["{CONTROL}"]

[[rules]]
id = "outsider-desk"
subjects = ["{OUTSIDER_EMAIL}"]
actions = ["agent.view"]
agents = ["{DESK}"]

[[rules]]
id = "both-gating"
subjects = ["{VIEWER_EMAIL}", "{OUTSIDER_EMAIL}"]
actions = ["gating.view", "gating.decide"]
"#
    )
}

/// Launch the gateway over `state`: the launch mob with its two members,
/// the Console over HTTP under JWT sign-in, and access control enforced
/// from `access_config`.
fn boot(
    label: &str,
    state: &Path,
    host_config: &Path,
    access_config: &Path,
    xdg_state: &Path,
) -> Gateway {
    let mut gateway = Gateway::start(label, xdg_state);
    let response = gateway.request(
        "meta/init",
        json!({
            "persistent_state": state,
            "mob_config": mob_config(LAUNCH_MOB),
            "has_roster_provider": true,
            "runtime_options": {
                "meerkat_config_path": host_config,
                "access_config_path": access_config,
                "identity_bootstrap_mode": { "mode": "eager_materialize" },
                "http_listen": "127.0.0.1:0",
                "auth_config": {
                    "provider": "jwt",
                    "shared_secret": SECRET,
                    "email_allowlist": [ADMIN_EMAIL, VIEWER_EMAIL, OUTSIDER_EMAIL]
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

fn send_params(identity: &str, text: &str, key: &str) -> Value {
    json!({
        "identity": identity,
        "content": text,
        "origin": "console",
        "idempotency_key": key,
        "handling_mode": "queue"
    })
}

/// Whether a Console answer carries no error.
fn answered(response: &Value) -> bool {
    response.get("error").is_none_or(Value::is_null)
}

/// The open alerts a list answer holds.
fn alerts_of(list: &Value) -> Vec<Value> {
    list["result"]["alerts"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The door's params that acknowledge the pending entry `pending_id` as it
/// was presented.
fn acknowledge(pending_id: &str, presented_digest: &Value) -> Value {
    json!({
        "pending_id": pending_id,
        "decision": "approve",
        "presented_digest": presented_digest,
    })
}

#[test]
fn an_agents_alert_is_acknowledged_by_a_person_who_sees_it_and_the_agent_is_told_once_by_its_id() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let xdg_state = tempfile::tempdir().expect("XDG state dir");
    let model = Model::default();
    let log = Arc::clone(&model.log);
    let base_url = start_model(model);
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let access_config = config_dir.path().join("access.toml");
    std::fs::write(&access_config, access_config_text()).expect("write access config");
    let viewer = token(VIEWER_SUBJECT, VIEWER_EMAIL);
    let outsider = token("outsider-subject", OUTSIDER_EMAIL);

    let mut gateway = boot(
        "agent-alert",
        state.path(),
        &host_config,
        &access_config,
        xdg_state.path(),
    );

    // 1. The member raises the alert with its own tool.
    let asked = gateway.console_rpc(
        &viewer,
        "meta/console/send",
        send_params(CONTROL, CALL_RAISE, RAISE_KEY),
    );
    assert!(
        answered(&asked),
        "the prompt that has the member raise an alert is accepted: {asked}\n{}",
        gateway.stderr_tail()
    );
    let raise_answered = eventually(SETTLE_TIMEOUT, || !tool_answers(&log).is_empty());
    let answers = tool_answers(&log);
    eprintln!("ROW agent alert, the answer of {RAISE_TOOL} to the member: {answers:?}");
    assert!(
        raise_answered,
        "the member's call of {RAISE_TOOL} is answered\n{}",
        gateway.stderr_tail()
    );
    let alert_id = answers.first().and_then(|answer| raised_id_of(answer));
    assert!(
        alert_id.is_some(),
        "the answer of {RAISE_TOOL} says the alert is raised and names it by an id: {answers:?}\n{}",
        gateway.stderr_tail()
    );
    let alert_id = alert_id.unwrap();

    // 2. The viewer lists it with the alerts read; the question read
    //    does not hold it.
    let list = gateway.console_rpc(&viewer, ALERTS_READ, json!({}));
    let questions = gateway.console_rpc(&viewer, QUESTIONS_READ, json!({}));
    eprintln!("ROW agent alert, {ALERTS_READ} as the viewer: {list}");
    eprintln!("ROW agent alert, {QUESTIONS_READ} as the viewer: {questions}");
    let alerts = alerts_of(&list);
    assert_eq!(
        alerts.len(),
        1,
        "the viewer's list holds the one alert: {list}"
    );
    let shown = alerts[0].clone();
    assert_eq!(
        shown["origin"],
        json!({ "identity": CONTROL }),
        "the alert names the member that raised it: {shown}"
    );
    assert_eq!(
        shown["text"],
        json!(ALERT_TEXT),
        "the alert's words: {shown}"
    );
    assert_eq!(
        shown["pending_id"],
        json!(alert_id),
        "the alert is listed under the id the tool answered: {shown}"
    );
    assert!(
        shown["subject_digest"].is_string(),
        "the alert names the digest the door takes: {shown}"
    );
    let pending_id = alert_id.clone();
    assert!(
        shown["deadline_at_ms"].is_u64() && shown["created_at_ms"].is_u64(),
        "the alert names when it was raised and its deadline: {shown}"
    );
    let mut members: Vec<&str> = shown
        .as_object()
        .map(|entry| entry.keys().map(String::as_str).collect())
        .unwrap_or_default();
    members.sort_unstable();
    assert_eq!(
        members,
        [
            "created_at_ms",
            "deadline_at_ms",
            "origin",
            "pending_id",
            "subject_digest",
            "text"
        ],
        "the listed alert holds these members and no other: {shown}"
    );
    assert_eq!(
        questions["result"],
        json!({ "question_sets": [] }),
        "an alert is no question set"
    );

    // 3. The outsider is told nothing.
    let outsiders_list = gateway.console_rpc(&outsider, ALERTS_READ, json!({}));
    let outsiders_try = gateway.console_rpc(
        &outsider,
        DECIDE,
        acknowledge(&pending_id, &shown["subject_digest"]),
    );
    let outsiders_try_of_none = gateway.console_rpc(
        &outsider,
        DECIDE,
        acknowledge(NO_SUCH_PENDING, &shown["subject_digest"]),
    );
    eprintln!("ROW agent alert, {ALERTS_READ} as the outsider: {outsiders_list}");
    eprintln!("ROW agent alert, {DECIDE} as the outsider: {outsiders_try}");
    assert_eq!(
        outsiders_list["result"],
        json!({ "alerts": [] }),
        "the outsider's list is empty"
    );
    assert_eq!(
        outsiders_try["error"],
        json!({ "code": -32602, "message": "gating decision failed" }),
        "the outsider's acknowledgement is refused as an id that is not pending: {outsiders_try}"
    );
    assert_eq!(
        outsiders_try
            .to_string()
            .replace(&pending_id, NO_SUCH_PENDING),
        outsiders_try_of_none.to_string(),
        "it answers what an acknowledgement of an id nobody holds answers"
    );
    let still = gateway.console_rpc(&viewer, ALERTS_READ, json!({}));
    assert_eq!(
        alerts_of(&still),
        vec![shown.clone()],
        "the outsider's request changed nothing: {still}"
    );

    // 4. The viewer's reject is refused; its acknowledgement is answered.
    let mut reject = acknowledge(&pending_id, &shown["subject_digest"]);
    reject["decision"] = json!("reject");
    let rejected = gateway.console_rpc(&viewer, DECIDE, reject);
    eprintln!("ROW agent alert, {DECIDE} reject as the viewer: {rejected}");
    assert_eq!(
        rejected["error"]["code"],
        json!(-32602),
        "an alert takes no reject: {rejected}"
    );
    let acknowledged = gateway.console_rpc(
        &viewer,
        DECIDE,
        acknowledge(&pending_id, &shown["subject_digest"]),
    );
    eprintln!("ROW agent alert, {DECIDE} as the viewer: {acknowledged}");
    assert!(
        answered(&acknowledged),
        "the viewer's acknowledgement is accepted: {acknowledged}\n{}",
        gateway.stderr_tail()
    );
    let decided_at_ms = acknowledged["result"]["decided_at_ms"].clone();
    assert_eq!(
        acknowledged["result"],
        json!({
            "pending_id": pending_id,
            "kind": ALERT_RESULT_KIND,
            "outcome": "acknowledged",
            "decided_at_ms": decided_at_ms,
        }),
        "the door answers the outcome and its time"
    );
    assert!(decided_at_ms.is_u64(), "the time is given: {acknowledged}");
    let after = gateway.console_rpc(&viewer, ALERTS_READ, json!({}));
    assert_eq!(
        after["result"],
        json!({ "alerts": [] }),
        "an acknowledged alert is no longer open"
    );

    // 5. The member is told once, by the alert's id, and never by whom.
    let told = eventually(SETTLE_TIMEOUT, || !told_of(&log, &alert_id).is_empty());
    // A second telling would come as a second input of the member: give it
    // the time one model request takes.
    thread::sleep(Duration::from_secs(5));
    let tellings = told_of(&log, &alert_id);
    eprintln!("ROW agent alert, what the member is told of {alert_id}: {tellings:?}");
    gateway.shutdown_and_reap();
    drop(gateway);

    assert!(told, "the member is told of the alert's end by its id");
    assert_eq!(tellings.len(), 1, "it is told once: {tellings:?}");
    let telling = &tellings[0];
    let result = result_in(telling);
    assert!(
        result.is_some(),
        "the telling carries the alert's result as one object: {telling}"
    );
    let result = result.unwrap();
    let mut members: Vec<&str> = result.keys().map(String::as_str).collect();
    members.sort_unstable();
    assert_eq!(
        members,
        [
            "acknowledge_by",
            "acknowledged_at",
            "alert_id",
            "note",
            "outcome"
        ],
        "the result holds these members and no other, so nothing says who acknowledged: {telling}"
    );
    assert_eq!(result["outcome"], json!("acknowledged"), "{telling}");
    assert_eq!(result["alert_id"], json!(alert_id), "{telling}");
    assert!(
        result["acknowledge_by"].is_string() && result["acknowledged_at"].is_string(),
        "the result names the deadline and the time of the acknowledgement: {telling}"
    );
    for word in [VIEWER_EMAIL, VIEWER_SUBJECT] {
        assert!(
            !telling.contains(word),
            "it is not told who acknowledged ({word}): {telling}"
        );
    }
}
