//! The member release door on the real gateway process: `meta/release_member`
//! on the stdio gateway and on the Console's request door.
//!
//! One `rpc_gateway --persistent` process is launched keyless over a state
//! directory of the test, with a launch mob whose profile has the mob tools
//! and a roster of one long-term agent. The Console is served over HTTP
//! under JWT sign-in. The model is a loopback chat-completions server run by
//! this test, which records every request: no provider is called.
//!
//! The members are seated as a real gateway seats them. The stdio host
//! spawns the plain member `seating` (`meta/spawn_member`). A send to it
//! carries a mark that makes the model call the agent tools `mob_create`
//! and `mob_spawn_member`: the seating member creates a mob of its own and
//! seats the plain member `survivor` in it, so the survivor reports its work
//! to the seating member's session. On a gateway neither a plain member nor
//! a long-term agent may seat a member in the launch mob with `spawn_member`
//! (it is refused by policy), so a mob a member made is where a member's own
//! tools seat a member. Every door refuses a request that names such a mob
//! with `mob_id` (`foreign_mob_target`). The stdio door names a member of
//! it with `member_mob_id` (the release and the host's dispatch); the
//! Console's release names it by the one string of its mob and its name
//! (`<mob id>/<name>`), as `meta/retire_member` is read, and refuses
//! `member_mob_id`. Setup work reaches the survivor as a person's turn on
//! the Console, a send every release before this one serves, so each row
//! meets the release and the host's dispatch at its own assertions.
//!
//! The request and answer shapes the rows assert are the member release
//! contract's (`tests/fixtures/release_member_contract_v1.json`), the file
//! both SDK suites read: a refusal's data holds at least the contract's
//! keys with the contract's values.
//!
//! - The stdio row: after the seating member's retire a dispatch to the
//!   survivor is refused with the data kind `member_operation_owner_ended`
//!   and no model request ever carries it; the stdio host's release answers the
//!   member; the dispatch is then admitted on the session the survivor had,
//!   with one model request that holds its earlier work.
//! - The Console row, under enforced access: a caller who holds the retire
//!   right for another member is refused for the survivor and may release
//!   the member it holds the right for; the caller who holds it for the
//!   survivor releases it; the dispatch is then admitted as above.
//! - The in-flight row: a release while the survivor's work is in flight is
//!   refused retryably on both doors, with authority retained.
//! - The candidate row: a candidate launch refuses the release on both
//!   doors, for a member of the launch mob and for one of a member-made mob.
//! - The refusals row: a long-term agent is refused typed on both doors, a
//!   name no member holds answers Core's refusal, a mob no member made is
//!   refused as a mob the gateway does not serve (stdio) or read as a name
//!   no member holds (Console), the stdio door refuses `member_mob_id` on a
//!   method that does not take it, and no agent is offered a release tool.
//! - The served-mob row: without `member_mob_id` the release is for a plain
//!   member of the served mob.
//! - The scope row: `member_mob_id` reaches a mob a member of the served
//!   mob made and no other mob of the launch: a hosted mob, the launch mob
//!   through a hosted mob's door and another mob's member-made mob are
//!   refused, their long-term agents with them.
//! - The reporting row: the release of the seating member names the member
//!   it seated in the mob it made, and on the Console only to a caller who
//!   may view that member.
//!
//! Meta's doors name no generation for a member of a member-made mob
//! (`meta/status_identity` answers `generation: null`), so the rows read its
//! session and the model's requests.

#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const LAUNCH_MOB: &str = "member-release-door-launch";
/// The mob a member creates with its own tools.
const CREATED_MOB: &str = "member-release-door-created";
const MODEL: &str = "member-release-door-test";
/// The profile of every member.
const PROFILE: &str = "worker";
/// The long-term agent of the launch's roster.
const AGENT: &str = "desk";
/// The plain member the host spawns: it seats the survivor and is retired.
const SEATING: &str = "seating";
/// The plain member the seating member's own tool call seats.
const SURVIVOR: &str = "survivor";
/// A second plain member the host spawns, for the access rows.
const BYSTANDER: &str = "bystander";
/// The mob the survivor creates with its own tools, and the member it
/// seats there.
const SECOND_MOB: &str = "member-release-door-second";
const SEATED: &str = "seated";
/// A mob the stdio host hosts beside the launch mob.
const HOSTED_MOB: &str = "member-release-door-hosted";
/// The plain member the host spawns in the hosted mob.
const HOSTED_MEMBER: &str = "lodger";
const SECRET: &str = "member-release-door-signing-key-with-enough-bytes";
const ISSUER: &str = "http://127.0.0.1/meta-gateway";
const AUDIENCE: &str = "persistent-gateway";
const OPERATOR_EMAIL: &str = "operator@example.com";
const VIEWER_EMAIL: &str = "viewer@example.com";

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const SETTLE_TIMEOUT: Duration = Duration::from_mins(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);
/// How long a row keeps watching the model after a refused send: a request
/// nobody is owed would show there.
const QUIET_WINDOW: Duration = Duration::from_secs(3);

fn mob_config(mob_id: &str) -> String {
    format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.{PROFILE}]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.{PROFILE}.tools]
comms = true
mob = true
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
display_name = "Member release door test model"
family = "{MODEL}"
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{LAUNCH_MOB}")));
    config.push_str(&realm_binding(&format!("mob.{CREATED_MOB}")));
    config.push_str(&realm_binding(&format!("mob.{HOSTED_MOB}")));
    config.push_str(&realm_binding(&format!("mob.{SECOND_MOB}")));
    config
}

fn roster_spec(identity: &str) -> Value {
    json!({
        "identity": identity,
        "profile": PROFILE,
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

/// Whether a model request carries `marker` in one of its user messages.
fn carries(request: &Value, marker: &str) -> bool {
    request["messages"].as_array().is_some_and(|messages| {
        messages
            .iter()
            .any(|message| message["role"] == "user" && message_text(message).contains(marker))
    })
}

/// The tool names a model request offers.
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

/// A request that carries this marker in a user message is not answered
/// while its model's hold is on: its run stays in flight until the test
/// releases it.
const HOLD_MARKER: &str = "HOLD-UNTIL-RELEASED";
/// A request whose own turn asks with a user message that carries
/// `SEAT-A-MEMBER:<name>;` is answered with one call of the member tool
/// `spawn_member` for a member of that name, and no text. The request that
/// follows it in the run holds the tool's answer and is answered with a
/// final text. A request's own turn is what follows its last assistant
/// message ([`scripted_call`]).
const SEAT_MARKER: &str = "SEAT-A-MEMBER:";

/// A request whose own turn asks with a user message that carries
/// `CREATE-A-MOB:<mob>/<member>;` is answered with one call of the agent
/// tool `mob_create` for a mob of that id. The request that carries that
/// call's answer is answered with one call of `mob_spawn_member`, which
/// seats a member of that name in that mob; the request after it with a
/// final text. Neither name holds `/`, `;` or two underscores in a row.
const CREATE_MARKER: &str = "CREATE-A-MOB:";

/// A request whose own turn asks with a user message that carries
/// `CHANGE-AN-AGENT:<tool>/<name>/<spec digest>;` is answered with one call
/// of that identity tool (`identity_archive` or `identity_remove`) for the
/// agent of that name, decided against that digest. The request that holds
/// the tool's answer is answered with a final text.
const CHANGE_MARKER: &str = "CHANGE-AN-AGENT:";

/// One tool call the model answers a request with.
struct Call {
    id: String,
    name: &'static str,
    arguments: Value,
}

/// What follows `marker` in `text`, up to the next `;`.
fn marked<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let rest = text.split(marker).nth(1)?;
    let value = rest.split(';').next()?.trim();
    (!value.is_empty()).then_some(value)
}

/// The call the model answers `request` with, read from the request's own
/// turn: the messages after its last assistant message. A tool's answer
/// there is what the turn waits on. Without one, the turn asks with its
/// last user message that carries a marker, which need not be the
/// request's last message: the runtime can put a notice of its own after
/// it (a member's first turn after its tool list changed ends with one).
/// A marker of an earlier turn stands before an assistant message and is
/// not read again. A limit: a marked message that lands in a turn that
/// waits on a tool's answer is not answered with its call, in that request
/// or a later one (the tool's answer is read first, and the assistant
/// message that follows puts the marker behind it). No row sends one then.
fn scripted_call(request: &Value) -> Option<Call> {
    let messages = request["messages"].as_array()?;
    let turn = messages
        .iter()
        .rposition(|message| message["role"] == "assistant")
        .map_or(messages.as_slice(), |at| &messages[at + 1..]);
    let answer = turn.iter().rev().find(|message| message["role"] == "tool");
    let asks = turn
        .iter()
        .rev()
        .filter(|message| message["role"] == "user")
        .map(message_text)
        .find(|text| {
            text.contains(SEAT_MARKER)
                || text.contains(CREATE_MARKER)
                || text.contains(CHANGE_MARKER)
        });
    if let (None, Some(text)) = (answer, asks) {
        if let Some(name) = marked(&text, SEAT_MARKER) {
            return Some(Call {
                id: format!("seat_{name}"),
                name: "spawn_member",
                arguments: json!({
                    "profile": PROFILE,
                    "member_id": name,
                    "runtime_mode": "turn_driven",
                }),
            });
        }
        if let Some(change) = marked(&text, CHANGE_MARKER) {
            let mut parts = change.splitn(3, '/');
            let tool = match parts.next()? {
                "identity_archive" => "identity_archive",
                "identity_remove" => "identity_remove",
                _ => return None,
            };
            let (name, digest) = (parts.next()?, parts.next()?);
            return Some(Call {
                id: format!("change__{tool}__{name}"),
                name: tool,
                arguments: json!({
                    "request_id": format!("{tool}-{name}"),
                    "name": name,
                    "expected_spec_digest": digest,
                }),
            });
        }
        let (mob, member) = marked(&text, CREATE_MARKER)?.split_once('/')?;
        return Some(Call {
            id: format!("create__{mob}__{member}"),
            name: "mob_create",
            arguments: json!({ "definition": { "id": mob, "profiles": { PROFILE: {
                "model": MODEL,
                "provider": "self_hosted",
                "external_addressable": true,
                "runtime_mode": "turn_driven",
                "tools": { "comms": true, "mob": true },
            } } } }),
        });
    }
    if let Some(answer) = answer {
        let created = answer["tool_call_id"].as_str()?.strip_prefix("create__")?;
        let (mob, member) = created.split_once("__")?;
        return Some(Call {
            id: format!("seat_in__{mob}__{member}"),
            name: "mob_spawn_member",
            arguments: json!({
                "mob_id": mob,
                "profile": PROFILE,
                "member_id": member,
                "runtime_mode": "turn_driven",
            }),
        });
    }
    None
}

/// What a test's model serves from: the log of every request it received,
/// and its hold.
#[derive(Clone, Default)]
struct Model {
    log: Arc<Mutex<Vec<Value>>>,
    hold_on: Arc<AtomicBool>,
    held: Arc<AtomicUsize>,
}

impl Model {
    /// How many of the recorded requests carry `marker` in a user message.
    fn requests_with(&self, marker: &str) -> usize {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|request| carries(request, marker))
            .count()
    }

    /// The recorded requests that carry `marker` in a user message.
    fn requests_carrying(&self, marker: &str) -> Vec<Value> {
        self.log
            .lock()
            .unwrap()
            .iter()
            .filter(|request| carries(request, marker))
            .cloned()
            .collect()
    }

    /// The text of the tool-role message that answers the call `call_id`, as
    /// a later request carries it.
    fn tool_answer(&self, call_id: &str) -> Option<String> {
        self.log.lock().unwrap().iter().rev().find_map(|request| {
            request["messages"].as_array().and_then(|messages| {
                messages
                    .iter()
                    .find(|message| message["role"] == "tool" && message["tool_call_id"] == call_id)
                    .map(message_text)
            })
        })
    }
}

async fn chat_completions(
    axum::extract::State(model): axum::extract::State<Model>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let asks_hold = carries(&request, HOLD_MARKER);
    let call = scripted_call(&request);
    model.log.lock().unwrap().push(request);
    if asks_hold && model.hold_on.load(Ordering::SeqCst) {
        model.held.fetch_add(1, Ordering::SeqCst);
        while model.hold_on.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let payload = match call {
        Some(call) => {
            let delta = json!({ "choices": [{ "delta": { "tool_calls": [{
                "index": 0,
                "id": call.id,
                "type": "function",
                "function": { "name": call.name, "arguments": call.arguments.to_string() },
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
    /// The roster its host answers the roster callback with, as it is when
    /// the callback arrives.
    roster: Arc<Mutex<Vec<Value>>>,
}

impl Gateway {
    /// One gateway process. Its session identities go below `xdg_state`, a
    /// directory of this test, and no provider key reaches it.
    fn start(label: &str, xdg_state: &Path, roster: Arc<Mutex<Vec<Value>>>) -> Self {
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
            roster,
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
        let start = sink.len().saturating_sub(40);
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

    /// One request of the stdio host: the whole response, within the
    /// ordinary bound.
    fn stdio(&mut self, method: &str, params: Value) -> Value {
        self.request(method, params, RPC_TIMEOUT)
    }

    /// One request of the stdio host that must succeed: its result.
    fn call(&mut self, method: &str, params: Value) -> Value {
        let response = self.stdio(method, params);
        assert!(
            response.get("error").is_none(),
            "[{}] {method} failed: {response}\n{}",
            self.label,
            self.stderr_tail()
        );
        response["result"].clone()
    }

    /// The launch's roster callback is answered with the rig's roster as
    /// it is now: the launch mob's one long-term agent, until a row takes
    /// it out.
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
                    "result": self.roster.lock().unwrap().clone(),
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

/// Launch the gateway over `state`: the launch mob with its roster and the
/// Console over HTTP under JWT sign-in. `options` are further runtime
/// options of the launch.
fn boot(
    label: &str,
    state: &Path,
    host_config: &Path,
    xdg_state: &Path,
    roster: Arc<Mutex<Vec<Value>>>,
    options: Value,
) -> Gateway {
    let mut gateway = Gateway::start(label, xdg_state, roster);
    let mut runtime_options = json!({
        "meerkat_config_path": host_config,
        "identity_bootstrap_mode": { "mode": "eager_materialize" },
        "http_listen": "127.0.0.1:0",
        "auth_config": {
            "provider": "jwt",
            "shared_secret": SECRET,
            "email_allowlist": [OPERATOR_EMAIL, VIEWER_EMAIL]
        }
    });
    if let (Some(base), Some(extra)) = (runtime_options.as_object_mut(), options.as_object()) {
        for (key, value) in extra {
            base.insert(key.clone(), value.clone());
        }
    }
    let response = gateway.request(
        "meta/init",
        json!({
            "persistent_state": state,
            "mob_config": mob_config(LAUNCH_MOB),
            "has_roster_provider": true,
            "runtime_options": runtime_options,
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

/// The directories, the model and the host's roster of one row.
struct Rig {
    state: tempfile::TempDir,
    config_dir: tempfile::TempDir,
    xdg_state: tempfile::TempDir,
    model: Model,
    /// What the host's roster lists: the launch mob's one long-term agent.
    /// A row that changes it has the gateway refresh its roster
    /// (`meta/reconcile_identity`), and a later launch on this rig is
    /// answered with the roster as the row left it.
    roster: Arc<Mutex<Vec<Value>>>,
}

impl Rig {
    fn new() -> Self {
        let model = Model::default();
        let base_url = start_model(model.clone());
        let config_dir = tempfile::tempdir().expect("config dir");
        std::fs::write(
            config_dir.path().join("config.toml"),
            host_config_text(&base_url),
        )
        .expect("write host config");
        Self {
            state: tempfile::tempdir().expect("state dir"),
            config_dir,
            xdg_state: tempfile::tempdir().expect("XDG state dir"),
            model,
            roster: Arc::new(Mutex::new(vec![roster_spec(AGENT)])),
        }
    }

    fn boot(&self, label: &str, options: Value) -> Gateway {
        boot(
            label,
            self.state.path(),
            &self.config_dir.path().join("config.toml"),
            self.xdg_state.path(),
            Arc::clone(&self.roster),
            options,
        )
    }
}

/// The seating member's turn: the one that creates the mob and seats the
/// survivor.
const WORK_P: &str = "RELEASE-ROW-WORK-P";
/// Work the survivor does before the seating member is retired.
const WORK_A: &str = "RELEASE-ROW-WORK-A";
/// The dispatch refused the survivor after the seating member's retire.
const WORK_B: &str = "RELEASE-ROW-WORK-B";
/// The dispatch made after the release.
const WORK_C: &str = "RELEASE-ROW-WORK-C";
/// Work in flight at a release.
const WORK_D: &str = "RELEASE-ROW-WORK-D";
/// A second dispatch refused the survivor, after a refused release.
const WORK_H: &str = "RELEASE-ROW-WORK-H";
/// A Console send to the survivor while its dispatches are refused.
const WORK_F: &str = "RELEASE-ROW-WORK-F";
/// The survivor's own turn that creates a mob and seats a member in it.
const WORK_Q: &str = "RELEASE-ROW-WORK-Q";
/// A dispatch to the survivor after a restart of the gateway.
const WORK_E: &str = "RELEASE-ROW-WORK-E";

/// The member release contract both SDK suites read.
fn contract() -> Value {
    serde_json::from_str(include_str!("fixtures/release_member_contract_v1.json"))
        .expect("the member release contract parses")
}

/// The error of a response: its code and its data.
fn refusal(response: &Value) -> Option<(i64, Value)> {
    let error = response.get("error").filter(|error| !error.is_null())?;
    Some((
        error["code"].as_i64().unwrap_or_default(),
        error["data"].clone(),
    ))
}

/// Whether `data` holds every key of `expected` with its value.
fn holds(data: &Value, expected: &Value) -> bool {
    expected.as_object().is_some_and(|expected| {
        expected
            .iter()
            .all(|(key, value)| data.get(key) == Some(value))
    })
}

/// `response` is the contract's refusal `name`: its code, and data that
/// holds the contract's.
fn assert_refusal(response: &Value, name: &str, context: &str) {
    let expected = &contract()["refusals"][name];
    let (code, data) = refusal(response)
        .unwrap_or_else(|| panic!("{context}: answered, not refused as {name}: {response}"));
    assert_eq!(
        Some(code),
        expected["code"].as_i64(),
        "{context}: the code of the {name} refusal: {response}"
    );
    assert!(
        holds(&data, &expected["data"]),
        "{context}: the data does not hold the contract's {name} data: {response}"
    );
}

/// `response` is the contract's refusal of a dispatch to a member whose
/// seating member ended.
fn assert_dispatch_refused(response: &Value, context: &str) {
    let expected = &contract()["refused_send_before_release"];
    let (code, data) = refusal(response)
        .unwrap_or_else(|| panic!("{context}: the dispatch was admitted: {response}"));
    assert_eq!(
        Some(code),
        expected["code"].as_i64(),
        "{context}: {response}"
    );
    assert!(
        holds(&data, &expected["data"]),
        "{context}: the refused dispatch does not carry the contract's data: {response}"
    );
}

/// `response` is the contract's result: its required keys and none beyond
/// its optional ones, naming `member` of `mob`, the members `reporting` to
/// it, and whether this release recorded that the mob stands although the
/// member that created it was retired (`kept`: the first release in such a
/// mob). The call addressed the member: `release` is Meerkat's `released`
/// or `nothing_to_release` (a row that is about the word pins it with
/// [`assert_release_word`]), the answer names the member's session, and it
/// carries no `keep_not_recorded`: no keep was owed and left unrecorded.
fn assert_released(
    response: &Value,
    mob: &str,
    member: &str,
    reporting: &[(&str, &str)],
    kept: bool,
    context: &str,
) {
    assert!(
        refusal(response).is_none(),
        "{context}: the release was refused: {response}"
    );
    let result = &response["result"];
    let keys: Vec<&str> = result
        .as_object()
        .map(|result| result.keys().map(String::as_str).collect())
        .unwrap_or_default();
    let contract = contract();
    let listed = |name: &str| -> Vec<String> {
        contract[name]
            .as_array()
            .map(|keys| {
                keys.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let (required, optional) = (listed("result_keys"), listed("result_optional_keys"));
    for key in &required {
        assert!(
            keys.contains(&key.as_str()),
            "{context}: the result lacks the contract's key {key}: {response}"
        );
    }
    for key in &keys {
        assert!(
            required.iter().chain(&optional).any(|listed| listed == key),
            "{context}: the result holds a key the contract does not list, {key}: {response}"
        );
    }
    let reporting: Vec<Value> = reporting
        .iter()
        .map(|(mob, member)| json!({ "mob_id": mob, "agent_identity": member }))
        .collect();
    assert_eq!(
        (
            &result["mob_id"],
            &result["agent_identity"],
            &result["reporting_members"],
            &result["mob_kept"]
        ),
        (
            &json!(mob),
            &json!(member),
            &Value::Array(reporting),
            &json!(kept)
        ),
        "{context}: the release did not answer the member, the members that report to it and \
         whether it kept the mob: {response}"
    );
    assert!(
        matches!(
            result["release"].as_str(),
            Some("released" | "nothing_to_release")
        ),
        "{context}: the release did not address the member: {response}"
    );
    assert!(
        result["session_id"]
            .as_str()
            .is_some_and(|session| !session.is_empty()),
        "{context}: the release names no session of the member: {response}"
    );
    assert!(
        result.get("keep_not_recorded").is_none(),
        "{context}: the release answers a keep it did not record: {response}"
    );
}

/// The answer's `release` is exactly `word`, Meerkat's word for what the
/// call did to the member.
fn assert_release_word(response: &Value, word: &str, context: &str) {
    assert_eq!(
        response["result"]["release"],
        json!(word),
        "{context}: {response}"
    );
}

/// A well-formed session id that no member of a row is on.
const NOBODYS_SESSION: &str = "018f6f3a-0000-7000-8000-00000000ffff";

/// The whole answer of a release that addressed nobody: `stale`, the member
/// named as asked, nobody listed, nothing kept, and neither optional member
/// (no session, no keep left unrecorded).
fn assert_stale(response: &Value, mob: &str, member: &str, context: &str) {
    assert!(
        refusal(response).is_none(),
        "{context}: the release was refused: {response}"
    );
    assert_eq!(
        response["result"],
        json!({
            "mob_id": mob,
            "agent_identity": member,
            "release": "stale",
            "reporting_members": [],
            "mob_kept": false
        }),
        "{context}: not the stale answer: {response}"
    );
}

/// The refusal of an `expected_session_id` that is empty or no string: the
/// door's own, before anything is released.
fn assert_invalid_expected_session(response: &Value, context: &str) {
    assert_eq!(
        (&response["error"]["code"], &response["error"]["message"]),
        (
            &json!(-32602),
            &json!("expected_session_id must be a non-empty string")
        ),
        "{context}: {response}"
    );
}

/// The session a release answer names.
fn released_session(response: &Value) -> Option<&str> {
    response["result"]["session_id"].as_str()
}

/// Whether a refusal says the member is busy: the one a release is asked
/// again after.
fn is_busy(response: &Value) -> bool {
    refusal(response).is_some_and(|(_, data)| data["kind"] == "mob_lifecycle_operation_pending")
}

/// The door a release is asked on.
#[derive(Clone, Copy)]
enum Door {
    Stdio,
    Console,
}

/// One launch of a row: its rig, its gateway and its two Console callers.
struct Row {
    rig: Rig,
    gateway: Gateway,
    /// The Console caller the rows release with.
    operator: String,
    /// A second Console caller, for the access row.
    viewer: String,
}

impl Row {
    fn launch(label: &str, rig: Rig, options: Value) -> Self {
        let gateway = rig.boot(label, options);
        Self {
            rig,
            gateway,
            operator: token("operator-subject", OPERATOR_EMAIL),
            viewer: token("viewer-subject", VIEWER_EMAIL),
        }
    }

    /// The state the rows start from: the stdio host spawned the seating
    /// member, the seating member's turn created a mob and seated the
    /// survivor in it by its own tool calls, and the survivor did work A.
    fn seated(label: &str, rig: Rig, options: Value) -> Self {
        let mut row = Self::launch(label, rig, options);
        row.gateway.call(
            "meta/spawn_member",
            json!({ "profile": PROFILE, "meerkat_id": SEATING }),
        );
        let create = format!("{WORK_P} {CREATE_MARKER}{CREATED_MOB}/{SURVIVOR};");
        row.gateway.call(
            "meta/send_message",
            json!({ "member_id": SEATING, "content": create }),
        );
        let turn_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_P) >= 3);
        let seated = row
            .rig
            .model
            .tool_answer(&format!("seat_in__{CREATED_MOB}__{SURVIVOR}"));
        eprintln!(
            "OBS [{label}] the seating member's turn: {} model requests; mob_spawn_member answered: {seated:?}",
            row.rig.model.requests_with(WORK_P)
        );
        assert!(
            turn_ran,
            "setup: the seating member's turn did not create its mob and seat the survivor\n{}",
            row.gateway.stderr_tail()
        );
        assert!(
            eventually(SETTLE_TIMEOUT, || row.survivor_session().is_some()),
            "setup: the Console reads no session of the survivor\n{}",
            row.gateway.stderr_tail()
        );
        // Work A reaches the survivor as a person's turn on the Console,
        // a send every release before this one serves: the rows meet the
        // member release and the host's dispatch at their own assertions.
        let work_a = row.console_send(&row.operator, WORK_A, &format!("{label}-work-a"));
        assert_eq!(
            work_a["result"]["status"],
            json!("accepted"),
            "setup: work A was not taken: {work_a}"
        );
        assert!(
            eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_A) >= 1),
            "setup: work A did not reach the model"
        );
        row
    }

    /// The survivor as a stdio request names it: its name and the mob it
    /// sits in.
    fn survivor() -> Value {
        json!({ "member_id": SURVIVOR, "member_mob_id": CREATED_MOB })
    }

    /// The survivor as a Console release names it: the one string of its
    /// mob and its name, as `meta/retire_member` is read.
    fn survivor_by_one_string() -> Value {
        json!({ "member_id": format!("{CREATED_MOB}/{SURVIVOR}") })
    }

    /// A Console send of `work` to the survivor by `bearer`: a person's
    /// turn.
    fn console_send(&self, bearer: &str, work: &str, key: &str) -> Value {
        self.gateway.console_rpc(
            bearer,
            "meta/console/send",
            json!({
                "identity": SURVIVOR,
                "member_mob_id": CREATED_MOB,
                "content": work,
                "origin": "console",
                "idempotency_key": key,
                "handling_mode": "queue"
            }),
        )
    }

    /// One dispatch of `work` to the survivor by the stdio host.
    fn dispatch(&mut self, work: &str) -> Value {
        let mut params = Self::survivor();
        params["content"] = json!(work);
        self.gateway.stdio("meta/send_message", params)
    }

    /// The session the Console reads for the survivor.
    fn survivor_session(&self) -> Option<String> {
        self.gateway.console_rpc(
            &self.operator,
            "meta/status_identity",
            json!({ "identity": SURVIVOR, "member_mob_id": CREATED_MOB }),
        )["result"]["session_id"]
            .as_str()
            .map(str::to_owned)
    }

    /// One release on `door`; `bearer` is the Console caller.
    fn release(&mut self, door: Door, bearer: &str, params: Value) -> Value {
        match door {
            Door::Stdio => self.gateway.stdio("meta/release_member", params),
            Door::Console => self
                .gateway
                .console_rpc(bearer, "meta/release_member", params),
        }
    }

    /// A release asked again while the member is busy (its last turn is
    /// still ending): the first answer that is not the busy refusal, and how
    /// many busy refusals came before it.
    fn release_when_idle(&mut self, door: Door, bearer: &str, params: Value) -> (Value, usize) {
        let mut busy = 0;
        loop {
            let answer = self.release(door, bearer, params.clone());
            if !is_busy(&answer) || busy >= 240 {
                return (answer, busy);
            }
            busy += 1;
            thread::sleep(Duration::from_millis(250));
        }
    }

    /// The dispatch of work C and what became of it: its answer, the model
    /// requests that carry it, and the survivor's session after it.
    fn work_c(&mut self) -> (Value, Vec<Value>, Option<String>) {
        let admitted = self.dispatch(WORK_C);
        if refusal(&admitted).is_none() {
            eventually(SETTLE_TIMEOUT, || self.rig.model.requests_with(WORK_C) >= 1);
        }
        thread::sleep(QUIET_WINDOW);
        let carrying = self.rig.model.requests_carrying(WORK_C);
        let after = self.survivor_session();
        (admitted, carrying, after)
    }
}

/// What the rows assert of the dispatch after a release: admitted by the
/// session the survivor had, which it still has, with exactly one model
/// request, the earlier work in it, and the refused work in none.
fn assert_serves_again(
    row: &Row,
    before: Option<&String>,
    work_c: &(Value, Vec<Value>, Option<String>),
    refused: &[&str],
    context: &str,
) {
    let (admitted, carrying, after) = work_c;
    assert!(before.is_some(), "{context}: no session was read before");
    assert_eq!(
        admitted["result"]["accepted"],
        json!(true),
        "{context}: the dispatch after the release was not admitted: {admitted}"
    );
    assert_eq!(
        admitted["result"]["session_id"].as_str(),
        before.map(String::as_str),
        "{context}: the dispatch was not admitted by the session the survivor had"
    );
    assert_eq!(
        after.as_ref(),
        before,
        "{context}: the survivor did not keep its session"
    );
    assert_eq!(
        carrying.len(),
        1,
        "{context}: not exactly one model request carries the dispatch"
    );
    assert!(
        carries(&carrying[0], WORK_A),
        "{context}: the request does not hold the survivor's earlier work"
    );
    for work in refused {
        assert_eq!(
            row.rig.model.requests_with(work),
            0,
            "{context}: a model request carries the refused {work}"
        );
    }
}

/// The stdio door. After the seating member's retire a dispatch to the
/// survivor is refused typed and asks the model nothing; the stdio host's
/// release answers the member; the dispatch is then admitted on the session
/// the survivor had, with one model request that holds its earlier work.
#[test]
fn the_stdio_host_releases_a_survivor_of_a_retired_seating_member_and_its_dispatch_is_admitted() {
    let mut row = Row::seated("stdio", Rig::new(), json!({}));
    let before = row.survivor_session();

    let retired = row
        .gateway
        .stdio("meta/retire_member", json!({ "member_id": SEATING }));
    let refused = row.dispatch(WORK_B);

    // The Console's send is a person's turn, which is taken for such a
    // member: it is admitted while the dispatches are refused, so it shows
    // no refusal and no release.
    let persons_turn = row.console_send(&row.operator, WORK_F, "release-row-f");
    let persons_turn_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_F) >= 1);
    let still_refused = row.dispatch(WORK_H);

    let (released, busy) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    let work_c = row.work_c();
    eprintln!(
        "ROW stdio | retire: {retired} | dispatch B: {refused} | Console send F while refused: {persons_turn}; reached the model={persons_turn_ran} | dispatch H after it: {still_refused} | release (after {busy} busy answers): {released} | dispatch C: {} | session before={before:?} after={:?} | requests carrying C={}, B={}, H={}",
        work_c.0,
        work_c.2,
        work_c.1.len(),
        row.rig.model.requests_with(WORK_B),
        row.rig.model.requests_with(WORK_H)
    );
    // A second release of the same member: the keep is recorded already,
    // so this one records nothing.
    let (again, _) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    eprintln!("ROW stdio | a second release of the survivor: {again}");
    row.gateway.shutdown_and_reap();

    assert!(
        refusal(&retired).is_none(),
        "the seating member's retire failed: {retired}"
    );
    assert_released(
        &again,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "a second release after the one that kept the mob",
    );
    assert_dispatch_refused(&refused, "the dispatch after the retire");
    assert_eq!(
        persons_turn["result"]["status"],
        json!("accepted"),
        "the Console's send, a person's turn, was not taken: {persons_turn}"
    );
    assert!(
        persons_turn_ran,
        "the Console's send did not reach the model"
    );
    assert_dispatch_refused(&still_refused, "the dispatch after the Console's send");
    assert_released(
        &released,
        CREATED_MOB,
        SURVIVOR,
        &[],
        true,
        "the stdio release",
    );
    assert_release_word(&released, "released", "the stdio release");
    assert_serves_again(
        &row,
        before.as_ref(),
        &work_c,
        &[WORK_B, WORK_H],
        "after the stdio release",
    );
}

/// The access file of the Console row: both callers view every member; the
/// operator holds the retire right for the survivor in its mob, the viewer
/// for the bystander of the launch mob. A rule names a member of a mob a
/// member made as the Console does, by its mob and its name
/// (`<mob id>/<name>`): a bare name is a member of the launch mob.
fn access_toml() -> String {
    format!(
        r#"enabled = true
admins = ["root@example.com"]

[[rules]]
id = "both-view-every-member"
subjects = ["{OPERATOR_EMAIL}", "{VIEWER_EMAIL}"]
actions = ["agent.view"]
mobs = ["*"]

[[rules]]
id = "operator-retires-the-survivor"
subjects = ["{OPERATOR_EMAIL}"]
actions = ["agent.retire", "agent.send"]
agents = ["{CREATED_MOB}/{SURVIVOR}"]

[[rules]]
id = "viewer-retires-the-bystander"
subjects = ["{VIEWER_EMAIL}"]
actions = ["agent.retire"]
agents = ["{BYSTANDER}"]
"#
    )
}

/// The Console door, under enforced access. The retire right is judged for
/// the member the request names, in the mob it names: a caller who holds it
/// for another member is refused for the survivor, and releases the member
/// it holds the right for; the caller who holds it for the survivor
/// releases it, and the dispatch is then admitted on the survivor's session.
#[test]
fn a_console_caller_releases_a_survivor_only_under_the_retire_right_for_that_member() {
    let rig = Rig::new();
    let access = rig.config_dir.path().join("access.toml");
    std::fs::write(&access, access_toml()).expect("write the access file");
    let mut row = Row::seated("console", rig, json!({ "access_config_path": access }));
    row.gateway.call(
        "meta/spawn_member",
        json!({ "profile": PROFILE, "meerkat_id": BYSTANDER }),
    );
    let before = row.survivor_session();
    let (operator, viewer) = (row.operator.clone(), row.viewer.clone());

    let retired = row
        .gateway
        .stdio("meta/retire_member", json!({ "member_id": SEATING }));
    let refused = row.dispatch(WORK_B);

    let denied = row.release(Door::Console, &viewer, Row::survivor_by_one_string());
    let still_refused = row.dispatch(WORK_H);
    let (viewers_own, _) =
        row.release_when_idle(Door::Console, &viewer, json!({ "member_id": BYSTANDER }));
    let operators_other = row.release(Door::Console, &operator, json!({ "member_id": BYSTANDER }));

    let (released, busy) =
        row.release_when_idle(Door::Console, &operator, Row::survivor_by_one_string());
    let work_c = row.work_c();
    eprintln!(
        "ROW console | retire: {retired} | dispatch B: {refused} | viewer's release of the survivor: {denied} | dispatch H: {still_refused} | viewer's release of the bystander: {viewers_own} | operator's release of the bystander: {operators_other} | operator's release of the survivor (after {busy} busy answers): {released} | dispatch C: {} | session before={before:?} after={:?} | requests carrying C={}",
        work_c.0,
        work_c.2,
        work_c.1.len()
    );
    row.gateway.shutdown_and_reap();

    assert!(
        refusal(&retired).is_none(),
        "the seating member's retire failed: {retired}"
    );
    assert_dispatch_refused(&refused, "the dispatch after the retire");
    assert_refusal(
        &denied,
        "access_denied",
        "a caller with the retire right for another member",
    );
    assert_dispatch_refused(&still_refused, "the dispatch after the refused release");
    assert_released(
        &viewers_own,
        LAUNCH_MOB,
        BYSTANDER,
        &[],
        false,
        "the release of the member the caller holds the right for",
    );
    assert_refusal(
        &operators_other,
        "access_denied",
        "a caller with the retire right for the survivor, asking for another member",
    );
    assert_released(
        &released,
        CREATED_MOB,
        SURVIVOR,
        &[],
        true,
        "the Console release",
    );
    assert_serves_again(
        &row,
        before.as_ref(),
        &work_c,
        &[WORK_B, WORK_H],
        "after the Console release",
    );
}

/// A release while the survivor's work is in flight is refused retryably on
/// both doors, with authority retained, and moves nothing; once the work
/// ended the release answers.
#[test]
fn a_release_with_the_members_work_in_flight_is_refused_retryably_on_both_doors() {
    let mut row = Row::seated("in-flight", Rig::new(), json!({}));
    let before = row.survivor_session();
    let operator = row.operator.clone();

    row.rig.model.hold_on.store(true, Ordering::SeqCst);
    // The work in flight is a person's turn on the Console, which every
    // release before this one serves: the row meets the release itself.
    let held = row.console_send(
        &operator,
        &format!("{WORK_D} {HOLD_MARKER}"),
        "in-flight-work-d",
    );
    let in_flight = eventually(SETTLE_TIMEOUT, || {
        row.rig.model.held.load(Ordering::SeqCst) >= 1
    });
    let by_stdio = row.release(Door::Stdio, "", Row::survivor());
    let by_console = row.release(Door::Console, &operator, Row::survivor_by_one_string());
    let during = row.survivor_session();
    row.rig.model.hold_on.store(false, Ordering::SeqCst);
    let (released, busy) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    let with_d = row.rig.model.requests_with(WORK_D);
    eprintln!(
        "ROW in-flight | dispatch D: {held}; held at the model={in_flight} | stdio release: {by_stdio} | Console release: {by_console} | session before={before:?} during={during:?} | release once the work ended (after {busy} busy answers): {released} | requests carrying D={with_d}"
    );
    row.gateway.shutdown_and_reap();

    assert_eq!(
        held["result"]["status"],
        json!("accepted"),
        "work D was not taken: {held}"
    );
    assert!(in_flight, "work D did not reach the model");
    assert_refusal(
        &by_stdio,
        "work_in_flight",
        "the stdio release with work in flight",
    );
    assert_refusal(
        &by_console,
        "work_in_flight",
        "the Console release with work in flight",
    );
    assert_eq!(during, before, "a refused release moved the member");
    assert_released(
        &released,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "the release once the work ended",
    );
    assert_eq!(with_d, 1, "work D was not asked of the model exactly once");
}

/// A candidate launch acts nowhere: it refuses the release on both doors,
/// for a member of the launch mob and for a member of a member-made mob.
#[test]
fn a_candidate_launch_refuses_the_release_on_both_doors() {
    let mut row = Row::seated("authoritative", Rig::new(), json!({}));
    row.gateway.call(
        "meta/spawn_member",
        json!({ "profile": PROFILE, "meerkat_id": BYSTANDER }),
    );
    row.gateway.shutdown_and_reap();
    let Row { rig, operator, .. } = row;

    let mut candidate = rig.boot(
        "candidate",
        json!({ "mob_composition": { "authority": "candidate" } }),
    );
    let mut answers = Vec::new();
    for (params, on_console) in [
        (
            json!({ "member_id": BYSTANDER }),
            json!({ "member_id": BYSTANDER }),
        ),
        (Row::survivor(), Row::survivor_by_one_string()),
    ] {
        let by_stdio = candidate.stdio("meta/release_member", params.clone());
        let by_console = candidate.console_rpc(&operator, "meta/release_member", on_console);
        eprintln!("ROW candidate | release {params} | stdio: {by_stdio} | Console: {by_console}");
        answers.push((params, by_stdio, by_console));
    }
    drop(candidate);

    for (params, by_stdio, by_console) in &answers {
        assert_refusal(
            by_stdio,
            "candidate_launch",
            &format!("the candidate's stdio door, {params}"),
        );
        assert_refusal(
            by_console,
            "candidate_launch",
            &format!("the candidate's Console door, {params}"),
        );
    }
}

/// The refusals that are not about work: a long-term agent is refused typed
/// on both doors (it is released by `meta/retire`); a name no member holds
/// answers Core's refusal; a mob no member made is refused as a mob the
/// gateway does not serve. And no agent is offered a release.
#[test]
fn the_release_refuses_a_long_term_agent_and_unknown_targets_and_is_no_agent_tool() {
    let mut row = Row::seated("refusals", Rig::new(), json!({}));
    let operator = row.operator.clone();
    let doors = [("stdio", Door::Stdio), ("Console", Door::Console)];

    let mut agent = Vec::new();
    let mut nobody = Vec::new();
    let mut nobody_there = Vec::new();
    let mut no_mob = Vec::new();
    for (name, door) in doors {
        agent.push((
            name,
            row.release(door, &operator, json!({ "member_id": AGENT })),
        ));
        nobody.push((
            name,
            row.release(door, &operator, json!({ "member_id": "nobody" })),
        ));
        // The stdio door names a member's mob in `member_mob_id`; the
        // Console names it in the one string of the mob and the name.
        let (there, nowhere) = match door {
            Door::Stdio => (
                json!({ "member_id": "nobody", "member_mob_id": CREATED_MOB }),
                json!({ "member_id": SURVIVOR, "member_mob_id": "no-such-mob" }),
            ),
            Door::Console => (
                json!({ "member_id": format!("{CREATED_MOB}/nobody") }),
                json!({ "member_id": format!("no-such-mob/{SURVIVOR}") }),
            ),
        };
        nobody_there.push((name, row.release(door, &operator, there)));
        no_mob.push((name, row.release(door, &operator, nowhere)));
    }
    // The Console's release does not take `member_mob_id`, and the stdio
    // door refuses the field on every method that does not take it: a
    // retire or a respawn that carried it would act on the served mob's
    // member of that name.
    let console_field = row.release(Door::Console, &operator, Row::survivor());
    let mut stdio_field = Vec::new();
    for method in ["meta/retire_member", "meta/respawn_member"] {
        stdio_field.push((
            method,
            row.gateway.stdio(
                method,
                json!({ "member_id": SEATING, "member_mob_id": CREATED_MOB }),
            ),
        ));
    }
    // The seating member was neither retired nor respawned by the refused
    // requests: its release answers it, with the member it seated. It is
    // read before any release of the survivor, which ends the report.
    let before = row.survivor_session();
    let (seating_after, _) =
        row.release_when_idle(Door::Stdio, "", json!({ "member_id": SEATING }));
    // One string of a mob and a name. The Console reads it as its other
    // methods that take the field do: the member of the nested mob, for a
    // caller answered for it alone. The stdio door takes the two values
    // only and reads the string as a name of the served mob.
    let one_string = format!("{CREATED_MOB}/{SURVIVOR}");
    let stdio_one_string = row.release(Door::Stdio, &operator, json!({ "member_id": one_string }));
    let (console_one_string, _) =
        row.release_when_idle(Door::Console, &operator, json!({ "member_id": one_string }));
    // The stdio send names a member's mob with the same field, for the
    // same mobs; the Console's send recovery does not take it.
    let send_no_mob = row.gateway.stdio(
        "meta/send_message",
        json!({ "member_id": SURVIVOR, "member_mob_id": "no-such-mob", "content": WORK_H }),
    );
    let recovery = row.gateway.console_rpc(
        &operator,
        "meta/console/recover_send",
        json!({
            "identity": SURVIVOR,
            "member_mob_id": CREATED_MOB,
            "origin": "console",
            "idempotency_key": "release-row-none"
        }),
    );
    let capabilities = row.gateway.stdio("meta/capabilities", json!({}));
    // The survivor's next dispatch is the fact the refused sends are read
    // against.
    let (survivor_after, _) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    let work_c = row.work_c();
    let offered: Vec<(&str, Vec<String>)> =
        [("the seating member", WORK_P), ("the survivor", WORK_A)]
            .into_iter()
            .map(|(who, work)| {
                (
                    who,
                    row.rig
                        .model
                        .requests_carrying(work)
                        .first()
                        .map(offered_tools)
                        .unwrap_or_default(),
                )
            })
            .collect();
    eprintln!(
        "ROW refusals | long-term agent: {agent:?} | a name no member holds: {nobody:?} | in the member-made mob: {nobody_there:?} | a mob no member made: {no_mob:?} | by one string, stdio: {stdio_one_string} | by one string, Console: {console_one_string} | Console release with member_mob_id: {console_field} | stdio methods that do not take member_mob_id: {stdio_field:?} | the seating member's release after them: {seating_after} | the survivor's release: {survivor_after} | dispatch C: {} | stdio send to a mob no member made: {send_no_mob} | Console send recovery with member_mob_id: {recovery} | tools offered: {offered:?}",
        work_c.0
    );
    row.gateway.shutdown_and_reap();

    for (door, answer) in &agent {
        assert_refusal(
            answer,
            "long_term_agent",
            &format!("{door}: a long-term agent"),
        );
        assert_eq!(
            answer["error"]["data"]["identity"],
            json!(AGENT),
            "{door}: the refusal names the agent"
        );
    }
    for (door, answer) in nobody.iter().chain(&nobody_there) {
        let (code, data) = refusal(answer)
            .unwrap_or_else(|| panic!("{door}: a name no member holds was released: {answer}"));
        assert_eq!(code, -32602, "{door}: {answer}");
        assert!(
            data.get("kind").is_none(),
            "{door}: a name no member holds is refused as Core refuses it: {answer}"
        );
    }
    for (door, answer) in &no_mob {
        let (code, data) = refusal(answer)
            .unwrap_or_else(|| panic!("{door}: a mob no member made was served: {answer}"));
        assert_eq!(code, -32602, "{door}: {answer}");
        if *door == "stdio" {
            assert_eq!(
                (&data["kind"], &data["requested_mob_id"]),
                (&json!("foreign_mob_target"), &json!("no-such-mob")),
                "{door}: a mob no member made is refused as a mob the gateway does not serve: {answer}"
            );
        } else {
            // The Console reads a string that reaches no member the caller
            // is answered for as a name of the request's mob: the answer
            // is the one of a name no member holds.
            assert!(
                data.get("kind").is_none(),
                "{door}: a mob no member made is not answered as an absent member: {answer}"
            );
        }
    }
    assert_eq!(
        console_field["error"]["data"]["kind"],
        json!("member_mob_id_not_accepted"),
        "the Console's release took member_mob_id: {console_field}"
    );
    for (method, answer) in &stdio_field {
        let (code, data) = refusal(answer)
            .unwrap_or_else(|| panic!("{method} took member_mob_id on the stdio door: {answer}"));
        assert_eq!(code, -32602, "{method}: {answer}");
        assert!(
            data.get("kind").is_none(),
            "{method}: the stdio door refuses the field as invalid params, with no kind: {answer}"
        );
    }
    assert_released(
        &seating_after,
        LAUNCH_MOB,
        SEATING,
        &[(CREATED_MOB, SURVIVOR)],
        false,
        "the seating member after the refused retire and respawn",
    );
    assert_released(
        &survivor_after,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "the survivor after the seating member's release",
    );
    assert_serves_again(
        &row,
        before.as_ref(),
        &work_c,
        &[WORK_H],
        "after the refused requests",
    );
    let (code, data) = refusal(&stdio_one_string).unwrap_or_else(|| {
        panic!("the stdio door read one string as a mob and a name: {stdio_one_string}")
    });
    assert_eq!(code, -32602, "{stdio_one_string}");
    assert!(
        data.get("kind").is_none(),
        "the stdio door reads one string as a name of the served mob: {stdio_one_string}"
    );
    assert_released(
        &console_one_string,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "the Console release by the one string of a mob and a name",
    );
    assert_eq!(
        (
            &send_no_mob["error"]["data"]["kind"],
            &send_no_mob["error"]["data"]["requested_mob_id"]
        ),
        (&json!("foreign_mob_target"), &json!("no-such-mob")),
        "the stdio send to a mob no member made is refused as a mob the gateway does not serve: {send_no_mob}"
    );
    assert_eq!(
        recovery["error"]["data"]["kind"],
        json!("member_mob_id_not_accepted"),
        "the Console's send recovery took member_mob_id: {recovery}"
    );
    assert!(
        capabilities.to_string().contains("\"meta/release_member\""),
        "meta/capabilities does not list the method"
    );
    for (who, tools) in &offered {
        assert!(
            tools.iter().any(|tool| tool == "mob_retire_member"),
            "{who} was not offered the mob tools: {tools:?}"
        );
        let releases: Vec<&String> = tools
            .iter()
            .filter(|tool| tool.contains("release"))
            .collect();
        assert!(
            releases.is_empty(),
            "{who} was offered a release tool: {releases:?}"
        );
    }
}

/// Without `member_mob_id` the release is for a plain member of the served
/// mob: it answers the member, and the member's next send is admitted on
/// the session it had, with its earlier work in the request.
#[test]
fn a_release_without_a_member_mob_is_for_a_plain_member_of_the_served_mob() {
    let mut row = Row::launch("served", Rig::new(), json!({}));
    let operator = row.operator.clone();
    row.gateway.call(
        "meta/spawn_member",
        json!({ "profile": PROFILE, "meerkat_id": BYSTANDER }),
    );
    let send = |row: &mut Row, work: &str| {
        row.gateway.stdio(
            "meta/send_message",
            json!({ "member_id": BYSTANDER, "content": work }),
        )
    };
    let first = send(&mut row, WORK_A);
    let first_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_A) >= 1);

    let (released, busy) =
        row.release_when_idle(Door::Stdio, "", json!({ "member_id": BYSTANDER }));
    let second = send(&mut row, WORK_C);
    let second_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_C) >= 1);
    thread::sleep(QUIET_WINDOW);
    let carrying = row.rig.model.requests_carrying(WORK_C);
    let (by_console, _) =
        row.release_when_idle(Door::Console, &operator, json!({ "member_id": BYSTANDER }));
    eprintln!(
        "ROW served | send A: {first} | stdio release (after {busy} busy answers): {released} | send C: {second} | requests carrying C={} | Console release: {by_console}",
        carrying.len()
    );
    row.gateway.shutdown_and_reap();

    assert!(
        refusal(&first).is_none() && first_ran,
        "work A did not run: {first}"
    );
    assert_released(
        &released,
        LAUNCH_MOB,
        BYSTANDER,
        &[],
        false,
        "the stdio release",
    );
    assert!(
        refusal(&second).is_none() && second_ran,
        "work C did not run: {second}"
    );
    assert_eq!(
        second["result"]["session_id"], first["result"]["session_id"],
        "the released member was not sent to on the session it had"
    );
    assert_eq!(
        carrying.len(),
        1,
        "not exactly one model request carries work C"
    );
    assert!(
        carries(&carrying[0], WORK_A),
        "the request for work C does not hold the member's earlier work"
    );
    assert_released(
        &by_console,
        LAUNCH_MOB,
        BYSTANDER,
        &[],
        false,
        "the Console release",
    );
}

/// A member of the served mob that its host adopted with
/// `mob/adopt_member_identity_declaration` is a plain member to the release:
/// once the adoption has converged the stdio door releases it and names the
/// session it had, the Console's release then finds nothing live, and the
/// member's next send is admitted on that session with its earlier work in
/// the request. `meta/retire`, the release of a long-term agent, refuses
/// such a member typed (`identity_host_adopted`).
#[test]
fn a_member_its_host_adopted_is_released_as_a_plain_member() {
    let mut row = Row::launch("adopted", Rig::new(), json!({}));
    let operator = row.operator.clone();
    row.gateway.call(
        "meta/spawn_member",
        json!({ "profile": PROFILE, "meerkat_id": BYSTANDER }),
    );
    let send = |row: &mut Row, work: &str| {
        row.gateway.stdio(
            "meta/send_message",
            json!({ "member_id": BYSTANDER, "content": work }),
        )
    };
    let first = send(&mut row, WORK_A);
    let first_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_A) >= 1);
    let session = first["result"]["session_id"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_default();

    // The adoption states the member as the mob holds it: its runtime mode
    // and its labels are read from the member list.
    let members = row.gateway.stdio("meta/list_members", json!({}));
    let entry = members["result"]
        .as_array()
        .and_then(|members| {
            members
                .iter()
                .find(|member| member["agent_identity"] == json!(BYSTANDER))
        })
        .cloned()
        .unwrap_or(Value::Null);
    let adopted = row.gateway.stdio(
        "mob/adopt_member_identity_declaration",
        json!({
            "mob_id": LAUNCH_MOB,
            "agent_identity": BYSTANDER,
            "request_id": "release-row-adoption",
            "precondition": "expected_absent",
            "declaration_scope": "release-row",
            "declaration_revision": 1,
            "session": {
                "session_id": session,
                "lineage_id": format!("session:{session}"),
                "lineage_generation": 0,
                "authority_policy": "require_existing"
            },
            "member": {
                "profile_name": PROFILE,
                "runtime_mode": entry["runtime_mode"],
                "labels": entry["labels"],
                "execution": { "execution": "controlling_session" }
            },
            "owned_wiring": [],
            "convergence": { "kind": "drain", "max_wait_ms": 5000 }
        }),
    );
    // The adoption converges on its own: the member is seated again on its
    // session. Until then a release or a send meets the member in between.
    let condition = |row: &mut Row| {
        row.gateway.stdio(
            "mob/member_tool_declaration",
            json!({ "mob_id": LAUNCH_MOB, "agent_identity": BYSTANDER }),
        )["result"]["convergence"]["condition"]
            .clone()
    };
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let mut converged = condition(&mut row);
    while converged != json!("converged") && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(250));
        converged = condition(&mut row);
    }

    let retire = row
        .gateway
        .stdio("meta/retire", json!({ "identity": BYSTANDER }));
    let (released, busy) =
        row.release_when_idle(Door::Stdio, "", json!({ "member_id": BYSTANDER }));
    let (by_console, _) =
        row.release_when_idle(Door::Console, &operator, json!({ "member_id": BYSTANDER }));
    let second = send(&mut row, WORK_C);
    let second_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_C) >= 1);
    thread::sleep(QUIET_WINDOW);
    let carrying = row.rig.model.requests_carrying(WORK_C);
    eprintln!(
        "ROW adopted | send A: {first} | the member as listed: {entry} | adoption: {adopted} | convergence: {converged} | meta/retire: {retire} | stdio release (after {busy} busy answers): {released} | Console release: {by_console} | send C: {second} | requests carrying C={}",
        carrying.len()
    );
    row.gateway.shutdown_and_reap();

    assert!(
        refusal(&first).is_none() && first_ran && !session.is_empty(),
        "work A did not run on a session: {first}"
    );
    assert_eq!(
        adopted["result"]["adoption"]["outcome"],
        json!("adopted"),
        "the host's adoption of the member was not taken: {adopted}"
    );
    assert_eq!(
        converged,
        json!("converged"),
        "the adoption did not converge"
    );
    assert_eq!(
        refusal(&retire).map(|(_, data)| data["kind"].clone()),
        Some(json!("identity_host_adopted")),
        "meta/retire did not refuse the adopted member by its kind: {retire}"
    );
    assert_released(
        &released,
        LAUNCH_MOB,
        BYSTANDER,
        &[],
        false,
        "the stdio release of the adopted member",
    );
    assert_release_word(&released, "released", "the stdio release");
    assert_eq!(
        released_session(&released),
        Some(session.as_str()),
        "the stdio release did not name the session the member had: {released}"
    );
    assert_released(
        &by_console,
        LAUNCH_MOB,
        BYSTANDER,
        &[],
        false,
        "the Console release of the adopted member",
    );
    assert_release_word(
        &by_console,
        "nothing_to_release",
        "the Console release after the stdio release",
    );
    assert!(
        refusal(&second).is_none() && second_ran,
        "work C did not run: {second}"
    );
    assert_eq!(
        second["result"]["session_id"],
        json!(session),
        "the released member was not sent to on the session it had: {second}"
    );
    assert_eq!(
        carrying.len(),
        1,
        "not exactly one model request carries work C"
    );
    assert!(
        carries(&carrying[0], WORK_A),
        "the request for work C does not hold the member's earlier work"
    );
}

/// A release that names the session it expects (`expected_session_id`), for
/// a plain member of the served mob, on both doors. A value that is empty
/// or no string is refused as invalid parameters before anything is
/// released. While the member is on another session, or the value is no
/// session id, the call answers `stale` and does nothing: the member's live
/// session is still there for the release that follows, which names the
/// member's own session, answers `released` and names that session. A send
/// then wakes the member on the same session, and the Console door releases
/// it by that session the same way.
#[test]
fn a_release_that_expects_a_session_releases_only_a_member_on_it() {
    let mut row = Row::launch("expected", Rig::new(), json!({}));
    let operator = row.operator.clone();
    row.gateway.call(
        "meta/spawn_member",
        json!({ "profile": PROFILE, "meerkat_id": BYSTANDER }),
    );
    let send = |row: &mut Row, work: &str| {
        row.gateway.stdio(
            "meta/send_message",
            json!({ "member_id": BYSTANDER, "content": work }),
        )
    };
    let expecting =
        |session: &str| json!({ "member_id": BYSTANDER, "expected_session_id": session });
    let first = send(&mut row, WORK_A);
    let first_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_A) >= 1);
    let session = first["result"]["session_id"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_default();

    let empty = row.release(Door::Stdio, "", expecting(""));
    let no_string = row.release(
        Door::Console,
        &operator,
        json!({ "member_id": BYSTANDER, "expected_session_id": 7 }),
    );
    let (other_stdio, _) = row.release_when_idle(Door::Stdio, "", expecting(NOBODYS_SESSION));
    let (other_console, _) =
        row.release_when_idle(Door::Console, &operator, expecting(NOBODYS_SESSION));
    let (no_session_id, _) = row.release_when_idle(Door::Stdio, "", expecting("no-session-id"));
    let (own_stdio, busy) = row.release_when_idle(Door::Stdio, "", expecting(&session));
    let second = send(&mut row, WORK_C);
    let second_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_C) >= 1);
    let (own_console, _) = row.release_when_idle(Door::Console, &operator, expecting(&session));
    eprintln!(
        "ROW expected | send A: {first} | empty value, stdio: {empty} | no string, Console: {no_string} | another session, stdio: {other_stdio} | another session, Console: {other_console} | no session id, stdio: {no_session_id} | the member's session, stdio (after {busy} busy answers): {own_stdio} | send C: {second} | the member's session, Console: {own_console}"
    );
    row.gateway.shutdown_and_reap();

    assert!(
        refusal(&first).is_none() && first_ran && !session.is_empty(),
        "work A did not run on a session: {first}"
    );
    assert_invalid_expected_session(&empty, "an empty value on the stdio door");
    assert_invalid_expected_session(&no_string, "a value that is no string on the Console");
    assert_stale(
        &other_stdio,
        LAUNCH_MOB,
        BYSTANDER,
        "another session on the stdio door",
    );
    assert_stale(
        &other_console,
        LAUNCH_MOB,
        BYSTANDER,
        "another session on the Console",
    );
    assert_stale(
        &no_session_id,
        LAUNCH_MOB,
        BYSTANDER,
        "a value that is no session id",
    );
    assert_released(
        &own_stdio,
        LAUNCH_MOB,
        BYSTANDER,
        &[],
        false,
        "the member's own session on the stdio door",
    );
    assert_release_word(
        &own_stdio,
        "released",
        "the stale calls before it released nothing",
    );
    assert_eq!(
        released_session(&own_stdio),
        Some(session.as_str()),
        "the stdio release did not name the member's session: {own_stdio}"
    );
    assert!(
        refusal(&second).is_none() && second_ran,
        "work C did not run: {second}"
    );
    assert_eq!(
        second["result"]["session_id"],
        json!(session),
        "the released member was not woken on the session it had: {second}"
    );
    assert_released(
        &own_console,
        LAUNCH_MOB,
        BYSTANDER,
        &[],
        false,
        "the member's own session on the Console",
    );
    assert_release_word(&own_console, "released", "the Console release");
    assert_eq!(
        released_session(&own_console),
        Some(session.as_str()),
        "the Console release did not name the member's session: {own_console}"
    );
}

/// The same expectation for a member of a mob a member made, where
/// Meerkat's release by the mob set judges it: another session answers
/// `stale` on both doors and releases nobody, and the survivor's own
/// session releases it and is named.
#[test]
fn a_release_that_expects_a_session_of_a_member_made_mobs_member_is_judged_by_meerkat() {
    let mut row = Row::seated("expected-made", Rig::new(), json!({}));
    let operator = row.operator.clone();
    let before = row.survivor_session().unwrap_or_default();
    let expecting = |mut params: Value, session: &str| {
        params["expected_session_id"] = json!(session);
        params
    };

    let (other_stdio, _) =
        row.release_when_idle(Door::Stdio, "", expecting(Row::survivor(), NOBODYS_SESSION));
    let (other_console, _) = row.release_when_idle(
        Door::Console,
        &operator,
        expecting(Row::survivor_by_one_string(), NOBODYS_SESSION),
    );
    let (own, busy) = row.release_when_idle(Door::Stdio, "", expecting(Row::survivor(), &before));
    // The survivor is woken again by the host's dispatch, on the session it
    // had, and the Console then releases it by that session the same way.
    let woken = row.work_c();
    let (own_console, _) = row.release_when_idle(
        Door::Console,
        &operator,
        expecting(Row::survivor_by_one_string(), &before),
    );
    eprintln!(
        "ROW expected-made | session before={before:?} | another session, stdio: {other_stdio} | another session, Console: {other_console} | the survivor's session, stdio (after {busy} busy answers): {own} | dispatch C: {} | the survivor's session, Console: {own_console}",
        woken.0
    );
    row.gateway.shutdown_and_reap();

    assert!(!before.is_empty(), "no session of the survivor was read");
    assert_stale(
        &other_stdio,
        CREATED_MOB,
        SURVIVOR,
        "another session on the stdio door",
    );
    assert_stale(
        &other_console,
        CREATED_MOB,
        SURVIVOR,
        "another session on the Console",
    );
    assert_released(
        &own,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "the survivor's own session",
    );
    assert_release_word(
        &own,
        "released",
        "the stale calls before it released nothing",
    );
    assert_eq!(
        released_session(&own),
        Some(before.as_str()),
        "the release did not name the survivor's session: {own}"
    );
    assert_eq!(
        (
            &woken.0["result"]["accepted"],
            woken.0["result"]["session_id"].as_str(),
            woken.1.len()
        ),
        (&json!(true), Some(before.as_str()), 1),
        "the released survivor was not woken on the session it had: {}",
        woken.0
    );
    assert_released(
        &own_console,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "the survivor's own session on the Console",
    );
    assert_release_word(&own_console, "released", "the Console release");
    assert_eq!(
        released_session(&own_console),
        Some(before.as_str()),
        "the Console release did not name the survivor's session: {own_console}"
    );
}

/// A release that expects a session, for a seat nobody holds in the served
/// mob, on both doors: the seat a retired member left, and a name no member
/// ever held. Each answers `stale` and is no refusal: the caller named a
/// session, and the member on it is not there. Without the expectation the
/// same names answer Meerkat's refusal of a member the mob does not hold
/// (the refusals row).
#[test]
fn a_release_that_expects_a_session_answers_stale_for_a_seat_nobody_holds() {
    let mut row = Row::launch("expected-empty", Rig::new(), json!({}));
    let operator = row.operator.clone();
    row.gateway.call(
        "meta/spawn_member",
        json!({ "profile": PROFILE, "meerkat_id": BYSTANDER }),
    );
    let first = row.gateway.stdio(
        "meta/send_message",
        json!({ "member_id": BYSTANDER, "content": WORK_A }),
    );
    let first_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_A) >= 1);
    let session = first["result"]["session_id"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_default();
    let expecting =
        |name: &str, session: &str| json!({ "member_id": name, "expected_session_id": session });

    let retired = row
        .gateway
        .stdio("meta/retire_member", json!({ "member_id": BYSTANDER }));
    let listed = |row: &mut Row| {
        row.gateway.stdio("meta/list_members", json!({}))["result"]
            .as_array()
            .is_some_and(|members| {
                members
                    .iter()
                    .any(|member| member["agent_identity"] == json!(BYSTANDER))
            })
    };
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    while listed(&mut row) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(250));
    }
    let gone = !listed(&mut row);

    let left_stdio = row.release(Door::Stdio, "", expecting(BYSTANDER, &session));
    let left_console = row.release(Door::Console, &operator, expecting(BYSTANDER, &session));
    let never_stdio = row.release(Door::Stdio, "", expecting("nobody", NOBODYS_SESSION));
    let never_console = row.release(Door::Console, &operator, expecting("nobody", &session));
    let plain = row.release(Door::Stdio, "", json!({ "member_id": BYSTANDER }));
    eprintln!(
        "ROW expected-empty | send A: {first} | retire: {retired} | off the member list={gone} | the retired member's seat, stdio: {left_stdio} | Console: {left_console} | a name no member held, stdio: {never_stdio} | Console: {never_console} | the retired member's seat without the expectation: {plain}"
    );
    row.gateway.shutdown_and_reap();

    assert!(
        refusal(&first).is_none() && first_ran && !session.is_empty(),
        "work A did not run on a session: {first}"
    );
    assert!(
        refusal(&retired).is_none() && gone,
        "the member was not retired: {retired}"
    );
    assert_stale(
        &left_stdio,
        LAUNCH_MOB,
        BYSTANDER,
        "the retired member's seat on the stdio door",
    );
    assert_stale(
        &left_console,
        LAUNCH_MOB,
        BYSTANDER,
        "the retired member's seat on the Console",
    );
    assert_stale(
        &never_stdio,
        LAUNCH_MOB,
        "nobody",
        "a name no member held on the stdio door",
    );
    assert_stale(
        &never_console,
        LAUNCH_MOB,
        "nobody",
        "a name no member held on the Console",
    );
    assert!(
        refusal(&plain).is_some(),
        "a release without the expectation, of a seat nobody holds, was not refused: {plain}"
    );
}

/// The access file of the unseen-member row: the operator views and may
/// retire the bystander; the viewer may retire it and holds no view right
/// for it.
fn unseen_access_toml() -> String {
    format!(
        r#"enabled = true
admins = ["root@example.com"]

[[rules]]
id = "operator-views-and-retires-the-bystander"
subjects = ["{OPERATOR_EMAIL}"]
actions = ["agent.view", "agent.retire"]
agents = ["{BYSTANDER}"]

[[rules]]
id = "viewer-retires-the-bystander-unseen"
subjects = ["{VIEWER_EMAIL}"]
actions = ["agent.retire"]
agents = ["{BYSTANDER}"]
"#
    )
}

/// The member's session in a Console release answer is for a caller who may
/// view the member. A caller who holds the retire right for a member and no
/// view right for it releases it and is answered without the member's
/// session; a caller who may view it is answered with it.
#[test]
fn a_console_release_names_the_members_session_only_to_a_caller_who_may_view_it() {
    let rig = Rig::new();
    let access = rig.config_dir.path().join("access.toml");
    std::fs::write(&access, unseen_access_toml()).expect("write the access file");
    let mut row = Row::launch("unseen", rig, json!({ "access_config_path": access }));
    let (operator, viewer) = (row.operator.clone(), row.viewer.clone());
    row.gateway.call(
        "meta/spawn_member",
        json!({ "profile": PROFILE, "meerkat_id": BYSTANDER }),
    );
    let send = |row: &mut Row, work: &str| {
        row.gateway.stdio(
            "meta/send_message",
            json!({ "member_id": BYSTANDER, "content": work }),
        )
    };
    let first = send(&mut row, WORK_A);
    let first_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_A) >= 1);
    let session = first["result"]["session_id"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_default();

    let (unseen, _) =
        row.release_when_idle(Door::Console, &viewer, json!({ "member_id": BYSTANDER }));
    let second = send(&mut row, WORK_C);
    let second_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_C) >= 1);
    let (seen, _) =
        row.release_when_idle(Door::Console, &operator, json!({ "member_id": BYSTANDER }));
    eprintln!(
        "ROW unseen | send A: {first} | release by a caller with no view right: {unseen} | send C: {second} | release by a caller who may view: {seen}"
    );
    row.gateway.shutdown_and_reap();

    assert!(
        refusal(&first).is_none() && first_ran && !session.is_empty(),
        "work A did not run on a session: {first}"
    );
    assert!(
        refusal(&unseen).is_none(),
        "the caller with the retire right was refused: {unseen}"
    );
    assert_release_word(&unseen, "released", "the release by the unseen caller");
    assert_eq!(
        released_session(&unseen),
        None,
        "a caller with no view right was told the member's session: {unseen}"
    );
    assert!(
        refusal(&second).is_none() && second_ran,
        "work C did not run: {second}"
    );
    assert_released(
        &seen,
        LAUNCH_MOB,
        BYSTANDER,
        &[],
        false,
        "the release by a caller who may view the member",
    );
    assert_eq!(
        released_session(&seen),
        Some(session.as_str()),
        "the caller who may view the member was not told its session: {seen}"
    );
}

/// The scope of `member_mob_id` on the stdio door: a mob a member of the
/// served mob made, and no other. The mob set the gateway asks holds every
/// mob of the launch, so a mob's presence there is not the scope: a mob
/// the host hosts, the launch mob named through a hosted mob's door, and a
/// mob another mob's member made are each refused as a mob the gateway
/// does not serve, for the release and for the send, and the long-term
/// agent among them is not released past its own door. A hosted mob's own
/// member is released on that mob's door. The survivor is still reached by
/// the launch door.
#[test]
fn the_stdio_door_reaches_only_mobs_the_served_mobs_members_made() {
    let mut row = Row::seated("scope", Rig::new(), json!({}));
    row.gateway.call(
        "meta/mobs/create",
        json!({ "mob_config": mob_config(HOSTED_MOB) }),
    );
    row.gateway.call(
        "meta/spawn_member",
        json!({ "mob_id": HOSTED_MOB, "profile": PROFILE, "meerkat_id": HOSTED_MEMBER }),
    );
    let before = row.survivor_session();

    let asks = [
        (
            "the launch door, a release of a hosted mob's member",
            "meta/release_member",
            json!({ "member_id": HOSTED_MEMBER, "member_mob_id": HOSTED_MOB }),
        ),
        (
            "the launch door, a send to a hosted mob's member",
            "meta/send_message",
            json!({ "member_id": HOSTED_MEMBER, "member_mob_id": HOSTED_MOB, "content": WORK_H }),
        ),
        (
            "a hosted mob's door, a release of the launch mob's long-term agent",
            "meta/release_member",
            json!({ "mob_id": HOSTED_MOB, "member_id": AGENT, "member_mob_id": LAUNCH_MOB }),
        ),
        (
            "a hosted mob's door, a release of a member of the launch mob",
            "meta/release_member",
            json!({ "mob_id": HOSTED_MOB, "member_id": SEATING, "member_mob_id": LAUNCH_MOB }),
        ),
        (
            "a hosted mob's door, a release in a mob a member of the launch mob made",
            "meta/release_member",
            json!({ "mob_id": HOSTED_MOB, "member_id": SURVIVOR, "member_mob_id": CREATED_MOB }),
        ),
        (
            "a hosted mob's door, a send into a mob a member of the launch mob made",
            "meta/send_message",
            json!({
                "mob_id": HOSTED_MOB,
                "member_id": SURVIVOR,
                "member_mob_id": CREATED_MOB,
                "content": WORK_H
            }),
        ),
    ];
    let mut answers = Vec::new();
    for (what, method, params) in asks {
        let named = params["member_mob_id"].clone();
        answers.push((what, named, row.gateway.stdio(method, params)));
    }
    let own_member = row.gateway.stdio(
        "meta/release_member",
        json!({ "mob_id": HOSTED_MOB, "member_id": HOSTED_MEMBER }),
    );
    let (released, busy) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    let work_c = row.work_c();
    eprintln!(
        "ROW scope | refused: {answers:?} | the hosted mob's own member on its door: {own_member} | the survivor by the launch door (after {busy} busy answers): {released} | dispatch C: {} | requests carrying C={}, H={}",
        work_c.0,
        work_c.1.len(),
        row.rig.model.requests_with(WORK_H)
    );
    row.gateway.shutdown_and_reap();

    for (what, named, answer) in &answers {
        let (code, data) =
            refusal(answer).unwrap_or_else(|| panic!("{what}: the request was served: {answer}"));
        assert_eq!(code, -32602, "{what}: {answer}");
        assert_eq!(
            (&data["kind"], &data["requested_mob_id"]),
            (&json!("foreign_mob_target"), named),
            "{what}: not refused as a mob the gateway does not serve: {answer}"
        );
    }
    assert_released(
        &own_member,
        HOSTED_MOB,
        HOSTED_MEMBER,
        &[],
        false,
        "a hosted mob's own member on its own door",
    );
    assert_released(
        &released,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "the survivor by the launch door",
    );
    assert_serves_again(
        &row,
        before.as_ref(),
        &work_c,
        &[WORK_H],
        "after the refused requests",
    );
}

/// The access file of the reporting row: the operator views every member;
/// the viewer views the seating member and is denied the view of the
/// survivor; both hold the retire right for the seating member.
fn reporting_access_toml() -> String {
    format!(
        r#"enabled = true
admins = ["root@example.com"]

[[rules]]
id = "operator-views-every-member"
subjects = ["{OPERATOR_EMAIL}"]
actions = ["agent.view"]
mobs = ["*"]

[[rules]]
id = "operator-sends-to-the-survivor"
subjects = ["{OPERATOR_EMAIL}"]
actions = ["agent.send"]
agents = ["{CREATED_MOB}/{SURVIVOR}"]

[[rules]]
id = "viewer-views-the-seating-member"
subjects = ["{VIEWER_EMAIL}"]
actions = ["agent.view"]
agents = ["{SEATING}"]

[[rules]]
id = "viewer-does-not-view-the-survivor"
effect = "deny"
subjects = ["{VIEWER_EMAIL}"]
actions = ["agent.view"]
agents = ["{CREATED_MOB}/{SURVIVOR}"]

[[rules]]
id = "both-retire-the-seating-member"
subjects = ["{OPERATOR_EMAIL}", "{VIEWER_EMAIL}"]
actions = ["agent.retire"]
agents = ["{SEATING}"]
"#
    )
}

/// The release of the seating member names the member it seated, which
/// sits in the mob the seating member made: the list is read across mobs,
/// as Meerkat's own release answers it. On the Console a caller who may
/// not view that member is not told of it; a caller who may is. After the
/// release the survivor's dispatch is refused typed, until the survivor is
/// released too; its dispatch is then admitted on the session it had.
#[test]
fn a_release_of_the_seating_member_names_the_member_it_seated_to_who_may_view_it() {
    let rig = Rig::new();
    let access = rig.config_dir.path().join("access.toml");
    std::fs::write(&access, reporting_access_toml()).expect("write the access file");
    let mut row = Row::seated("reporting", rig, json!({ "access_config_path": access }));
    let before = row.survivor_session();
    let (operator, viewer) = (row.operator.clone(), row.viewer.clone());
    let seating = json!({ "member_id": SEATING });

    let (to_the_viewer, _) = row.release_when_idle(Door::Console, &viewer, seating.clone());
    let (to_the_operator, _) = row.release_when_idle(Door::Console, &operator, seating.clone());
    let (to_the_host, _) = row.release_when_idle(Door::Stdio, "", seating);
    let refused = row.dispatch(WORK_B);
    let (released, busy) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    let work_c = row.work_c();
    eprintln!(
        "ROW reporting | the seating member's release, to a Console caller denied the view of the survivor: {to_the_viewer} | to a Console caller who views it: {to_the_operator} | to the stdio host: {to_the_host} | dispatch B: {refused} | the survivor's release (after {busy} busy answers): {released} | dispatch C: {} | session before={before:?} after={:?} | requests carrying C={}, B={}",
        work_c.0,
        work_c.2,
        work_c.1.len(),
        row.rig.model.requests_with(WORK_B)
    );
    row.gateway.shutdown_and_reap();

    assert_released(
        &to_the_viewer,
        LAUNCH_MOB,
        SEATING,
        &[],
        false,
        "the release answered to a caller who may not view the survivor",
    );
    assert_released(
        &to_the_operator,
        LAUNCH_MOB,
        SEATING,
        &[(CREATED_MOB, SURVIVOR)],
        false,
        "the release answered to a caller who views the survivor",
    );
    assert_released(
        &to_the_host,
        LAUNCH_MOB,
        SEATING,
        &[(CREATED_MOB, SURVIVOR)],
        false,
        "the release answered to the stdio host",
    );
    assert_dispatch_refused(&refused, "the dispatch after the seating member's release");
    assert_released(
        &released,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "the survivor's release",
    );
    assert_serves_again(
        &row,
        before.as_ref(),
        &work_c,
        &[WORK_B],
        "after both releases",
    );
}

/// The release of a member of a member-made mob names the member it seated
/// in turn. The survivor's own turn creates a mob and seats a member in it
/// by its own tool calls; the survivor's release then lists that member,
/// with the mob it sits in, on the stdio door and on the Console. No access
/// is enforced here, so the Console answers the release's own list: it
/// rests on no record a view holds of the member seated a moment earlier
/// (under enforced access the reporting row reads the list for a member
/// the Console read before). The survivor's turn is a person's turn on the
/// Console, so the row meets the release at its own assertion.
/// Nobody was retired, so no release keeps a mob.
#[test]
fn a_release_of_a_member_of_a_member_made_mob_names_the_member_it_seated() {
    let mut row = Row::seated("chain", Rig::new(), json!({}));
    let operator = row.operator.clone();
    let asked = row.console_send(
        &operator,
        &format!("{WORK_Q} {CREATE_MARKER}{SECOND_MOB}/{SEATED};"),
        "chain-work-q",
    );
    let seat_call = format!("seat_in__{SECOND_MOB}__{SEATED}");
    let seated = eventually(SETTLE_TIMEOUT, || {
        row.rig.model.tool_answer(&seat_call).is_some()
    });
    let seat_answer = row.rig.model.tool_answer(&seat_call);
    let (by_stdio, busy) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    let (by_console, _) =
        row.release_when_idle(Door::Console, &operator, Row::survivor_by_one_string());
    eprintln!(
        "ROW chain | the survivor's own turn: {asked}; mob_spawn_member answered: {seat_answer:?} | the survivor's release on stdio (after {busy} busy answers): {by_stdio} | on the Console: {by_console}"
    );
    row.gateway.shutdown_and_reap();

    assert_eq!(
        asked["result"]["status"],
        json!("accepted"),
        "setup: the survivor's own turn was not taken: {asked}"
    );
    assert!(
        seated,
        "setup: the survivor's turn did not create its mob and seat a member"
    );
    assert_released(
        &by_stdio,
        CREATED_MOB,
        SURVIVOR,
        &[(SECOND_MOB, SEATED)],
        false,
        "the release of a member-made mob's member on stdio",
    );
    assert_released(
        &by_console,
        CREATED_MOB,
        SURVIVOR,
        &[(SECOND_MOB, SEATED)],
        false,
        "the release of a member-made mob's member on the Console",
    );
}

/// A mob a release kept stands after a restart of the gateway. The seating
/// member is retired and the survivor released, which records that its mob
/// is kept. The gateway is shut down and started again on the same state.
/// The mob is then listed, and a dispatch to the survivor with no further
/// release is admitted by the session it had before, with exactly one
/// model request that holds its earlier work.
#[test]
fn a_mob_a_release_kept_stands_after_a_restart_of_the_gateway() {
    let mut row = Row::seated("restart", Rig::new(), json!({}));
    let before = row.survivor_session();
    let retired = row
        .gateway
        .stdio("meta/retire_member", json!({ "member_id": SEATING }));
    let (released, busy) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    let work_c = row.work_c();
    row.gateway.shutdown_and_reap();
    let Row { rig, operator, .. } = row;

    let mut restarted = rig.boot("restarted", json!({}));
    let mobs = restarted.stdio("meta/mobs/list", json!({}));
    let mut dispatch = Row::survivor();
    dispatch["content"] = json!(WORK_E);
    let served = restarted.stdio("meta/send_message", dispatch);
    let reached = eventually(SETTLE_TIMEOUT, || rig.model.requests_with(WORK_E) >= 1);
    let carrying = rig.model.requests_carrying(WORK_E);
    let console_reads = restarted.console_rpc(
        &operator,
        "meta/status_identity",
        json!({ "identity": SURVIVOR, "member_mob_id": CREATED_MOB }),
    );
    eprintln!(
        "ROW restart | retire: {retired} | release (after {busy} busy answers): {released} | dispatch C: {} | after the restart, meta/mobs/list: {mobs} | dispatch E: {served}; reached the model={reached}; requests carrying E={} | the Console reads the survivor: {console_reads} | session before={before:?}",
        work_c.0,
        carrying.len()
    );
    restarted.shutdown_and_reap();

    assert!(
        refusal(&retired).is_none(),
        "the seating member's retire failed: {retired}"
    );
    assert_released(
        &released,
        CREATED_MOB,
        SURVIVOR,
        &[],
        true,
        "the release before the restart",
    );
    assert_eq!(
        work_c.0["result"]["accepted"],
        json!(true),
        "the dispatch before the restart was not admitted: {}",
        work_c.0
    );
    assert!(before.is_some(), "no session was read before the restart");
    assert!(
        mobs["result"]
            .to_string()
            .contains(&format!("\"{CREATED_MOB}\"")),
        "the kept mob is not listed after the restart: {mobs}"
    );
    assert_eq!(
        served["result"]["accepted"],
        json!(true),
        "the dispatch after the restart was not admitted: {served}"
    );
    assert_eq!(
        served["result"]["session_id"].as_str(),
        before.as_deref(),
        "the dispatch after the restart was not admitted by the session the survivor had"
    );
    assert!(
        reached,
        "the dispatch after the restart did not reach the model"
    );
    assert_eq!(
        carrying.len(),
        1,
        "not exactly one model request carries the dispatch after the restart"
    );
    assert!(
        carries(&carrying[0], WORK_A) && carries(&carrying[0], WORK_C),
        "the request after the restart does not hold the survivor's earlier work"
    );
}

/// How a row ends a gateway before it starts the next on the same state.
#[derive(Clone, Copy)]
enum GatewayEnd {
    /// The stdio shutdown request, then the process is reaped.
    Shutdown,
    /// The process is killed where it stands.
    Kill,
}

/// The member that created the mob is released, not retired, and its
/// survivor was not released before. No release keeps a mob here and none
/// answers that it did. The survivor's dispatch is refused typed and asks
/// the model nothing. The gateway is ended and started again on the same
/// state: the row requires that a dispatch to the survivor is refused the
/// same way, still with no model request, until the survivor is released,
/// and that the survivor's release answers as it does without a restart.
/// Its dispatch is then admitted by the session it had before, with one
/// model request that holds its earlier work.
///
/// The requirement after the start is not met today: nothing stored says
/// that the survivor waits for a release, and the gateway serves it again.
/// The two rows fail at that dispatch when they are run, so they are
/// ignored until the durable release lands, which takes the attribute off.
///
/// The door has no typed "not recorded, with its reason" for this case:
/// no keep is owed while the creating member's session stands, `mob_kept`
/// is `false`, and the answer carries no `keep_not_recorded`.
fn the_seating_members_release_holds_over_a_restart(label: &str, end: GatewayEnd) {
    let mut row = Row::seated(label, Rig::new(), json!({}));
    let before = row.survivor_session();
    let (to_the_host, _) = row.release_when_idle(Door::Stdio, "", json!({ "member_id": SEATING }));
    let refused = row.dispatch(WORK_B);
    if matches!(end, GatewayEnd::Shutdown) {
        row.gateway.shutdown_and_reap();
    }
    // Dropping the gateway kills a process that still runs, and reaps it:
    // the next gateway starts over a state directory no process holds.
    let Row {
        rig,
        gateway,
        operator,
        viewer,
    } = row;
    drop(gateway);

    let gateway = rig.boot(&format!("{label}-again"), json!({}));
    let mut row = Row {
        rig,
        gateway,
        operator,
        viewer,
    };
    let mobs = row.gateway.stdio("meta/mobs/list", json!({}));
    let refused_again = row.dispatch(WORK_H);
    thread::sleep(QUIET_WINDOW);
    let asked_while_refused = (
        row.rig.model.requests_with(WORK_B),
        row.rig.model.requests_with(WORK_H),
    );
    let (released, busy) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    let work_c = row.work_c();
    eprintln!(
        "ROW {label} | the seating member's release: {to_the_host} | dispatch B: {refused} | after the restart, meta/mobs/list: {mobs} | dispatch H: {refused_again}; requests carrying B={}, H={} | the survivor's release (after {busy} busy answers): {released} | dispatch C: {} | session before={before:?} after={:?} | requests carrying C={}",
        asked_while_refused.0,
        asked_while_refused.1,
        work_c.0,
        work_c.2,
        work_c.1.len()
    );
    row.gateway.shutdown_and_reap();

    assert_dispatch_refused(&refused, "the dispatch after the seating member's release");
    assert_released(
        &to_the_host,
        LAUNCH_MOB,
        SEATING,
        &[(CREATED_MOB, SURVIVOR)],
        false,
        "the seating member's release",
    );
    assert_dispatch_refused(
        &refused_again,
        "the dispatch after the restart, with no release of the survivor",
    );
    assert_eq!(
        asked_while_refused,
        (0, 0),
        "a refused dispatch reached the model"
    );
    assert_released(
        &released,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "the survivor's release after the restart",
    );
    assert_serves_again(
        &row,
        before.as_ref(),
        &work_c,
        &[WORK_B, WORK_H],
        "after the survivor's release",
    );
}

/// [`the_seating_members_release_holds_over_a_restart`] with the gateway
/// shut down and started again.
#[test]
#[ignore = "fails when run: after a restart the survivor is served with no release, until the durable release lands"]
fn a_release_of_the_seating_member_refuses_its_survivor_the_same_after_a_restart_of_the_gateway() {
    the_seating_members_release_holds_over_a_restart("released-restart", GatewayEnd::Shutdown);
}

/// [`the_seating_members_release_holds_over_a_restart`] with the gateway
/// killed and started again.
#[test]
#[ignore = "fails when run: after a restart the survivor is served with no release, until the durable release lands"]
fn a_release_of_the_seating_member_refuses_its_survivor_the_same_after_a_kill_of_the_gateway() {
    the_seating_members_release_holds_over_a_restart("released-kill", GatewayEnd::Kill);
}

/// A failed or malformed list cannot establish that recovery removed the mob.
fn lists_created_mob(response: &Value) -> bool {
    assert!(response["error"].is_null(), "mob list failed: {response}");
    let mobs = response["result"]["mobs"]
        .as_array()
        .unwrap_or_else(|| panic!("invalid mob list: {response}"));
    assert!(
        mobs.iter()
            .all(|mob| mob["mob_id"].as_str().is_some_and(|id| !id.is_empty())),
        "invalid mob id in list: {response}"
    );
    assert!(
        mobs.iter().any(|mob| mob["mob_id"] == LAUNCH_MOB),
        "launch mob missing from list: {response}"
    );
    mobs.iter().any(|mob| mob["mob_id"] == CREATED_MOB)
}

/// The member that created the mob is retired, and the gateway is shut down
/// and started again before any release. No keep was recorded, so the start
/// ends the mob, as it does for a mob a member created once its creator's
/// session is archived. The survivor's release is then refused on both
/// doors, typed on the stdio door and by code and message alone on the
/// Console: the door answers neither a release nor a kept mob. A dispatch
/// to the survivor is refused typed and asks the model nothing, and the
/// mob is not listed as standing, before those requests and after them.
/// Nothing takes the survivor's work over.
#[test]
fn a_restart_of_the_gateway_before_any_release_ends_the_mob_and_the_survivors_release_is_refused() {
    let mut row = Row::seated("retired-restart", Rig::new(), json!({}));
    let retired = row
        .gateway
        .stdio("meta/retire_member", json!({ "member_id": SEATING }));
    let refused = row.dispatch(WORK_B);
    row.gateway.shutdown_and_reap();
    let Row {
        rig,
        operator,
        viewer,
        ..
    } = row;

    let gateway = rig.boot("retired-restarted", json!({}));
    let mut row = Row {
        rig,
        gateway,
        operator,
        viewer,
    };
    // On-demand recovery sweeps dormant mobs in the background. Observe
    // its completion with reads alone before testing each release once.
    let mut listed = Value::Null;
    let removed = eventually(SETTLE_TIMEOUT, || {
        listed = row.gateway.stdio("meta/mobs/list", json!({}));
        !lists_created_mob(&listed)
    });
    assert!(removed, "recovery did not remove the created mob: {listed}");
    let by_stdio = row.release(Door::Stdio, "", Row::survivor());
    let operator = row.operator.clone();
    let by_console = row.release(Door::Console, &operator, Row::survivor_by_one_string());
    let refused_again = row.dispatch(WORK_H);
    thread::sleep(QUIET_WINDOW);
    let asked_while_refused = (
        row.rig.model.requests_with(WORK_B),
        row.rig.model.requests_with(WORK_H),
    );
    let listed_after = row.gateway.stdio("meta/mobs/list", json!({}));
    eprintln!(
        "ROW retired-restart | retire: {retired} | dispatch B: {refused} | after the restart, meta/mobs/list: {listed} | the survivor's release on stdio: {by_stdio} | on the Console: {by_console} | dispatch H: {refused_again}; requests carrying B={}, H={} | meta/mobs/list after them: {listed_after}",
        asked_while_refused.0, asked_while_refused.1
    );
    row.gateway.shutdown_and_reap();

    // The stdio door refuses typed, as a mob the gateway does not serve. The
    // Console's refusal is not typed there: it answers by code and message
    // alone, as it does for a name no member holds.
    assert_refusal(
        &by_stdio,
        "mob_not_served",
        "the survivor's release on stdio after the restart",
    );
    let (code, data) = refusal(&by_console).unwrap_or_else(|| {
        panic!(
            "the survivor's release on the Console after the restart was answered, not refused: {by_console}"
        )
    });
    assert_eq!(code, -32602, "{by_console}");
    assert!(
        data.get("kind").is_none(),
        "the Console's refusal of a member of an ended mob carries a kind now: {by_console}"
    );
    assert!(
        refusal(&retired).is_none(),
        "the seating member's retire failed: {retired}"
    );
    assert_dispatch_refused(&refused, "the dispatch after the retire");
    assert_refusal(
        &refused_again,
        "mob_not_served",
        "the dispatch after the restart",
    );
    assert_eq!(
        asked_while_refused,
        (0, 0),
        "a refused dispatch reached the model"
    );
    assert!(
        !lists_created_mob(&listed_after),
        "the refused requests brought the created mob back: {listed_after}"
    );
}

/// The release is served on a launch that gives an identity policy, where
/// a member's tool list also holds the identity tools. The seating
/// member's own turn creates its mob and seats the survivor as on any
/// launch, and the survivor's release on the stdio door answers released.
/// Nobody was retired, so the release keeps no mob.
#[test]
fn the_release_is_served_on_a_launch_whose_members_hold_identity_tools() {
    let policy = json!({ "identity_creation": {
        "enabled": true,
        "approval": { "rules": [{
            "change": ["create"],
            "requester": { "kind": "host", "surface": "rpc" },
            "outcome": { "kind": "allow" },
        }] },
    } });
    let mut row = Row::seated("identity-tools", Rig::new(), policy);
    let offered = row
        .rig
        .model
        .requests_carrying(WORK_P)
        .first()
        .map(offered_tools)
        .unwrap_or_default();
    let (released, busy) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    eprintln!(
        "ROW identity-tools | the seating member's turn is offered {} tools, identity_create among them={} | release (after {busy} busy answers): {released}",
        offered.len(),
        offered.iter().any(|name| name == "identity_create")
    );
    row.gateway.shutdown_and_reap();

    assert!(
        offered.iter().any(|name| name == "identity_create"),
        "the seating member's turn was not offered the identity tools: {offered:?}"
    );
    assert_released(
        &released,
        CREATED_MOB,
        SURVIVOR,
        &[],
        false,
        "the release on a launch with an identity policy",
    );
}

/// A second long-term agent of the launch mob's roster, in the rows where
/// an agent asks for another agent's archive or removal with its own tools.
const CLERK: &str = "clerk";
/// The clerk's turn that calls an identity tool.
const WORK_T: &str = "RELEASE-ROW-WORK-T";

/// The runtime options of a launch whose host may release a configured
/// agent from its configuration, archive an agent and remove one.
fn host_changes_agents() -> Value {
    json!({ "identity_creation": {
        "enabled": true,
        "approval": { "rules": [{
            "change": ["adopt", "archive", "remove"],
            "requester": { "kind": "host", "surface": "rpc" },
            "outcome": { "kind": "allow" },
        }] },
    } })
}

/// The runtime options of a launch whose host may release a configured
/// agent from its configuration, and whose agents may archive an agent and
/// remove one with their own tools.
fn agents_change_agents() -> Value {
    json!({ "identity_creation": {
        "enabled": true,
        "approval": { "rules": [
            {
                "change": ["adopt"],
                "requester": { "kind": "host", "surface": "rpc" },
                "outcome": { "kind": "allow" },
            },
            {
                "change": ["archive", "remove"],
                "requester": { "kind": "agent" },
                "outcome": { "kind": "allow" },
            },
        ] },
    } })
}

/// The state the rows below start from, made through the host's own doors
/// and no other way: an agent seated again on its conversation whose mob a
/// release kept meanwhile.
///
/// The roster's agent makes a mob with its own tool and seats the survivor
/// in it. The host's roster stops listing the agent and the gateway
/// refreshes it: the agent's member is retired and its session archived,
/// which no mob of its holds back. The host releases the survivor: the
/// mob's creator is archived, so the release records that the mob is kept.
/// The roster lists the agent again and is refreshed: the agent sits on
/// the session it had. The host then releases it from its configuration,
/// so that it can be archived or removed at run time. Answers the row and
/// the agent's spec digest.
fn an_agent_seated_again_with_a_kept_mob(label: &str, rig: Rig, options: Value) -> (Row, Value) {
    let mut row = Row::launch(label, rig, options);
    let create = format!("{WORK_P} {CREATE_MARKER}{CREATED_MOB}/{SURVIVOR};");
    let sent = row
        .gateway
        .stdio("meta/send", json!({ "identity": AGENT, "content": create }));
    let turn_ran = eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_P) >= 3);
    let seated = row
        .rig
        .model
        .tool_answer(&format!("seat_in__{CREATED_MOB}__{SURVIVOR}"));
    let before = row
        .gateway
        .stdio("meta/status_identity", json!({ "identity": AGENT }));
    eprintln!(
        "ROW {label} | the agent's turn: send {sent}; {} model requests; mob_spawn_member answered: {seated:?} | status before: {before}",
        row.rig.model.requests_with(WORK_P)
    );
    assert!(
        turn_ran && seated.is_some(),
        "setup: the agent's turn did not create its mob and seat the survivor\n{}",
        row.gateway.stderr_tail()
    );

    row.rig
        .roster
        .lock()
        .unwrap()
        .retain(|spec| spec["identity"] != AGENT);
    let dropped = row.gateway.stdio("meta/reconcile_identity", json!({}));
    let unlisted = row
        .gateway
        .stdio("meta/status_identity", json!({ "identity": AGENT }));
    let (released, busy) = row.release_when_idle(Door::Stdio, "", Row::survivor());
    row.rig.roster.lock().unwrap().push(roster_spec(AGENT));
    let listed = row.gateway.stdio("meta/reconcile_identity", json!({}));
    let after = row
        .gateway
        .stdio("meta/status_identity", json!({ "identity": AGENT }));
    let record = row
        .gateway
        .stdio("meta/identity/get", json!({ "name": AGENT }));
    let digest = record["result"]["spec_digest"].clone();
    let adopted = row.gateway.stdio(
        "meta/identity/adopt",
        json!({
            "request_id": format!("{label}-adopt"),
            "name": AGENT,
            "expected_spec_digest": digest,
        }),
    );
    eprintln!(
        "ROW {label} | roster without the agent: {dropped} | status then: {unlisted} | release (after {busy} busy answers): {released} | roster with the agent again: {listed} | status then: {after} | adopt: {adopted}"
    );

    assert!(
        refusal(&dropped).is_none(),
        "the refresh of a roster without the agent was refused: {dropped}"
    );
    assert_released(
        &released,
        CREATED_MOB,
        SURVIVOR,
        &[],
        true,
        "the release while the mob's creator is out of the roster",
    );
    assert!(
        refusal(&listed).is_none(),
        "the refresh of a roster with the agent again was refused: {listed}"
    );
    assert!(
        before["result"]["session_id"].is_string(),
        "no session of the agent was read before it left the roster: {before}"
    );
    assert_eq!(
        after["result"]["session_id"], before["result"]["session_id"],
        "listed again, the agent does not sit on the session it had"
    );
    assert_eq!(
        adopted["result"]["outcome"],
        json!("done"),
        "the agent was not released from its configuration: {adopted}"
    );
    (row, digest)
}

/// What a host reads of the created mob once the gateway is started again
/// on the rig's state.
struct AfterARestart {
    /// The state `meta/mobs/list` gives the mob's entry; `None` when the
    /// mob is not listed.
    state: Option<String>,
    /// The answer of a dispatch to the survivor, with no further release.
    served: Value,
    /// Whether that dispatch reached the model.
    reached: bool,
}

/// Start the gateway again on `rig`'s state and read the created mob: its
/// entry's state, and a dispatch to the survivor.
fn the_created_mob_after_a_restart(rig: &Rig, label: &str, options: Value) -> AfterARestart {
    let mut restarted = rig.boot(label, options);
    let mobs = restarted.stdio("meta/mobs/list", json!({}));
    let state = mobs["result"]["mobs"]
        .as_array()
        .and_then(|mobs| mobs.iter().find(|mob| mob["mob_id"] == CREATED_MOB))
        .and_then(|mob| mob["state"].as_str())
        .map(str::to_owned);
    let mut dispatch = Row::survivor();
    dispatch["content"] = json!(WORK_E);
    let served = restarted.stdio("meta/send_message", dispatch);
    let reached = served["result"]["accepted"] == json!(true)
        && eventually(SETTLE_TIMEOUT, || rig.model.requests_with(WORK_E) >= 1);
    eprintln!(
        "ROW {label} | meta/mobs/list: {mobs} | dispatch E: {served}; reached the model={reached}"
    );
    restarted.shutdown_and_reap();
    AfterARestart {
        state,
        served,
        reached,
    }
}

/// The kept mob stands after the restart: it is listed as a mob the host
/// knows, `dormant` (not loaded) or `running` (loaded), and a dispatch to
/// its member is admitted and reaches the model. A mob held before
/// activation or a quarantined one would be listed too, in its own state,
/// and fails this. Whether a start loads the kept mob is not what the rows
/// show: the state is printed with the row's line, and either is accepted.
fn assert_the_kept_mob_stands(after: &AfterARestart, context: &str) {
    assert!(
        matches!(after.state.as_deref(), Some("dormant" | "running")),
        "{context}: the kept mob's entry after the restart reads {:?}",
        after.state
    );
    assert_eq!(
        after.served["result"]["accepted"],
        json!(true),
        "{context}: the dispatch into the kept mob after the restart was not admitted: {}",
        after.served
    );
    assert!(
        after.reached,
        "{context}: the dispatch into the kept mob after the restart did not reach the model"
    );
}

/// An agent seated again on its conversation whose mob a release kept
/// meanwhile is archived: the kept mob does not end with the archive, so
/// it does not hold the archive back. The agent's record then reads
/// archived, and a dispatch into the mob right after the archive is
/// admitted. The gateway is then started again on the same state: the mob
/// is listed as standing, and a dispatch to its member is admitted and
/// reaches the model.
///
/// The failing form (the archive gate reading the mob's creation record
/// alone) shows the refusal and nothing more: the row then fails at the
/// archive's answer, the agent was never archived, and what the row reads
/// after the restart says nothing there.
#[test]
fn an_agent_whose_mob_a_release_kept_is_archived_and_the_mob_stands_after_a_restart() {
    let (mut row, digest) =
        an_agent_seated_again_with_a_kept_mob("kept-archive", Rig::new(), host_changes_agents());
    let archived = row.gateway.stdio(
        "meta/identity/archive",
        json!({ "request_id": "kept-archive-1", "name": AGENT, "expected_spec_digest": digest }),
    );
    // The mob serves right after the change, in the same process.
    let served_now = row.dispatch(WORK_C);
    let reached_now = served_now["result"]["accepted"] == json!(true)
        && eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_C) >= 1);
    // The agent's own record after the change, read until it says so.
    let mut record = Value::Null;
    let reads_archived = archived["result"]["outcome"] == json!("done")
        && eventually(SETTLE_TIMEOUT, || {
            record = row
                .gateway
                .stdio("meta/identity/get", json!({ "name": AGENT }));
            record["result"]["archived"] == json!(true)
        });
    eprintln!(
        "ROW kept-archive | archive: {archived} | dispatch C right after it: {served_now}; reached the model={reached_now} | the agent's record: {record}"
    );
    row.gateway.shutdown_and_reap();
    let Row { rig, .. } = row;
    let after =
        the_created_mob_after_a_restart(&rig, "kept-archive-restarted", host_changes_agents());

    assert!(
        refusal(&archived).is_none(),
        "the archive of an agent whose only mob is kept was refused: {archived}"
    );
    assert_eq!(
        archived["result"]["outcome"],
        json!("done"),
        "the archive of an agent whose only mob is kept: {archived}"
    );
    assert_eq!(
        served_now["result"]["accepted"],
        json!(true),
        "the dispatch into the kept mob right after the archive was not admitted: {served_now}"
    );
    assert!(
        reached_now,
        "the dispatch into the kept mob right after the archive did not reach the model"
    );
    assert!(
        reads_archived,
        "the agent's record does not read archived after its archive: {record}"
    );
    assert_the_kept_mob_stands(&after, "after its creator's archive");
}

/// The removal of such an agent is made as its archive is: the agents'
/// list, archived ones included, no longer holds it, and the kept mob
/// stands after a restart of the gateway in the same way. The host's
/// roster no longer lists the removed agent at that start. The failing
/// form shows the refusal of the removal and nothing more, as the archive
/// row's does.
#[test]
fn an_agent_whose_mob_a_release_kept_is_removed_and_the_mob_stands_after_a_restart() {
    let (mut row, digest) =
        an_agent_seated_again_with_a_kept_mob("kept-remove", Rig::new(), host_changes_agents());
    let removed = row.gateway.stdio(
        "meta/identity/remove",
        json!({ "request_id": "kept-remove-1", "name": AGENT, "expected_spec_digest": digest }),
    );
    // The mob serves right after the change, in the same process.
    let served_now = row.dispatch(WORK_C);
    let reached_now = served_now["result"]["accepted"] == json!(true)
        && eventually(SETTLE_TIMEOUT, || row.rig.model.requests_with(WORK_C) >= 1);
    // The agents' list after the change, archived ones included, read
    // until it no longer holds the removed agent.
    let mut listed = Value::Null;
    let reads_removed = removed["result"]["outcome"] == json!("done")
        && eventually(SETTLE_TIMEOUT, || {
            listed = row
                .gateway
                .stdio("meta/identity/list", json!({ "include_archived": true }));
            listed["result"]["agents"]
                .as_array()
                .is_some_and(|agents| agents.iter().all(|agent| agent["name"] != AGENT))
        });
    eprintln!(
        "ROW kept-remove | remove: {removed} | dispatch C right after it: {served_now}; reached the model={reached_now} | the agents' list: {listed}"
    );
    row.gateway.shutdown_and_reap();
    let Row { rig, .. } = row;
    rig.roster.lock().unwrap().clear();
    let after =
        the_created_mob_after_a_restart(&rig, "kept-remove-restarted", host_changes_agents());

    assert!(
        refusal(&removed).is_none(),
        "the removal of an agent whose only mob is kept was refused: {removed}"
    );
    assert_eq!(
        removed["result"]["outcome"],
        json!("done"),
        "the removal of an agent whose only mob is kept: {removed}"
    );
    assert_eq!(
        served_now["result"]["accepted"],
        json!(true),
        "the dispatch into the kept mob right after the removal was not admitted: {served_now}"
    );
    assert!(
        reached_now,
        "the dispatch into the kept mob right after the removal did not reach the model"
    );
    assert!(
        reads_removed,
        "the agents' list still holds the agent after its removal: {listed}"
    );
    assert_the_kept_mob_stands(&after, "after its creator's removal");
}

/// The same state, and the change is asked by an agent with its own
/// identity tool `tool` (`identity_archive` or `identity_remove`): a second
/// agent of the roster, the clerk, calls it for the agent whose mob was
/// kept. Answers whether the clerk's turn was offered the tool, the tool's
/// answer as the clerk's model read it (`None` when the tool was not
/// answered within the settle bound, a bounded poll and no fixed wait) and
/// what a host reads after a restart. The rows assert all three; they rest
/// on the tool's own answer for the change and read no record of the agent
/// (the two rows where the host asks read it).
fn an_agent_changes_an_agent_with_a_kept_mob(
    label: &str,
    tool: &str,
) -> (bool, Option<String>, AfterARestart) {
    let rig = Rig::new();
    rig.roster.lock().unwrap().push(roster_spec(CLERK));
    let (mut row, digest) =
        an_agent_seated_again_with_a_kept_mob(label, rig, agents_change_agents());
    let ask = format!(
        "{WORK_T} {CHANGE_MARKER}{tool}/{AGENT}/{};",
        digest.as_str().unwrap_or_default()
    );
    let sent = row
        .gateway
        .stdio("meta/send", json!({ "identity": CLERK, "content": ask }));
    let call = format!("change__{tool}__{AGENT}");
    let answered = eventually(SETTLE_TIMEOUT, || {
        row.rig.model.tool_answer(&call).is_some()
    });
    let answer = row.rig.model.tool_answer(&call);
    let offered = row
        .rig
        .model
        .requests_carrying(WORK_T)
        .first()
        .map(offered_tools)
        .unwrap_or_default()
        .iter()
        .any(|name| name == tool);
    eprintln!(
        "ROW {label} | the clerk's turn: send {sent}; {} model requests; offered {tool}={offered}; answered={answered}; the tool's answer: {answer:?}",
        row.rig.model.requests_with(WORK_T)
    );
    row.gateway.shutdown_and_reap();
    let Row { rig, .. } = row;
    if tool == "identity_remove" {
        rig.roster
            .lock()
            .unwrap()
            .retain(|spec| spec["identity"] != AGENT);
    }
    let after = the_created_mob_after_a_restart(
        &rig,
        &format!("{label}-restarted"),
        agents_change_agents(),
    );
    (offered, answer, after)
}

/// `answer`, an identity tool's answer as a model read it, says the change
/// was made.
fn assert_the_tool_made_the_change(answer: Option<&str>, context: &str) {
    let answer = answer.unwrap_or_else(|| panic!("{context}: the tool was not answered"));
    let read: Value = serde_json::from_str(answer).unwrap_or(Value::Null);
    assert_eq!(
        read["outcome"],
        json!("done"),
        "{context}: the tool's answer: {answer}"
    );
}

/// An agent archives, with its own `identity_archive` tool, an agent seated
/// again on its conversation whose mob a release kept meanwhile: the tool
/// answers done, as its description says of a mob the host has kept, and
/// the mob stands after a restart of the gateway. The failing form shows
/// the tool's refusal (`owns_mobs`) and nothing of the restart.
#[test]
fn an_agents_archive_tool_archives_an_agent_whose_mob_a_release_kept() {
    let (offered, answer, after) =
        an_agent_changes_an_agent_with_a_kept_mob("kept-tool-archive", "identity_archive");
    assert!(offered, "the clerk's turn was not offered identity_archive");
    assert_the_tool_made_the_change(answer.as_deref(), "the clerk's identity_archive");
    assert_the_kept_mob_stands(&after, "after the archive an agent asked for");
}

/// The same with the `identity_remove` tool: the tool answers done, and
/// the kept mob stands after a restart of the gateway.
#[test]
fn an_agents_remove_tool_removes_an_agent_whose_mob_a_release_kept() {
    let (offered, answer, after) =
        an_agent_changes_an_agent_with_a_kept_mob("kept-tool-remove", "identity_remove");
    assert!(offered, "the clerk's turn was not offered identity_remove");
    assert_the_tool_made_the_change(answer.as_deref(), "the clerk's identity_remove");
    assert_the_kept_mob_stands(&after, "after the removal an agent asked for");
}
