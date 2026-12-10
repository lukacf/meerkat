//! A file attached to a peer message between two members of one gateway,
//! over the real gateway process and its own blob store.
//!
//! One `rpc_gateway --persistent` process is launched with a mob of two
//! roster members, `courier` and `archivist`, whose profiles are wired to
//! each other and have the comms tools. The Console is served over HTTP
//! under JWT sign-in. The model is a loopback chat-completions server run
//! by this test, which records every request: no provider is called.
//!
//! The row:
//!
//! 1. a signed-in user uploads an image through the Console's own upload
//!    door (`/console/rpc/multipart`, the method `meta/blob/upload`): the
//!    image is in the gateway's blob store, and the door answers its id;
//! 2. `courier`'s own model turn calls `send_message` with an attachment
//!    that names that blob, addressed to `archivist`;
//! 3. the reference arrives: the request the model gets for `archivist`'s
//!    turn on that message holds the host's line for the attachment, with
//!    the name the sender gave, the media type and the size the store
//!    holds, and the blob's id, which this host's store holds too;
//! 4. a second send by `courier` that names a blob the store does not hold
//!    is refused before anything is sent: the tool answers that the
//!    attachment is not readable;
//! 5. a third send is delivered, and the request the model gets for
//!    `archivist`'s turn on it holds `archivist`'s conversation so far: the
//!    first message and the third, and nothing of the refused one.
//!
//! What the row is: the gateway's own composition, the member's own tool,
//! and Meta's blob store on both sides. Both members ask the same store, so
//! a receiver that cannot read a blob its sender could read does not arise
//! here; that needs two stores.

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

const MOB: &str = "member-attachment-gateway";
const MODEL: &str = "member-attachment-test";
/// The member that sends, of the profile `sender`.
const COURIER: &str = "courier";
/// The member that receives, of the profile `receiver`.
const ARCHIVIST: &str = "archivist";
const SECRET: &str = "member-attachment-signing-key-with-enough-bytes";
const ISSUER: &str = "http://127.0.0.1/meta-gateway";
const AUDIENCE: &str = "persistent-gateway";
const USER_EMAIL: &str = "sender@example.com";

/// The bytes of the uploaded image: a PNG signature and a few more.
const IMAGE_BYTES: &[u8] = b"\x89PNG\r\n\x1a\nattached-report";
/// The body of the message that carries the attachment. It reaches the
/// receiving member's model with the host's line before it.
const ARRIVING_BODY: &str = "REPORT-ARRIVES the report is attached";
/// The body of the message that is never sent.
const REFUSED_BODY: &str = "REPORT-REFUSED the second report is attached";
/// The body of a later message that is delivered, after the refused one.
const LATER_BODY: &str = "REPORT-LATER a later report is attached";
/// The Console sends to `courier` that ask for the two tool calls.
const FIRST_ASK: &str = "ATTACH-ONE";
const SECOND_ASK: &str = "ATTACH-TWO";
const THIRD_ASK: &str = "ATTACH-THREE";
/// A blob id of the store's own form that the store does not hold.
const ABSENT_BLOB: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const SETTLE_TIMEOUT: Duration = Duration::from_mins(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);

fn mob_config() -> String {
    format!(
        r#"
[mob]
id = "{MOB}"

[profiles.sender]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.sender.tools]
comms = true

[profiles.receiver]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.receiver.tools]
comms = true

[[wiring.role_wiring]]
a = "sender"
b = "receiver"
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
display_name = "Member attachment test model"
family = "{MODEL}"
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{MOB}")));
    config
}

fn roster_spec(identity: &str, profile: &str) -> Value {
    json!({
        "identity": identity,
        "profile": profile,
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

/// Whether a model request carries `marker` in one of its messages.
fn carries(request: &Value, marker: &str) -> bool {
    request["messages"].as_array().is_some_and(|messages| {
        messages
            .iter()
            .any(|message| message_text(message).contains(marker))
    })
}

/// The last message of a model request: its role and its text.
fn last_message(request: &Value) -> (String, String) {
    request["messages"]
        .as_array()
        .and_then(|messages| messages.last())
        .map(|last| {
            (
                last["role"].as_str().unwrap_or_default().to_string(),
                message_text(last),
            )
        })
        .unwrap_or_default()
}

/// The recorded model requests that hold `condition`.
fn requests_where(log: &Arc<Mutex<Vec<Value>>>, condition: impl Fn(&Value) -> bool) -> Vec<Value> {
    log.lock()
        .unwrap()
        .iter()
        .filter(|request| condition(request))
        .cloned()
        .collect()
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

async fn chat_completions(
    axum::extract::State(log): axum::extract::State<Arc<Mutex<Vec<Value>>>>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let call = scripted_call(&request);
    let number = {
        let mut log = log.lock().unwrap();
        log.push(request);
        log.len()
    };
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

/// Start the loopback model; returns its base URL.
fn start_model(log: Arc<Mutex<Vec<Value>>>) -> String {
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

    /// One request of the stdio host that must succeed: its result.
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

    /// The launch's roster callback is answered with the mob's two members.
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
                    "result": [
                        roster_spec(COURIER, "sender"),
                        roster_spec(ARCHIVIST, "receiver"),
                    ],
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

    /// Poll `condition` until it holds or `deadline` passes, answering the
    /// gateway's callbacks meanwhile; `false` on timeout.
    fn eventually(&mut self, deadline: Duration, mut condition: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        loop {
            self.pump();
            if condition() {
                return true;
            }
            if start.elapsed() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(100));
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

    fn http_client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_mins(1))
            .build()
            .expect("HTTP client")
    }

    /// One Console JSON-RPC request over HTTP as `bearer`, through the
    /// Console's own request door: the whole response body.
    fn console_rpc(&self, bearer: &str, method: &str, params: Value) -> Value {
        let response = Self::http_client()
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

    /// One image uploaded as `bearer` through the Console's upload door
    /// (`/console/rpc/multipart`, the method `meta/blob/upload`): the whole
    /// response body.
    fn console_upload_image(&self, bearer: &str, media_type: &str, bytes: &[u8]) -> Value {
        let boundary = "member-attachment-boundary";
        let payload = json!({
            "jsonrpc": "2.0",
            "id": "upload-1",
            "method": "meta/blob/upload",
            "params": {
                "upload": {
                    "type": "image_upload",
                    "upload_id": "upload-1",
                    "media_type": media_type,
                }
            }
        });
        let mut body = Vec::new();
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Disposition: form-data; name=\"payload\"\r\n");
        body.extend_from_slice(b"Content-Type: application/json\r\n\r\n");
        body.extend_from_slice(payload.to_string().as_bytes());
        body.extend_from_slice(b"\r\n");
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            b"Content-Disposition: form-data; name=\"file:upload-1\"; filename=\"report.png\"\r\n",
        );
        body.extend_from_slice(format!("Content-Type: {media_type}\r\n\r\n").as_bytes());
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

        let response = Self::http_client()
            .post(format!("{}/console/rpc/multipart", self.http_base_url))
            .bearer_auth(bearer)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body)
            .send()
            .unwrap_or_else(|error| {
                panic!(
                    "[{}] the Console did not answer the upload: {error}\n{}",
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

/// Launch the gateway over `state`: the mob with its roster of two, and the
/// Console over HTTP under JWT sign-in.
fn boot(label: &str, state: &Path, host_config: &Path, xdg_state: &Path) -> Gateway {
    let mut gateway = Gateway::start(label, xdg_state);
    let response = gateway.request(
        "meta/init",
        json!({
            "persistent_state": state,
            "mob_config": mob_config(),
            "has_roster_provider": true,
            "runtime_options": {
                "meerkat_config_path": host_config,
                "identity_bootstrap_mode": { "mode": "eager_materialize" },
                "http_listen": "127.0.0.1:0",
                "auth_config": {
                    "provider": "jwt",
                    "shared_secret": SECRET,
                    "email_allowlist": [USER_EMAIL]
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

/// Whether a Console answer carries no error.
fn answered(response: &Value) -> bool {
    response.get("error").is_none_or(Value::is_null)
}

/// The Console send to `courier` that asks its model for one `send_message`
/// call to `peer_id` with `body` and one attachment that names `blob_id`.
fn ask_courier_to_send(
    gateway: &Gateway,
    bearer: &str,
    ask: &str,
    peer_id: &str,
    body: &str,
    blob_id: &str,
) -> Value {
    let arguments = json!({
        "peer_id": peer_id,
        "body": body,
        "handling_mode": "queue",
        "attachments": [{ "blob_id": blob_id, "name": "report.png" }],
    });
    gateway.console_rpc(
        bearer,
        "meta/console/send",
        json!({
            "identity": COURIER,
            "content": format!("{ask} {CALL_TOOL}send_message {arguments}"),
            "origin": "console",
            "idempotency_key": format!("{ask}-key"),
            "handling_mode": "queue"
        }),
    )
}

#[test]
fn a_file_a_member_attaches_arrives_at_its_peer_as_a_reference_the_gateway_names() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let xdg_state = tempfile::tempdir().expect("XDG state dir");
    let log = Arc::new(Mutex::new(Vec::new()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let user = token("user-subject", USER_EMAIL);

    let mut gateway = boot("life-1", state.path(), &host_config, xdg_state.path());

    // STEP 1: the image enters the gateway's blob store through the
    // Console's own upload door.
    let uploaded = gateway.console_upload_image(&user, "image/png", IMAGE_BYTES);
    eprintln!("ROW step 1, meta/blob/upload: {uploaded}");
    assert!(
        answered(&uploaded),
        "the Console takes the image: {uploaded}\n{}",
        gateway.stderr_tail()
    );
    let blob_id = uploaded["result"]["blob_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the upload answers the blob's id: {uploaded}"))
        .to_string();
    assert_eq!(
        uploaded["result"]["size"],
        json!(IMAGE_BYTES.len()),
        "the store holds the image's bytes: {uploaded}"
    );

    // The receiving member's peer id, as the gateway's host reads it.
    let peer = gateway.call(
        "meta/cross_mob/peer_info",
        json!({ "member_id": ARCHIVIST }),
    );
    let peer_id = peer["peer_id"]
        .as_str()
        .unwrap_or_else(|| panic!("the gateway names the receiving member's peer id: {peer}"))
        .to_string();

    // STEP 2: the sending member's own model turn calls `send_message` with
    // an attachment that names the stored blob.
    let asked = ask_courier_to_send(
        &gateway,
        &user,
        FIRST_ASK,
        &peer_id,
        ARRIVING_BODY,
        &blob_id,
    );
    eprintln!("ROW step 2, the Console send that asks for the tool call: {asked}");
    assert!(
        answered(&asked),
        "the Console send to the sending member is accepted: {asked}\n{}",
        gateway.stderr_tail()
    );
    let tool_answered = gateway.eventually(SETTLE_TIMEOUT, || {
        !requests_where(&log, |request| {
            carries(request, FIRST_ASK) && last_message(request).0 == "tool"
        })
        .is_empty()
    });
    let first_tool_answers = requests_where(&log, |request| {
        carries(request, FIRST_ASK) && last_message(request).0 == "tool"
    });
    let first_tool_answer = first_tool_answers
        .first()
        .map(|request| last_message(request).1)
        .unwrap_or_default();
    eprintln!(
        "ROW step 2, the tool's answer the sending member's model reads: {first_tool_answer}"
    );
    assert!(
        tool_answered,
        "the sending member's turn reaches its tool call and reads the answer\n{}",
        gateway.stderr_tail()
    );
    assert!(
        first_tool_answer.contains("peer_message") && !first_tool_answer.contains("error"),
        "the message is sent: {first_tool_answer}"
    );

    // STEP 3: the reference arrives. The request the model gets for the
    // receiving member's turn holds the message and, before it, the host's
    // line for the attachment.
    let line = format!(
        "[attachment: \"report.png\", image/png, {} bytes, stored as blob {blob_id}]",
        IMAGE_BYTES.len()
    );
    let arrived = gateway.eventually(SETTLE_TIMEOUT, || {
        !requests_where(&log, |request| {
            carries(request, ARRIVING_BODY) && !carries(request, FIRST_ASK)
        })
        .is_empty()
    });
    let receiving = requests_where(&log, |request| {
        carries(request, ARRIVING_BODY) && !carries(request, FIRST_ASK)
    });
    eprintln!(
        "ROW step 3, the receiving member's model request: {}",
        receiving.first().unwrap_or(&Value::Null)
    );
    assert!(
        arrived,
        "the message reaches the receiving member's model\n{}",
        gateway.stderr_tail()
    );
    assert!(
        receiving.iter().all(|request| carries(request, &line)),
        "the receiving member is shown the reference, named by its own store: {line}\n{receiving:?}"
    );
    assert!(
        receiving
            .iter()
            .all(|request| carries(request, "Attachments of the peer message that follows")),
        "the line stands under the host's heading: {receiving:?}"
    );

    // STEP 4: a blob the store does not hold refuses the call before
    // anything is sent.
    let asked = ask_courier_to_send(
        &gateway,
        &user,
        SECOND_ASK,
        &peer_id,
        REFUSED_BODY,
        ABSENT_BLOB,
    );
    eprintln!("ROW step 4, the Console send that asks for the second tool call: {asked}");
    assert!(
        answered(&asked),
        "the second Console send to the sending member is accepted: {asked}\n{}",
        gateway.stderr_tail()
    );
    let refused = gateway.eventually(SETTLE_TIMEOUT, || {
        !requests_where(&log, |request| {
            carries(request, SECOND_ASK) && last_message(request).0 == "tool"
        })
        .is_empty()
    });
    let second_tool_answer = requests_where(&log, |request| {
        carries(request, SECOND_ASK) && last_message(request).0 == "tool"
    })
    .first()
    .map(|request| last_message(request).1)
    .unwrap_or_default();
    eprintln!(
        "ROW step 4, the tool's answer the sending member's model reads: {second_tool_answer}"
    );
    assert!(
        refused,
        "the sending member's second turn reaches its tool call and reads the answer\n{}",
        gateway.stderr_tail()
    );
    assert!(
        second_tool_answer.contains(
            "attachment_not_readable: attachment 0 is not readable here; nothing was sent"
        ),
        "the call is refused as not readable: {second_tool_answer}"
    );
    assert!(
        !second_tool_answer.contains(ABSENT_BLOB),
        "the refusal names no blob id: {second_tool_answer}"
    );

    // STEP 5: a later message is delivered, and the request the model gets
    // for the receiving member's turn on it holds that member's whole
    // conversation: the first message, the later one, and nothing of the
    // refused one. That nothing was sent does not rest on the tool's word.
    let asked = ask_courier_to_send(&gateway, &user, THIRD_ASK, &peer_id, LATER_BODY, &blob_id);
    eprintln!("ROW step 5, the Console send that asks for the third tool call: {asked}");
    assert!(
        answered(&asked),
        "the third Console send to the sending member is accepted: {asked}\n{}",
        gateway.stderr_tail()
    );
    let later_arrived = gateway.eventually(SETTLE_TIMEOUT, || {
        !requests_where(&log, |request| {
            carries(request, LATER_BODY) && !carries(request, FIRST_ASK)
        })
        .is_empty()
    });
    let later = requests_where(&log, |request| {
        carries(request, LATER_BODY) && !carries(request, FIRST_ASK)
    });
    assert!(
        later_arrived,
        "the later message reaches the receiving member's model\n{}",
        gateway.stderr_tail()
    );
    assert!(
        later.iter().all(|request| carries(request, ARRIVING_BODY)),
        "the receiving member's request holds its earlier delivery too: {later:?}"
    );
    assert!(
        later.iter().all(|request| !carries(request, REFUSED_BODY)),
        "the receiving member's conversation holds nothing of the refused message: {later:?}"
    );

    gateway.shutdown_and_reap();

    // After the gateway has drained and stopped, no request but the
    // sending member's own holds the refused message's body.
    let leaked = requests_where(&log, |request| {
        carries(request, REFUSED_BODY) && !carries(request, FIRST_ASK)
    });
    assert!(
        leaked.is_empty(),
        "the refused message reached nobody: {leaked:?}"
    );
}
