//! Mob announcements across a real process crash: a shared specialist
//! receives a burst while its subscription is paused, catches up with one
//! batch, loses the acknowledgment of that batch to a crash, and continues
//! its original work after the restart.
//!
//! Each boot is the shipped `rpc_gateway --persistent` binary over one state
//! directory, built with the `announcement-test-faults` feature so the first
//! boot can abort at an exact point: after Meerkat's continuation owner
//! committed the batch into the specialist's runtime inbox and before the
//! announcement owner recorded the receipt. The model is a loopback
//! chat-completions server run by this test. It holds the specialist's first
//! turn open, so the crash also lands in the middle of that turn, and it
//! records every request, so model calls are counted exactly instead of
//! inferred.
//!
//! A second test boots the same gateway over its own state with a member
//! placed on a host in the roster, and shows that a subscription for that
//! member is refused typed.
//!
//! A third has a member whose profile opts into the member tools announce
//! from its own model turn: the loopback model calls `mob_announce`, and
//! another member's subscription receives the announcement as that member's.
//! Another stops that gateway with an in-flight drain while the announcing
//! turn is in flight: its announcement commits during the drain, and the
//! next boot delivers it.
//!
//! Two more kill a gateway while an announcement source's collector advances
//! it: inside the advance's transaction, which leaves neither its items nor
//! its cursor, and after its commit, which delivers its items exactly once
//! and answers the collector's retry with the original result.
//!
//! A respawn ends the specialist's turn on a source item before it
//! completes: the item comes again in the member's next batch, under a
//! notice naming the earlier batch. A graceful shutdown keeps that turn
//! instead, as Meerkat 0.9.5 keeps a durable member's in-flight run for its
//! next start: after the restart the member handles the item once, and no
//! batch carries it again.
//!
//! Six more boot a candidate launch between two authoritative ones over
//! one state directory: it delivers no queued item and accepts no change,
//! it runs no resume turn of the mob's orchestrator, it runs no stored
//! member work (neither a turn the store kept open nor an input queued
//! behind it, in its own mob or in a mob a member created) and admits no
//! member input, its graceful shutdown leaves every stored input row as
//! it found it (but for the input of a run that died, which the ordinary
//! recovery of every start moves from staged back to queued), and it
//! retires no member its roster drops. The authoritative launch that
//! follows does each once, after a candidate that was killed as well.
//!
//! One more compares the whole state directory before and after a candidate
//! launch over a directory the authoritative launch left with work in it:
//! every file, and every row of every table of every SQLite file, against
//! the list of the writes a candidate launch is known to make.

#![cfg(feature = "announcement-test-faults")]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::collections::BTreeMap;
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

const MOB_ID: &str = "mob-announcements-delivery-process";
const MODEL: &str = "announcement-test";
const IDENTITY: &str = "agent:specialist";
/// A member of the same mob whose durable spec places it on a host.
const PLACED_IDENTITY: &str = "agent:placed-specialist";
/// The host the placed member names. No host is bound to this gateway.
const PLACED_HOST: &str = "remote-member-host";
const TOPIC: &str = "payments.ios";
const BURST: usize = 200;
const HOLD_MARKER: &str = "ORIGINAL-WORK";
const BATCH_MARKER: &str = "Mob announcements batch-";
const FINAL_MARKER: &str = "FINAL-CHECK";
/// A member of the same mob whose profile opts into the member tools.
const ANNOUNCER: &str = "agent:announcer";
/// The prompt the loopback model answers with one `mob_announce` call.
const ANNOUNCE_MARKER: &str = "ANNOUNCE-REFUND-DELAYS";
const ANNOUNCED_BODY: &str = "refunds to every card issuer are delayed by one day";
const ANNOUNCED_KEY: &str = "refund-delays";
/// Like [`ANNOUNCE_MARKER`], but the model's answer waits until the test
/// releases it: the announcer's turn is in flight when the gateway stops.
const DRAINED_ANNOUNCE_MARKER: &str = "ANNOUNCE-WHILE-DRAINED";
/// The stderr line the in-flight drain logs once it waits for the mob's
/// runs.
const DRAIN_WAITING: &str = "in-flight drain: the mob is stopped";
/// The member tools, as the model is offered them.
const MEMBER_TOOLS: [&str; 2] = ["mob_announce", "mob_subscription"];
/// A member of the gateway's mob whose profile may create mobs.
const LEAD: &str = "agent:lead";
/// The mob the lead creates, and the member it spawns there.
const CHILD_MOB: &str = "announcement-child-mob";
const CHILD_MEMBER: &str = "worker-1";
/// The prompt the loopback model answers by creating the child mob and
/// spawning its member.
const CREATE_MARKER: &str = "CREATE-CHILD-MOB";
/// Like [`CREATE_MARKER`], with a child profile that opts in to the member
/// tools in its `tools.bundles`.
const CREATE_OPTED_MARKER: &str = "CREATE-OPTED-CHILD-MOB";
/// The child member's first prompt: offered the member tools, it subscribes
/// itself to the lead's mob.
const SUBSCRIBE_MARKER: &str = "SUBSCRIBE-TO-THE-ROOT-MOB";
/// The prompt the loopback model answers by destroying the child mob.
const DESTROY_MARKER: &str = "DESTROY-CHILD-MOB";
/// The prompt the loopback model answers by retiring the child member.
const RETIRE_MARKER: &str = "RETIRE-CHILD-MEMBER";
/// The subscription the child member makes for itself.
const CHILD_SUBSCRIPTION: &str = "from-the-root";

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(1);
const SETTLE_TIMEOUT: Duration = Duration::from_mins(3);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);
/// How long an owed announcement waits to be sealed in the tests that
/// seal a batch only by resuming its subscription.
const HELD_DELAY_MS: u64 = 60_000;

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

[profiles.announcer]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.announcer.tools]
comms = true
rust_bundles = ["mob_announcements"]

[profiles.lead]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.lead.tools]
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

/// The host config naming the loopback server for the specialist's model.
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
display_name = "Announcement test model"
family = "{MODEL}"
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{MOB_ID}")));
    config.push_str(&realm_binding(&format!("mob.{CHILD_MOB}")));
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

/// A roster row for a member of the same mob placed on a host: registered
/// with this gateway, but its session is not this gateway's runtime to serve.
fn placed_roster_spec() -> Value {
    json!({
        "identity": PLACED_IDENTITY,
        "profile": "specialist",
        "addressability": "addressable",
        "display_name": null,
        "labels": {},
        "context": null,
        "additional_instructions": [],
        "placement": PLACED_HOST
    })
}

/// A roster row for the member whose profile opts into the member tools.
fn announcer_roster_spec() -> Value {
    json!({
        "identity": ANNOUNCER,
        "profile": "announcer",
        "addressability": "addressable",
        "display_name": null,
        "labels": {},
        "context": null,
        "additional_instructions": []
    })
}

/// An identity whose member runs a turn before the roster drops it, so its
/// stored session is born.
const RECORDER: &str = "agent:recorder";
/// The recorder's turn.
const RECORDER_MARKER: &str = "RECORDER-FIRST-TURN";
/// The one tool the host's agent customizer gives every member it is asked
/// to build, in a launch that has one.
const CUSTOMIZER_TOOL: &str = "lookup";
/// The one tool the customizer of a candidate launch's host gives instead: a
/// tool record a candidate wrote would name it, and would differ from the
/// authoritative launch's record by a tool added and a tool removed.
const CANDIDATE_CUSTOMIZER_TOOL: &str = "certify";

/// A roster row for [`RECORDER`].
fn recorder_roster_spec() -> Value {
    json!({
        "identity": RECORDER,
        "profile": "specialist",
        "addressability": "addressable",
        "display_name": null,
        "labels": {},
        "context": null,
        "additional_instructions": []
    })
}

/// A member of this gateway's mob, in the form every method takes.
fn member(identity: &str) -> Value {
    json!({ "mob_id": MOB_ID, "identity": identity })
}

/// A roster row for the member whose profile may create mobs.
fn lead_roster_spec() -> Value {
    json!({
        "identity": LEAD,
        "profile": "lead",
        "addressability": "addressable",
        "display_name": null,
        "labels": {},
        "context": null,
        "additional_instructions": []
    })
}

/// The member of the child mob, by its plain roster id.
fn child_member() -> Value {
    json!({ "mob_id": CHILD_MOB, "identity": CHILD_MEMBER })
}

/// The stderr line a fault point prints right before it aborts the process.
fn fault_line(point: &str) -> String {
    format!("announcement fault point {point}: aborting the process")
}

// ---------------------------------------------------------------------------
// Loopback model
// ---------------------------------------------------------------------------

/// What the loopback model saw: every request body, in arrival order.
#[derive(Default)]
struct ModelLog {
    requests: Vec<Value>,
    held: bool,
    /// Set by the test: the turn on [`DRAINED_ANNOUNCE_MARKER`] may answer.
    drained_turn_released: bool,
    /// Whether the first turn on the held source item has been held.
    held_item: bool,
}

/// The text of the last message in a chat-completions request: the new
/// input a turn answers.
fn last_message_text(request: &Value) -> String {
    let Some(message) = request["messages"].as_array().and_then(|all| all.last()) else {
        return String::new();
    };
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

fn message_texts(request: &Value) -> Vec<(String, String)> {
    request["messages"]
        .as_array()
        .map(|messages| {
            messages
                .iter()
                .map(|message| {
                    let text = match &message["content"] {
                        Value::String(text) => text.clone(),
                        Value::Array(parts) => parts
                            .iter()
                            .filter_map(|part| part["text"].as_str())
                            .collect::<Vec<_>>()
                            .join("\n"),
                        _ => String::new(),
                    };
                    (
                        message["role"].as_str().unwrap_or_default().to_string(),
                        text,
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The role of the last message in a chat-completions request: `tool` when
/// the request carries a tool's answer back to the model.
fn last_message_role(request: &Value) -> String {
    request["messages"]
        .as_array()
        .and_then(|all| all.last())
        .and_then(|message| message["role"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The names of the tools a chat-completions request offers the model.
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

/// The name of the last tool the model called in a chat-completions
/// request's history.
fn last_tool_called(request: &Value) -> Option<String> {
    request["messages"]
        .as_array()?
        .iter()
        .rev()
        .find_map(|message| {
            message["tool_calls"].as_array()?.first()?["function"]["name"]
                .as_str()
                .map(str::to_owned)
        })
}

/// A streamed reply that is one call of `name` with `arguments`.
fn tool_call(id: &str, name: &str, arguments: &Value) -> String {
    let call = json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": id,
                    "type": "function",
                    "function": { "name": name, "arguments": arguments.to_string() }
                }]
            }
        }]
    });
    let done = json!({
        "choices": [{ "finish_reason": "tool_calls" }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 1 }
    });
    format!("data: {call}\n\ndata: {done}\n\ndata: [DONE]\n\n")
}

/// The lead's calls: create the child mob, then spawn its member with the
/// prompt that subscribes it. `opt_in` has the child profile name the
/// member tool bundle in its `tools.bundles`.
fn create_child_call(opt_in: bool) -> String {
    let mut tools = json!({ "comms": true });
    if opt_in {
        tools["bundles"] = json!(["mob_announcements"]);
    }
    tool_call(
        "call-create-1",
        "mob_create",
        &json!({
            "definition": {
                "id": CHILD_MOB,
                "profiles": {
                    "worker": {
                        "model": MODEL,
                        "provider": "self_hosted",
                        "runtime_mode": "turn_driven",
                        "tools": tools
                    }
                }
            }
        }),
    )
}

fn spawn_child_call() -> String {
    tool_call(
        "call-spawn-1",
        "mob_spawn_member",
        &json!({
            "mob_id": CHILD_MOB,
            "profile": "worker",
            "member_id": CHILD_MEMBER,
            "runtime_mode": "turn_driven",
            "initial_message": format!("{SUBSCRIBE_MARKER}: follow the root mob")
        }),
    )
}

fn subscribe_call() -> String {
    tool_call(
        "call-subscribe-1",
        "mob_subscription",
        &json!({
            "action": "subscribe",
            "subscription": CHILD_SUBSCRIPTION,
            "topics": [TOPIC],
            "mobs": [MOB_ID]
        }),
    )
}

fn retire_child_member_call() -> String {
    tool_call(
        "call-retire-1",
        "mob_retire_member",
        &json!({ "mob_id": CHILD_MOB, "member_id": CHILD_MEMBER }),
    )
}

fn destroy_child_call() -> String {
    tool_call(
        "call-destroy-1",
        "mob_destroy",
        &json!({ "mob_id": CHILD_MOB }),
    )
}

/// A streamed reply that is one `mob_announce` call and nothing else.
fn announce_call() -> String {
    let arguments = json!({
        "topics": [TOPIC],
        "body": ANNOUNCED_BODY,
        "key": ANNOUNCED_KEY
    })
    .to_string();
    let call = json!({
        "choices": [{
            "delta": {
                "tool_calls": [{
                    "index": 0,
                    "id": "call-announce-1",
                    "type": "function",
                    "function": { "name": "mob_announce", "arguments": arguments }
                }]
            }
        }]
    });
    let done = json!({
        "choices": [{ "finish_reason": "tool_calls" }],
        "usage": { "prompt_tokens": 1, "completion_tokens": 1 }
    });
    format!("data: {call}\n\ndata: {done}\n\ndata: [DONE]\n\n")
}

async fn chat_completions(
    axum::extract::State(log): axum::extract::State<Arc<Mutex<ModelLog>>>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let last = last_message_text(&request);
    let answers_a_tool = last_message_role(&request) == "tool";
    let request_seen = request.clone();
    let hold = {
        let mut log = log.lock().unwrap();
        log.requests.push(request);
        let hold = last.contains(HOLD_MARKER) && !log.held;
        if hold {
            log.held = true;
        }
        // The first turn on the held source item never finishes either.
        let hold_item = last.contains(HELD_ITEM_MARKER) && !log.held_item;
        if hold_item {
            log.held_item = true;
        }
        hold || hold_item
    };
    if hold {
        // The first attempt at the original work never finishes: the
        // gateway is killed while it waits.
        std::future::pending::<()>().await;
    }
    if last.contains(DRAINED_ANNOUNCE_MARKER) && !answers_a_tool {
        while !log.lock().unwrap().drained_turn_released {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        return ([("content-type", "text/event-stream")], announce_call());
    }
    if last.contains(ANNOUNCE_MARKER) && !answers_a_tool {
        return ([("content-type", "text/event-stream")], announce_call());
    }
    if answers_a_tool && last_tool_called(&request_seen) == Some("mob_create".to_string()) {
        return ([("content-type", "text/event-stream")], spawn_child_call());
    }
    if !answers_a_tool {
        if last.contains(CREATE_OPTED_MARKER) {
            return (
                [("content-type", "text/event-stream")],
                create_child_call(true),
            );
        }
        if last.contains(CREATE_MARKER) {
            return (
                [("content-type", "text/event-stream")],
                create_child_call(false),
            );
        }
        if last.contains(DESTROY_MARKER) {
            return (
                [("content-type", "text/event-stream")],
                destroy_child_call(),
            );
        }
        if last.contains(RETIRE_MARKER) {
            return (
                [("content-type", "text/event-stream")],
                retire_child_member_call(),
            );
        }
        // Only a member offered the member tools can subscribe itself.
        if last.contains(SUBSCRIBE_MARKER)
            && offered_tools(&request_seen)
                .iter()
                .any(|tool| tool == "mob_subscription")
        {
            return ([("content-type", "text/event-stream")], subscribe_call());
        }
    }
    let reply = if answers_a_tool {
        "announced the refund delays"
    } else if last.contains(HOLD_MARKER) {
        "original work complete"
    } else if last.contains(BATCH_MARKER) {
        "noted the payment failures"
    } else {
        "ok"
    };
    let payload = format!(
        concat!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{}\"}}}}]}}\n\n",
            "data: {{\"choices\":[{{\"finish_reason\":\"stop\"}}],",
            "\"usage\":{{\"prompt_tokens\":1,\"completion_tokens\":1}}}}\n\n",
            "data: [DONE]\n\n"
        ),
        reply
    );
    ([("content-type", "text/event-stream")], payload)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

/// Start the loopback model on its own runtime; returns its base URL.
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

fn wait_until(what: &str, deadline: Duration, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(50));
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
    roster: Vec<Value>,
    /// Every `callback/schedule_fire` the gateway sent, in order.
    fires: Vec<Value>,
    /// The params of every `meta/on_error` notification, in order.
    on_error: Vec<Value>,
    /// How many member builds the gateway asked the host's agent customizer
    /// for (`callback/agent_customizer/customize_build`), which a launch
    /// sends only when its init says it has one (`has_agent_customizer`).
    customizer_builds: usize,
    /// The tool the host's agent customizer gives every member it is asked
    /// to build.
    customizer_tool: &'static str,
}

impl Gateway {
    fn start(label: &str, fault: Option<&str>) -> Self {
        Self::start_with(label, fault, None)
    }

    /// [`Self::start`], with the session-service decorator answering that
    /// `unobserved_owner`'s durable source cannot be observed.
    fn start_with(label: &str, fault: Option<&str>, unobserved_owner: Option<&str>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .env_remove("RUST_LOG")
            .env_remove("META_ANNOUNCEMENT_FAULT")
            .env_remove("META_ANNOUNCEMENT_UNOBSERVED_OWNER")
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
            command.env("META_ANNOUNCEMENT_FAULT", point);
        }
        if let Some(session) = unobserved_owner {
            command.env("META_ANNOUNCEMENT_UNOBSERVED_OWNER", session);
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
                if sink.len() < 20_000 {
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
            roster: Vec::new(),
            fires: Vec::new(),
            on_error: Vec::new(),
            customizer_builds: 0,
            customizer_tool: CUSTOMIZER_TOOL,
        }
    }

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(stdin, "{}", serde_json::to_string(value).expect("encode"))
            .expect("write request");
        stdin.flush().expect("flush request");
    }

    /// Whether one captured stderr line contains every one of `needles`.
    fn stderr_has_line(&self, needles: &[&str]) -> bool {
        let Ok(sink) = self.stderr.lock() else {
            return false;
        };
        sink.iter()
            .any(|line| needles.iter().all(|needle| line.contains(needle)))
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

    /// Send one request; answer host callbacks while waiting for its
    /// response. Returns the whole response, error or not.
    fn request(&mut self, method: &str, params: Value, deadline: Duration) -> Value {
        let id = self.send_request(method, params);
        self.response(&id, deadline)
    }

    /// Send one request without waiting; returns its id.
    fn send_request(&mut self, method: &str, params: Value) -> String {
        self.next_id += 1;
        let id = format!("{}-{}", self.label, self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        id
    }

    /// The response to request `id`, answering host callbacks on the way.
    fn response(&mut self, id: &str, deadline: Duration) -> Value {
        let start = Instant::now();
        loop {
            let Some(remaining) = deadline.checked_sub(start.elapsed()) else {
                panic!(
                    "[{}] no response to request {id} within {deadline:?}\n{}",
                    self.label,
                    self.stderr_tail()
                );
            };
            let Ok(line) = self.lines.recv_timeout(remaining) else {
                panic!(
                    "[{}] no response to request {id} within {deadline:?}\n{}",
                    self.label,
                    self.stderr_tail()
                );
            };
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message.get("method").is_none()
                && message.get("id").and_then(Value::as_str) == Some(id)
            {
                return message;
            }
            self.answer_callback(&message);
        }
    }

    /// `request`, asserting success; returns `result`.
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
        if method == "meta/on_error" {
            self.on_error
                .push(message.get("params").cloned().unwrap_or(Value::Null));
        }
        let Some(id) = message.get("id").cloned() else {
            return;
        };
        match method {
            "callback/roster_provider/roster" => {
                let roster = Value::Array(self.roster.clone());
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": roster }));
            }
            // A host runnable this harness registered fired: it collects
            // nothing, and the fire completes.
            "callback/schedule_fire" => {
                self.fires
                    .push(message.get("params").cloned().unwrap_or(Value::Null));
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": {} }));
            }
            // The host's agent customizer, for a launch whose init says it
            // has one: every member build gets one tool of the host's.
            "callback/agent_customizer/customize_build" => {
                self.customizer_builds += 1;
                let mut draft = message["params"]["draft"].clone();
                draft["external_tools"] = json!([{
                    "name": self.customizer_tool,
                    "description": "Look a value up",
                    "input_schema": { "type": "object" },
                }]);
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": draft }));
            }
            "callback/agent_customizer/after_create" => {
                self.send(&json!({ "jsonrpc": "2.0", "id": id, "result": Value::Null }));
            }
            other if other.starts_with("callback/") => panic!(
                "[{}] unexpected host callback {other}: this harness provides a roster, \
                 schedule fires and an agent customizer",
                self.label
            ),
            _ => {}
        }
    }

    /// Wait for a stderr line with `needle`. Stdout is left alone: no
    /// response is read, and so none is lost.
    fn wait_for_stderr(&self, needle: &str, deadline: Duration) {
        let start = Instant::now();
        while !self
            .stderr
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains(needle))
        {
            assert!(
                start.elapsed() < deadline,
                "[{}] no stderr line with {needle:?} within {deadline:?}\n{}",
                self.label,
                self.stderr_tail()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// The first `meta/on_error` notification of `category` after the first
    /// `skip` of them, answering callbacks while it waits.
    fn wait_for_on_error(&mut self, category: &str, skip: usize, deadline: Duration) -> Value {
        let start = Instant::now();
        loop {
            self.pump();
            if let Some(event) = self
                .on_error
                .iter()
                .filter(|event| event["category"] == json!(category))
                .nth(skip)
            {
                return event.clone();
            }
            assert!(
                start.elapsed() < deadline,
                "[{}] no meta/on_error {category} within {deadline:?}: {:?}\n{}",
                self.label,
                self.on_error,
                self.stderr_tail()
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    /// Drain stdout without blocking, answering callbacks.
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
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Boot a gateway whose roster is the specialist alone, materialized at
/// startup.
fn boot(label: &str, state: &Path, host_config: &Path, fault: Option<&str>) -> Gateway {
    boot_with(
        label,
        state,
        host_config,
        fault,
        vec![roster_spec()],
        "eager_materialize",
        HELD_DELAY_MS,
    )
}

/// Boot a gateway with mob announcements enabled over `state`, answering
/// its roster callback with `roster`, bootstrapping identities in
/// `bootstrap_mode`, and sealing an owed announcement once it has waited
/// `max_delay_ms`.
fn boot_with(
    label: &str,
    state: &Path,
    host_config: &Path,
    fault: Option<&str>,
    roster: Vec<Value>,
    bootstrap_mode: &str,
    max_delay_ms: u64,
) -> Gateway {
    boot_with_runnables(
        label,
        state,
        host_config,
        fault,
        roster,
        bootstrap_mode,
        max_delay_ms,
        &[],
    )
}

/// [`boot_with`], registering `runnables` as the host's schedule runnables
/// (`runtime_options.host_runnables`): their fires arrive as
/// `callback/schedule_fire` and are recorded in [`Gateway::fires`].
#[allow(clippy::too_many_arguments)]
fn boot_with_runnables(
    label: &str,
    state: &Path,
    host_config: &Path,
    fault: Option<&str>,
    roster: Vec<Value>,
    bootstrap_mode: &str,
    max_delay_ms: u64,
    runnables: &[&str],
) -> Gateway {
    let mut params = init_params(state, host_config, bootstrap_mode, max_delay_ms);
    if !runnables.is_empty() {
        params["runtime_options"]["host_runnables"] = json!(runnables);
    }
    boot_with_params(label, fault, roster, params)
}

/// Like [`boot`] over `roster`, sealing an owed announcement at once, with
/// a graceful stop that drains in-flight turns for up to `window_ms`.
fn boot_draining(
    label: &str,
    state: &Path,
    host_config: &Path,
    roster: Vec<Value>,
    window_ms: u64,
) -> Gateway {
    let mut params = init_params(state, host_config, "eager_materialize", 0);
    params["shutdown_in_flight_drain_ms"] = json!(window_ms);
    boot_with_params(label, None, roster, params)
}

/// The `meta/init` params of a gateway with mob announcements enabled.
fn init_params(state: &Path, host_config: &Path, bootstrap_mode: &str, max_delay_ms: u64) -> Value {
    json!({
        "persistent_state": state,
        "mob_config": mob_config(),
        "has_roster_provider": true,
        "runtime_options": {
            "meerkat_config_path": host_config,
            "identity_bootstrap_mode": { "mode": bootstrap_mode },
            "mob_announcements": {
                "enabled": true,
                "batch": {
                    "max_count": 256,
                    "max_bytes": 1_048_576,
                    "max_delay_ms": max_delay_ms,
                    "min_wake_interval_ms": 0
                }
            }
        }
    })
}

fn boot_with_params(
    label: &str,
    fault: Option<&str>,
    roster: Vec<Value>,
    params: Value,
) -> Gateway {
    let mut gateway = Gateway::start(label, fault);
    gateway.roster = roster;
    // The customizer of a candidate launch's host gives another tool than
    // the authoritative launches' host does.
    if params["runtime_options"]["mob_composition"]["authority"] == json!("candidate") {
        gateway.customizer_tool = CANDIDATE_CUSTOMIZER_TOOL;
    }
    let response = gateway.request("meta/init", params, INIT_TIMEOUT);
    assert!(
        response.get("error").is_none(),
        "[{label}] init failed: {response}\n{}",
        gateway.stderr_tail()
    );
    gateway
}

fn deliveries(gateway: &mut Gateway) -> Vec<Value> {
    gateway.call(
        "meta/mob_announcements/deliveries/list",
        json!({ "member": member(IDENTITY) }),
    )["deliveries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

#[test]
fn a_burst_lost_acknowledgment_and_crash_mid_turn_deliver_exactly_once() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    // Boot 1 aborts right after the native commit of the first batch.
    let mut first = boot(
        "boot-1",
        state.path(),
        &host_config,
        Some("after_native_commit"),
    );
    // The subscription takes this gateway's own mob, the default.
    let subscription = first.call(
        "meta/mob_announcements/subscriptions/put",
        json!({
            "operation_id": "subscribe-1",
            "subscription_id": "ios-payments",
            "member": member(IDENTITY),
            "topics": [TOPIC]
        }),
    )["subscription"]
        .clone();
    assert_eq!(subscription["state"], json!("active"));
    let paused = first.call(
        "meta/mob_announcements/subscriptions/pause",
        json!({
            "operation_id": "pause-1",
            "subscription_id": "ios-payments",
            "expected_revision": subscription["revision"]
        }),
    );
    let revision = paused["subscription"]["revision"].clone();

    // The specialist's original work: its first attempt is held open.
    first.call(
        "meta/send",
        json!({ "identity": IDENTITY, "content": format!("{HOLD_MARKER}: investigate the checkout regression") }),
    );
    wait_until(
        "the original work to reach the model",
        SETTLE_TIMEOUT,
        || log.lock().unwrap().held,
    );

    // The burst is announced into this gateway's own mob (the default)
    // while the subscription is paused.
    for index in 0..BURST {
        let announced = first.call(
            "meta/mob_announcements/announce",
            json!({
                "source_key": format!("failure-{index}"),
                "topics": [TOPIC],
                "body": format!("card declined during checkout for order {index}")
            }),
        );
        assert_eq!(announced["captured"], json!(1));
    }
    assert!(
        deliveries(&mut first).is_empty(),
        "nothing is sealed while paused"
    );

    // Resume: one batch is sealed and committed natively, and the process
    // aborts before the announcement owner records the receipt.
    let resume = json!({
        "operation_id": "resume-1",
        "subscription_id": "ios-payments",
        "expected_revision": revision
    });
    first.send(&json!({
        "jsonrpc": "2.0",
        "id": "resume",
        "method": "meta/mob_announcements/subscriptions/resume",
        "params": resume
    }));
    let status = first.wait_for_exit(SETTLE_TIMEOUT);
    assert!(
        !status.success(),
        "boot 1 must die at the fault point: {status}\n{}",
        first.stderr_tail()
    );
    let first_tail = first.stderr_tail();
    assert!(
        first_tail.contains(&fault_line("after_native_commit")),
        "boot 1 died somewhere else\n{first_tail}"
    );
    drop(first);

    // Boot 2: the same state, no fault.
    let mut second = boot("boot-2", state.path(), &host_config, None);
    let batch_id = {
        let mut found = None;
        let start = Instant::now();
        while found.is_none() {
            assert!(
                start.elapsed() < SETTLE_TIMEOUT,
                "no delivery after restart"
            );
            let all = deliveries(&mut second);
            assert!(all.len() <= 1, "exactly one batch, never a second: {all:?}");
            if let Some(batch) = all.first()
                && batch["state"]["state"] == json!("delivered")
            {
                found = batch["id"].as_str().map(str::to_owned);
            }
            thread::sleep(Duration::from_millis(100));
        }
        found.unwrap()
    };
    let observed = second.call(
        "meta/mob_announcements/deliveries/observe",
        json!({ "batch_id": batch_id }),
    );
    assert_eq!(observed["native"]["status"], json!("applied"), "{observed}");
    assert_eq!(
        observed["batch"]["items"].as_array().map(Vec::len),
        Some(BURST),
        "the whole burst is one batch"
    );
    assert_eq!(
        observed["batch"]["state"]["state"],
        json!("delivered"),
        "the lost acknowledgment was reconciled from native evidence"
    );

    // Both the original work and the batch complete, then one more turn
    // exposes the whole transcript the specialist carries.
    wait_until("the batch turn to reach the model", SETTLE_TIMEOUT, || {
        log.lock()
            .unwrap()
            .requests
            .iter()
            .any(|request| last_message_text(request).contains(BATCH_MARKER))
    });
    wait_until("the batch input to complete", SETTLE_TIMEOUT, || {
        let observed = second.call(
            "meta/mob_announcements/deliveries/observe",
            json!({ "batch_id": batch_id }),
        );
        observed["input"]["completion"] == json!("completed")
    });
    second.call(
        "meta/send",
        json!({ "identity": IDENTITY, "content": format!("{FINAL_MARKER}: summarize") }),
    );
    wait_until("the final turn to reach the model", SETTLE_TIMEOUT, || {
        log.lock()
            .unwrap()
            .requests
            .iter()
            .any(|request| last_message_text(request).contains(FINAL_MARKER))
    });

    let log = log.lock().unwrap();
    let batch_turns = log
        .requests
        .iter()
        .filter(|request| last_message_text(request).contains(BATCH_MARKER))
        .count();
    assert_eq!(batch_turns, 1, "exactly one model call for the whole burst");
    let final_request = log
        .requests
        .iter()
        .rev()
        .find(|request| last_message_text(request).contains(FINAL_MARKER))
        .expect("final request");
    let transcript = message_texts(final_request);
    let originals = transcript
        .iter()
        .filter(|(role, text)| role == "user" && text.contains(HOLD_MARKER))
        .count();
    assert_eq!(
        originals, 1,
        "the original work is one input: {transcript:?}"
    );
    let batches = transcript
        .iter()
        .filter(|(_, text)| text.contains(BATCH_MARKER))
        .count();
    assert_eq!(batches, 1, "the batch was admitted once: {transcript:?}");
    assert!(
        transcript
            .iter()
            .any(|(role, text)| role == "assistant" && text.contains("original work complete")),
        "the original work completed after the restart: {transcript:?}"
    );
    assert!(
        transcript
            .iter()
            .any(|(role, text)| role == "assistant" && text.contains("noted the payment failures")),
        "the batch was processed: {transcript:?}"
    );
    // The evidence this run rests on, for the log.
    eprintln!(
        "mob announcement process evidence: batch={batch_id} items={} native={} input={} \
         model_requests={} batch_turns={batch_turns} original_inputs={originals} \
         batch_inputs={batches}",
        observed["batch"]["items"].as_array().map_or(0, Vec::len),
        observed["native"]["status"],
        observed["input"],
        log.requests.len(),
    );
    eprintln!(
        "mob announcement process evidence: boot 1 ended with {status}: {}",
        first_tail
            .lines()
            .find(|line| line.contains("announcement fault point"))
            .unwrap_or_default()
    );
    drop(log);
    second.shutdown_and_reap();
}

/// A member placed on a host is registered with this gateway, but this
/// gateway's runtime does not serve its session, so no delivery to it could
/// ever be admitted: a subscription for it is refused typed, and nothing is
/// created. A member the gateway serves subscribes on the same gateway.
///
/// The refusal reads the registered roster row alone. Under
/// `lazy_materialize` the roster pass leaves the placed member for its
/// first use, as the lazy modes always did, so nothing is created through
/// its host (none is bound here).
#[test]
fn a_subscription_for_a_member_placed_on_a_host_is_refused() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let base_url = start_model(Arc::new(Mutex::new(ModelLog::default())));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    let mut gateway = boot_with(
        "placed",
        state.path(),
        &host_config,
        None,
        vec![roster_spec(), placed_roster_spec()],
        "lazy_materialize",
        HELD_DELAY_MS,
    );
    let refused = gateway.request(
        "meta/mob_announcements/subscriptions/put",
        json!({
            "operation_id": "subscribe-placed",
            "subscription_id": "placed-payments",
            "member": member(PLACED_IDENTITY),
            "topics": [TOPIC]
        }),
        RPC_TIMEOUT,
    );
    assert_eq!(refused["error"]["code"], json!(-32047), "{refused}");
    assert_eq!(
        refused["error"]["data"]["kind"],
        json!("unusable_member"),
        "{refused}"
    );
    let absent = gateway.call(
        "meta/mob_announcements/subscriptions/get",
        json!({ "subscription_id": "placed-payments" }),
    );
    assert_eq!(
        absent["subscription"],
        Value::Null,
        "a refused subscription is not created: {absent}"
    );

    // The same gateway subscribes a member its runtime serves.
    let served = gateway.call(
        "meta/mob_announcements/subscriptions/put",
        json!({
            "operation_id": "subscribe-served",
            "subscription_id": "served-payments",
            "member": member(IDENTITY),
            "topics": [TOPIC]
        }),
    )["subscription"]
        .clone();
    assert_eq!(served["state"], json!("active"), "{served}");
    gateway.shutdown_and_reap();
}

/// A member whose profile opts into the member tools announces from its own
/// model turn. The call is attributed to it from this gateway's mob roster
/// and identity runtime, nothing else: the tool answers with a count, and
/// another member's subscription receives the announcement introduced as
/// the announcer's. The subscriber's profile does not opt in, so its model
/// is never offered the tools.
#[test]
fn a_member_announces_from_its_own_turn_as_itself() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    let mut gateway = boot_with(
        "member-tools",
        state.path(),
        &host_config,
        None,
        vec![roster_spec(), announcer_roster_spec()],
        "eager_materialize",
        // An owed announcement is sealed at once.
        0,
    );
    gateway.call(
        "meta/mob_announcements/subscriptions/put",
        json!({
            "operation_id": "subscribe-refunds",
            "subscription_id": "refunds",
            "member": member(IDENTITY),
            "topics": [TOPIC]
        }),
    );

    // The announcer's turn: its model calls mob_announce, and the tool's
    // answer comes back in the next request.
    gateway.call(
        "meta/send",
        json!({ "identity": ANNOUNCER, "content": format!("{ANNOUNCE_MARKER}: tell the mob") }),
    );
    wait_until(
        "the tool's answer to reach the model",
        SETTLE_TIMEOUT,
        || {
            log.lock()
                .unwrap()
                .requests
                .iter()
                .any(|request| last_message_role(request) == "tool")
        },
    );
    let (offered, answer) = {
        let log = log.lock().unwrap();
        let turn = log
            .requests
            .iter()
            .find(|request| {
                last_message_role(request) != "tool"
                    && last_message_text(request).contains(ANNOUNCE_MARKER)
            })
            .expect("the announcer's turn");
        let answered = log
            .requests
            .iter()
            .find(|request| last_message_role(request) == "tool")
            .expect("the tool's answer");
        (offered_tools(turn), last_message_text(answered))
    };
    for tool in MEMBER_TOOLS {
        assert!(
            offered.iter().any(|name| name == tool),
            "the announcer's profile opts into {tool}: {offered:?}"
        );
    }
    let answer: Value = serde_json::from_str(&answer).unwrap_or_else(|error| {
        panic!("the tool refused or did not answer JSON ({error}): {answer}")
    });
    assert_eq!(answer["mob_id"], json!(MOB_ID), "{answer}");
    assert_eq!(answer["key"], json!(ANNOUNCED_KEY), "{answer}");
    assert_eq!(answer["replayed"], json!(false), "{answer}");
    assert_eq!(
        answer["captured"],
        json!(1),
        "a count of the subscriptions that captured it: {answer}"
    );

    // The subscriber's batch carries it, as the announcer's.
    let batch_id = {
        let mut found = None;
        let start = Instant::now();
        while found.is_none() {
            assert!(
                start.elapsed() < SETTLE_TIMEOUT,
                "the announcement was never delivered\n{}",
                gateway.stderr_tail()
            );
            if let Some(batch) = deliveries(&mut gateway).first()
                && batch["state"]["state"] == json!("delivered")
            {
                found = batch["id"].as_str().map(str::to_owned);
            }
            thread::sleep(Duration::from_millis(100));
        }
        found.unwrap()
    };
    let observed = gateway.call(
        "meta/mob_announcements/deliveries/observe",
        json!({ "batch_id": batch_id }),
    );
    let items = observed["batch"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(items.len(), 1, "{observed}");
    let announcement = gateway.call(
        "meta/mob_announcements/get",
        json!({ "mob_id": items[0]["mob_id"], "source_key": items[0]["source_key"] }),
    )["announcement"]
        .clone();
    assert_eq!(
        announcement["announced_by"],
        json!({ "kind": "member", "identity": ANNOUNCER }),
        "{announcement}"
    );
    assert_eq!(
        announcement["body"],
        json!(ANNOUNCED_BODY),
        "{announcement}"
    );
    assert_eq!(announcement["mob_id"], json!(MOB_ID), "{announcement}");

    wait_until("the batch turn to reach the model", SETTLE_TIMEOUT, || {
        log.lock()
            .unwrap()
            .requests
            .iter()
            .any(|request| last_message_text(request).contains(BATCH_MARKER))
    });
    let log = log.lock().unwrap();
    let batch_turn = log
        .requests
        .iter()
        .find(|request| last_message_text(request).contains(BATCH_MARKER))
        .expect("the batch turn");
    let text = last_message_text(batch_turn);
    assert!(
        text.contains(&format!("by member \"{ANNOUNCER}\"")),
        "the batch introduces the announcement as the announcer's: {text}"
    );
    assert!(
        text.contains(&format!("> {ANNOUNCED_BODY}")),
        "the body is quoted: {text}"
    );
    let offered = offered_tools(batch_turn);
    assert!(
        !offered
            .iter()
            .any(|name| MEMBER_TOOLS.contains(&name.as_str())),
        "a profile that does not opt in is not offered the member tools: {offered:?}"
    );
    eprintln!(
        "mob announcement member tool evidence: answer={answer} batch={batch_id} \
         announced_by={} model_requests={}",
        announcement["announced_by"],
        log.requests.len()
    );
    drop(log);
    gateway.shutdown_and_reap();
}

/// A drained turn's announcement commits during the drain and is delivered
/// after the restart. The gateway is asked to stop with a drain window while
/// the announcer's turn is in flight, and its model calls `mob_announce` only
/// once the drain waits for the turn. The announcement commits, but the
/// dispatcher stopped when the dispatch loop ended, so nothing is delivered
/// in that boot. The next boot delivers it, as the announcer's.
#[test]
fn a_drained_turns_announcement_is_delivered_after_the_restart() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let roster = vec![roster_spec(), announcer_roster_spec()];

    let mut gateway = boot_draining(
        "drained-announce",
        state.path(),
        &host_config,
        roster.clone(),
        60_000,
    );
    gateway.call(
        "meta/mob_announcements/subscriptions/put",
        json!({
            "operation_id": "subscribe-refunds",
            "subscription_id": "refunds",
            "member": member(IDENTITY),
            "topics": [TOPIC]
        }),
    );
    gateway.call(
        "meta/send",
        json!({
            "identity": ANNOUNCER,
            "content": format!("{DRAINED_ANNOUNCE_MARKER}: tell the mob")
        }),
    );
    wait_until(
        "the announcer's turn to reach the model",
        SETTLE_TIMEOUT,
        || {
            log.lock()
                .unwrap()
                .requests
                .iter()
                .any(|request| last_message_text(request).contains(DRAINED_ANNOUNCE_MARKER))
        },
    );

    let shutdown_id = gateway.send_request("meta/shutdown", json!({}));
    gateway.wait_for_stderr(DRAIN_WAITING, SHUTDOWN_TIMEOUT);
    log.lock().unwrap().drained_turn_released = true;
    let shutdown = gateway.response(&shutdown_id, SHUTDOWN_TIMEOUT);
    gateway_shutdown::assert_persistent_shutdown_completed(
        &shutdown,
        &format!("[drained-announce] shutdown\n{}", gateway.stderr_tail()),
    );
    let drain = &shutdown["result"]["in_flight_drain"];
    assert_eq!(drain["outcome"], json!("drained"), "{shutdown}");
    assert_eq!(
        drain["ended"].as_array().map(|ended| ended
            .iter()
            .map(|run| run["terminal"].clone())
            .collect::<Vec<_>>()),
        Some(vec![json!("completed")]),
        "the announcing turn completes in the drain: {drain}"
    );
    let answer = {
        let log = log.lock().unwrap();
        let answered = log
            .requests
            .iter()
            .find(|request| last_message_role(request) == "tool")
            .expect("the tool's answer reaches the model");
        last_message_text(answered)
    };
    let answer: Value = serde_json::from_str(&answer).unwrap_or_else(|error| {
        panic!("the tool refused or did not answer JSON ({error}): {answer}")
    });
    assert_eq!(answer["key"], json!(ANNOUNCED_KEY), "{answer}");
    assert_eq!(answer["replayed"], json!(false), "{answer}");
    assert_eq!(
        answer["captured"],
        json!(1),
        "the subscription captured it during the drain: {answer}"
    );
    assert!(
        !log.lock()
            .unwrap()
            .requests
            .iter()
            .any(|request| last_message_text(request).contains(BATCH_MARKER)),
        "nothing is delivered in the boot that drained"
    );
    drop(gateway.stdin.take());
    let status = gateway.wait_for_exit(EXIT_TIMEOUT);
    assert!(
        status.success(),
        "[drained-announce] exit status {status}\n{}",
        gateway.stderr_tail()
    );

    let mut gateway = boot_with(
        "after-the-drain",
        state.path(),
        &host_config,
        None,
        roster,
        "eager_materialize",
        0,
    );
    let batch_id = {
        let mut found = None;
        let start = Instant::now();
        while found.is_none() {
            assert!(
                start.elapsed() < SETTLE_TIMEOUT,
                "the drained turn's announcement was never delivered\n{}",
                gateway.stderr_tail()
            );
            if let Some(batch) = deliveries(&mut gateway).first()
                && batch["state"]["state"] == json!("delivered")
            {
                found = batch["id"].as_str().map(str::to_owned);
            }
            thread::sleep(Duration::from_millis(100));
        }
        found.unwrap()
    };
    let observed = gateway.call(
        "meta/mob_announcements/deliveries/observe",
        json!({ "batch_id": batch_id }),
    );
    let items = observed["batch"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(items.len(), 1, "{observed}");
    let announcement = gateway.call(
        "meta/mob_announcements/get",
        json!({ "mob_id": items[0]["mob_id"], "source_key": items[0]["source_key"] }),
    )["announcement"]
        .clone();
    assert_eq!(
        announcement["announced_by"],
        json!({ "kind": "member", "identity": ANNOUNCER }),
        "{announcement}"
    );
    assert_eq!(
        announcement["body"],
        json!(ANNOUNCED_BODY),
        "{announcement}"
    );
    wait_until("the batch turn to reach the model", SETTLE_TIMEOUT, || {
        log.lock()
            .unwrap()
            .requests
            .iter()
            .any(|request| last_message_text(request).contains(BATCH_MARKER))
    });
    gateway.shutdown_and_reap();
}

// ---------------------------------------------------------------------------
// Members of a mob a member created
// ---------------------------------------------------------------------------

/// Boot a gateway whose roster is the lead alone, sealing an owed
/// announcement at once, with or without the member tools in the mobs its
/// members create.
fn boot_lead(label: &str, state: &Path, host_config: &Path, child_tools: bool) -> Gateway {
    boot_lead_with(label, state, host_config, child_tools, None)
}

/// [`boot_lead`], with the durable source of `unobserved_owner` reported
/// unobservable, so a child mob that session owns is restored held.
fn boot_lead_with(
    label: &str,
    state: &Path,
    host_config: &Path,
    child_tools: bool,
    unobserved_owner: Option<&str>,
) -> Gateway {
    let mut gateway = Gateway::start_with(label, None, unobserved_owner);
    gateway.roster = vec![lead_roster_spec()];
    let response = gateway.request(
        "meta/init",
        lead_init_params(state, host_config, child_tools),
        INIT_TIMEOUT,
    );
    assert!(
        response.get("error").is_none(),
        "[{label}] init failed: {response}\n{}",
        gateway.stderr_tail()
    );
    gateway
}

/// The `meta/init` params of a gateway whose roster is the lead, sealing an
/// owed announcement at once; `child_tools` opts child mobs into the member
/// tools.
fn lead_init_params(state: &Path, host_config: &Path, child_tools: bool) -> Value {
    json!({
        "persistent_state": state,
        "mob_config": mob_config(),
        "has_roster_provider": true,
        "runtime_options": {
            "meerkat_config_path": host_config,
            "identity_bootstrap_mode": { "mode": "eager_materialize" },
            "mob_announcements": {
                "enabled": true,
                "batch": {
                    "max_count": 256,
                    "max_bytes": 1_048_576,
                    "max_delay_ms": 0,
                    "min_wake_interval_ms": 0
                },
                "member_tools_in_child_mobs": child_tools
            }
        }
    })
}

/// The lead creates the child mob and spawns its member, whose first turn
/// answers the subscribe prompt. Returns once that turn reached the model.
/// `opt_in` has the child profile opt in to the member tools.
fn create_child(gateway: &mut Gateway, log: &Arc<Mutex<ModelLog>>, opt_in: bool) {
    let marker = if opt_in {
        CREATE_OPTED_MARKER
    } else {
        CREATE_MARKER
    };
    gateway.call(
        "meta/send",
        json!({ "identity": LEAD, "content": format!("{marker}: start a team") }),
    );
    let start = Instant::now();
    loop {
        gateway.pump();
        let log = log.lock().unwrap();
        if log.requests.iter().any(|request| {
            last_message_role(request) != "tool"
                && last_message_text(request).contains(SUBSCRIBE_MARKER)
        }) {
            return;
        }
        if start.elapsed() > SETTLE_TIMEOUT {
            let answered = log
                .requests
                .iter()
                .filter(|request| last_message_role(request) == "tool")
                .map(|request| (last_tool_called(request), last_message_text(request)))
                .collect::<Vec<_>>();
            panic!(
                "the child member's first turn never reached the model; the lead's \
                 tools answered {answered:?}\n{}",
                gateway.stderr_tail()
            );
        }
        drop(log);
        thread::sleep(Duration::from_millis(50));
    }
}

/// The tools the child member's first turn was offered.
fn child_turn_tools(log: &Arc<Mutex<ModelLog>>) -> Vec<String> {
    let log = log.lock().unwrap();
    let turn = log
        .requests
        .iter()
        .find(|request| {
            last_message_role(request) != "tool"
                && last_message_text(request).contains(SUBSCRIBE_MARKER)
        })
        .expect("the child member's first turn");
    offered_tools(turn)
}

/// Announce into the lead's mob and wait until the child member's batch is
/// delivered; returns its id.
fn announce_and_deliver_to_child(gateway: &mut Gateway, key: &str) -> String {
    announce_to_child(gateway, key);
    delivered_to_child(gateway, key)
}

/// Announce `key` into the lead's mob.
fn announce_to_child(gateway: &mut Gateway, key: &str) {
    gateway.call(
        "meta/mob_announcements/announce",
        json!({
            "mob_id": MOB_ID,
            "source_key": key,
            "topics": [TOPIC],
            "body": format!("{key}: the payment provider is degraded")
        }),
    );
}

/// The child member's batches that carry `key`.
fn child_batches_with(gateway: &mut Gateway, key: &str) -> Vec<Value> {
    gateway.call(
        "meta/mob_announcements/deliveries/list",
        json!({ "member": child_member() }),
    )["deliveries"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|batch| {
            batch["body"]
                .as_str()
                .is_some_and(|body| body.contains(key))
        })
        .collect()
}

/// Wait until the child member's batch carrying `key` is delivered; returns
/// its id.
fn delivered_to_child(gateway: &mut Gateway, key: &str) -> String {
    let start = Instant::now();
    loop {
        assert!(
            start.elapsed() < SETTLE_TIMEOUT,
            "the child member never received {key}\n{}",
            gateway.stderr_tail()
        );
        let delivered = gateway.call(
            "meta/mob_announcements/deliveries/list",
            json!({ "member": child_member() }),
        )["deliveries"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|batch| {
                batch["state"]["state"] == json!("delivered")
                    && batch["body"]
                        .as_str()
                        .is_some_and(|body| body.contains(key))
            });
        if let Some(batch) = delivered {
            return batch["id"].as_str().expect("a batch id").to_owned();
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Prompt the lead, and wait until the `tool` call its turn makes has
/// returned to the model; returns what the tool answered.
fn lead_calls(
    gateway: &mut Gateway,
    log: &Arc<Mutex<ModelLog>>,
    prompt: &str,
    tool: &str,
) -> String {
    gateway.call("meta/send", json!({ "identity": LEAD, "content": prompt }));
    let mut answer = None;
    wait_until(
        &format!("the lead's {tool} call to return"),
        SETTLE_TIMEOUT,
        || {
            gateway.pump();
            answer = log
                .lock()
                .unwrap()
                .requests
                .iter()
                .find(|request| {
                    last_message_role(request) == "tool"
                        && last_tool_called(request).as_deref() == Some(tool)
                })
                .map(last_message_text);
            answer.is_some()
        },
    );
    answer.unwrap_or_default()
}

/// The child member's subscription named `id`, as the host reads it now.
fn child_subscription(gateway: &mut Gateway, id: &str) -> Value {
    gateway.call(
        "meta/mob_announcements/subscriptions/get",
        json!({ "subscription_id": id }),
    )["subscription"]
        .clone()
}

/// Wait until the subscription named `id` has ended; returns it.
fn wait_until_ended(gateway: &mut Gateway, id: &str) -> Value {
    let start = Instant::now();
    loop {
        assert!(
            start.elapsed() < SETTLE_TIMEOUT,
            "the child member's subscription never ended\n{}",
            gateway.stderr_tail()
        );
        let current = child_subscription(gateway, id);
        if current["state"] == json!("ended") {
            return current;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// P1: under the `member_tools_in_child_mobs` ceiling, a member of a mob
/// the lead created, whose profile opts in to the member tools in its
/// `tools.bundles`, is offered them, subscribes itself to the lead's mob
/// from its own turn, and receives what is announced there.
#[test]
fn a_member_of_a_mob_a_member_created_subscribes_itself_to_the_mob_above() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let mut gateway = boot_lead("child-tools", state.path(), &host_config, true);

    create_child(&mut gateway, &log, true);
    let offered = child_turn_tools(&log);
    for tool in MEMBER_TOOLS {
        assert!(
            offered.iter().any(|name| name == tool),
            "the child's profile is given {tool}: {offered:?}"
        );
    }
    // Its own subscription, attributed to it, names the lead's mob.
    let start = Instant::now();
    let subscription = loop {
        assert!(
            start.elapsed() < SETTLE_TIMEOUT,
            "the child member never subscribed itself\n{}",
            gateway.stderr_tail()
        );
        let listed = gateway.call(
            "meta/mob_announcements/subscriptions/list",
            json!({ "member": child_member() }),
        )["subscriptions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        if let Some(subscription) = listed.into_iter().next() {
            break subscription;
        }
        thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(subscription["member"], child_member(), "{subscription}");
    assert_eq!(
        subscription["selector"]["mobs"],
        json!([MOB_ID]),
        "{subscription}"
    );
    assert_eq!(subscription["state"], json!("active"), "{subscription}");

    announce_and_deliver_to_child(&mut gateway, "outage-1");
    gateway.shutdown_and_reap();
}

/// Under the ceiling, a child profile that does not opt in gets no member
/// tools: the bundle is offered to child mobs, never supplied to every
/// child profile.
#[test]
fn under_the_ceiling_a_child_profile_without_the_opt_in_gets_no_member_tools() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let mut gateway = boot_lead("child-no-opt-in", state.path(), &host_config, true);

    create_child(&mut gateway, &log, false);
    let offered = child_turn_tools(&log);
    for tool in MEMBER_TOOLS {
        assert!(
            !offered.iter().any(|name| name == tool),
            "a child profile without the opt-in is not given {tool}: {offered:?}"
        );
    }
    gateway.shutdown_and_reap();
}

/// Boot a gateway whose lead creates a mob and spawns its member, and
/// subscribe that member to the lead's mob through the host RPC. Without
/// the option the member is not offered the member tools.
fn host_subscribed_child(
    label: &str,
    state: &Path,
    host_config: &Path,
    log: &Arc<Mutex<ModelLog>>,
) -> (Gateway, Value) {
    let mut gateway = boot_lead(label, state, host_config, false);
    create_child(&mut gateway, log, false);
    let offered = child_turn_tools(log);
    for tool in MEMBER_TOOLS {
        assert!(
            !offered.iter().any(|name| name == tool),
            "the member tools are host-only by default: {offered:?}"
        );
    }
    let subscription = gateway.call(
        "meta/mob_announcements/subscriptions/put",
        json!({
            "operation_id": "subscribe-child",
            "subscription_id": "child-from-root",
            "member": child_member(),
            "topics": [TOPIC],
            "mobs": [MOB_ID]
        }),
    )["subscription"]
        .clone();
    assert_eq!(subscription["state"], json!("active"), "{subscription}");
    (gateway, subscription)
}

/// P2: the host RPC subscribes a member of a mob the lead created to the
/// lead's mob, and it receives what is announced there. A restart restores
/// the child mob with every other: its owner's session is durable, so it is
/// not held. The subscription stays active and the member is delivered to
/// again.
#[test]
fn the_host_subscribes_a_member_of_a_mob_a_member_created_across_a_restart() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let (mut gateway, subscription) =
        host_subscribed_child("child-host-1", state.path(), &host_config, &log);
    announce_and_deliver_to_child(&mut gateway, "outage-1");
    gateway.shutdown_and_reap();
    drop(gateway);

    // The same state again: the child mob is restored, running.
    let mut gateway = boot_lead("child-host-2", state.path(), &host_config, false);
    announce_and_deliver_to_child(&mut gateway, "outage-2");
    let current = child_subscription(&mut gateway, "child-from-root");
    assert_eq!(current["state"], json!("active"), "{current}");
    assert_eq!(current["revision"], subscription["revision"], "{current}");
    gateway.shutdown_and_reap();
}

/// P4: a restart that cannot observe the session of the member that created
/// a mob restores that child mob held, until its owner resolves. While it is
/// held, what is announced for its member stays owed: no batch is sealed for
/// a held mob, nothing is delivered, and the member's subscription stays
/// active, unchanged. The next restart observes the owner and restores the
/// child mob running, and what waited is delivered, once.
#[test]
fn a_held_child_mob_keeps_its_member_subscribed_and_delivers_once_it_runs() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let (mut gateway, subscription) =
        host_subscribed_child("child-held-1", state.path(), &host_config, &log);
    announce_and_deliver_to_child(&mut gateway, "outage-1");
    // The child mob's owner: the lead's session, which created it.
    let owner = gateway.call("meta/status_identity", json!({ "identity": LEAD }))["session_id"]
        .as_str()
        .expect("the lead's session")
        .to_owned();
    gateway.shutdown_and_reap();
    drop(gateway);

    // The owner cannot be observed, so the child mob is restored held, and
    // outage-2 stays owed to its member. An owed announcement has no batch to
    // read, so the witness is the owner's report that the member's backlog is
    // not sealed because its mob is held; until then, and after, nothing
    // reaches the member.
    let mut gateway = boot_lead_with(
        "child-held-2",
        state.path(),
        &host_config,
        false,
        Some(&owner),
    );
    announce_to_child(&mut gateway, "outage-2");
    let start = Instant::now();
    loop {
        let batches = child_batches_with(&mut gateway, "outage-2");
        assert!(
            batches
                .iter()
                .all(|batch| batch["state"]["state"] != json!("delivered")),
            "the member of a held child mob received outage-2: {batches:?}"
        );
        if gateway.stderr_has_line(&[
            "announcement backlog not sealed this round",
            CHILD_MEMBER,
            "is hosted here but not running: held until its owner resolves",
        ]) {
            // That wording names a held and a quarantined mob alike: the
            // runtime's own line says this one is held.
            assert!(
                gateway.stderr_has_line(&[
                    "holding a restored child mob before activation",
                    CHILD_MOB,
                ]),
                "the child mob was not held\n{}",
                gateway.stderr_tail()
            );
            break;
        }
        assert!(
            start.elapsed() < SETTLE_TIMEOUT,
            "the restart never held the child mob with outage-2 owed\n{}",
            gateway.stderr_tail()
        );
        thread::sleep(Duration::from_millis(100));
    }
    let current = child_subscription(&mut gateway, "child-from-root");
    assert_eq!(current["state"], json!("active"), "{current}");
    assert_eq!(current["revision"], subscription["revision"], "{current}");
    gateway.shutdown_and_reap();
    drop(gateway);

    // The owner is observed again: the child mob runs, and what waited is
    // delivered, once.
    let mut gateway = boot_lead("child-held-3", state.path(), &host_config, false);
    let delivered = delivered_to_child(&mut gateway, "outage-2");
    let batches = child_batches_with(&mut gateway, "outage-2");
    assert_eq!(batches.len(), 1, "{batches:?}");
    assert_eq!(batches[0]["id"], json!(delivered), "{batches:?}");
    let current = child_subscription(&mut gateway, "child-from-root");
    assert_eq!(current["state"], json!("active"), "{current}");
    assert_eq!(current["revision"], subscription["revision"], "{current}");
    gateway.shutdown_and_reap();
}

/// P3: a member retired from its mob's roster has no live incarnation to
/// deliver to, so its batch waits and nothing ends. Destroying its mob then
/// ends the subscription as `member_mob_ended`.
#[test]
fn a_retired_member_waits_until_its_destroyed_mob_ends_the_subscription() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let (mut gateway, _) = host_subscribed_child("child-retire", state.path(), &host_config, &log);
    announce_and_deliver_to_child(&mut gateway, "outage-1");

    // The lead retires the member: off its mob's roster, it has no live
    // incarnation to deliver to, so its batch waits and nothing ends.
    let answer = lead_calls(
        &mut gateway,
        &log,
        &format!("{RETIRE_MARKER}: the worker is done"),
        "mob_retire_member",
    );
    gateway.call(
        "meta/mob_announcements/announce",
        json!({
            "mob_id": MOB_ID,
            "source_key": "outage-2",
            "topics": [TOPIC],
            "body": "outage-2: the payment provider is degraded"
        }),
    );
    // An attempt for it commits nothing: the batch is owed again, and the
    // member's marker says why. Waiting ends nothing.
    let start = Instant::now();
    let waiting = loop {
        if start.elapsed() > SETTLE_TIMEOUT {
            let listed = gateway.call(
                "meta/mob_announcements/deliveries/list",
                json!({ "member": child_member() }),
            );
            panic!(
                "the retired member's batch never waited on member_not_live; retire \
                 answered {answer}; deliveries {listed}\n{}",
                gateway.stderr_tail()
            );
        }
        if child_subscription(&mut gateway, "child-from-root")["state"] == json!("ended") {
            break None;
        }
        let owed = gateway.call(
            "meta/mob_announcements/deliveries/list",
            json!({ "member": child_member() }),
        )["deliveries"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .find(|batch| {
                batch["body"]
                    .as_str()
                    .is_some_and(|body| body.contains("outage-2"))
            });
        if let Some(batch) = owed {
            let observed = gateway.call(
                "meta/mob_announcements/deliveries/observe",
                json!({ "batch_id": batch["id"] }),
            );
            if observed["batch"]["state"]["state"] == json!("sealed")
                && observed["marker"]["cause"]["kind"] == json!("member_not_live")
                && observed["marker"]["evidence"] == json!("local")
            {
                break Some(batch);
            }
        }
        thread::sleep(Duration::from_millis(100));
    };
    if let Some(batch) = &waiting {
        // One more attempt, made and answered before this returns.
        gateway.call(
            "meta/mob_announcements/deliveries/reconcile",
            json!({ "batch_id": batch["id"] }),
        );
    }
    let current = child_subscription(&mut gateway, "child-from-root");
    assert_eq!(
        current["state"],
        json!("active"),
        "{current}\nretire answered: {answer}"
    );
    assert!(waiting.is_some(), "the batch waits for the member");

    // The lead destroys the child mob: the subscription ends typed.
    gateway.call(
        "meta/send",
        json!({ "identity": LEAD, "content": format!("{DESTROY_MARKER}: the team is done") }),
    );
    let ended = wait_until_ended(&mut gateway, "child-from-root");
    assert_eq!(
        ended["ended"],
        json!({ "kind": "member_mob_ended", "why": "destroyed" }),
        "{ended}"
    );
    gateway.shutdown_and_reap();
}

// ---------------------------------------------------------------------------
// Announcement sources across a crash
// ---------------------------------------------------------------------------

const SOURCE_TOPIC: &str = "mail.received";
const SOURCE_ITEM_MARKER: &str = "SOURCE-ITEM-INVOICE-7";
/// A source item whose first turn the loopback model holds open.
const HELD_ITEM_MARKER: &str = "SOURCE-ITEM-HELD-TURN";
/// A source item collected after the held one.
const LATER_ITEM_MARKER: &str = "SOURCE-ITEM-LATER";
/// The opening of the notice a redelivery carries.
const REDELIVERY_NOTICE: &str = "These redeliver announcements of batch";

/// The verified account the source "inbox" reads.
fn inbox_principal() -> Value {
    json!({
        "kind": "connector_verified_account",
        "issuer": "https://accounts.example",
        "strategy_id": "oauth-code",
        "subject": "subject-1"
    })
}

/// Boot a gateway over `state` whose roster is the specialist, sealing an
/// owed announcement at once.
fn boot_collecting(label: &str, state: &Path, host_config: &Path, fault: Option<&str>) -> Gateway {
    boot_with(
        label,
        state,
        host_config,
        fault,
        vec![roster_spec()],
        "eager_materialize",
        0,
    )
}

/// Declare the source "inbox" in this gateway's mob, take its baseline, and
/// subscribe the specialist to its topic.
fn declare_live_inbox(gateway: &mut Gateway) {
    gateway.call(
        "meta/mob_announcements/sources/put",
        json!({
            "operation_id": "put-inbox",
            "source_id": "inbox",
            "identity": {
                "provider": "google.gmail",
                "principal": inbox_principal(),
                "scope": { "kind": "mailbox_label", "id": "INBOX" }
            },
            "connection": { "kind": "connect_setup", "id": "setup-1" },
            "observation": { "baseline": "delta", "deletions": "explicit" },
            "topics": [SOURCE_TOPIC],
            "audience": [{ "kind": "member", "member": member(IDENTITY) }]
        }),
    );
    let baseline = gateway.call(
        "meta/mob_announcements/sources/advance",
        json!({
            "operation_id": "baseline",
            "source_id": "inbox",
            "expected_revision": 1,
            "expected_version": 0,
            "principal": inbox_principal(),
            "next_cursor": "c1",
            "coverage": "complete"
        }),
    );
    assert_eq!(
        baseline["source"]["collection"],
        json!("live"),
        "{baseline}"
    );
    gateway.call(
        "meta/mob_announcements/subscriptions/put",
        json!({
            "operation_id": "subscribe-inbox",
            "subscription_id": "inbox-mail",
            "member": member(IDENTITY),
            "topics": [SOURCE_TOPIC]
        }),
    );
}

/// The collector's step that brings one new invoice mail.
fn invoice_step() -> Value {
    json!({
        "operation_id": "schedule:collector:occurrence:1:v1",
        "source_id": "inbox",
        "expected_revision": 1,
        "expected_version": 1,
        "principal": inbox_principal(),
        "next_cursor": "c2",
        "items": [{
            "item_id": "msg-7",
            "version": "h-1",
            "change": "upsert",
            "topics": [SOURCE_TOPIC],
            "body": format!("{SOURCE_ITEM_MARKER}: an invoice arrived")
        }]
    })
}

/// Send the invoice step to a gateway booted at `point` and wait for it to
/// die there.
fn advance_into_fault(gateway: &mut Gateway, point: &str) {
    gateway.send(&json!({
        "jsonrpc": "2.0",
        "id": "advance",
        "method": "meta/mob_announcements/sources/advance",
        "params": invoice_step()
    }));
    let status = gateway.wait_for_exit(SETTLE_TIMEOUT);
    assert!(
        !status.success(),
        "the gateway must die at the fault point: {status}\n{}",
        gateway.stderr_tail()
    );
    let tail = gateway.stderr_tail();
    assert!(
        tail.contains(&fault_line(point)),
        "the gateway died somewhere else\n{tail}"
    );
}

/// The specialist's one delivered batch, waiting until it is delivered and
/// checking at every read that there is never a second one.
fn the_one_delivered_batch(gateway: &mut Gateway) -> Value {
    let start = Instant::now();
    loop {
        assert!(
            start.elapsed() < SETTLE_TIMEOUT,
            "the item was never delivered\n{}",
            gateway.stderr_tail()
        );
        let all = deliveries(gateway);
        assert!(all.len() <= 1, "exactly one batch, never a second: {all:?}");
        if let Some(batch) = all.first()
            && batch["state"]["state"] == json!("delivered")
        {
            return batch.clone();
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// How many model requests carried the invoice as their new input.
fn invoice_turns(log: &Arc<Mutex<ModelLog>>) -> usize {
    log.lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| last_message_text(request).contains(SOURCE_ITEM_MARKER))
        .count()
}

#[test]
fn a_gateway_killed_inside_an_advance_keeps_neither_items_nor_cursor() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    let mut first = boot_collecting("inside-1", state.path(), &host_config, None);
    declare_live_inbox(&mut first);
    first.shutdown_and_reap();
    drop(first);

    // Boot 2 dies inside the advance's transaction, after its item and its
    // cursor were written and before the commit.
    let mut second = boot_collecting(
        "inside-2",
        state.path(),
        &host_config,
        Some("inside_source_advance"),
    );
    advance_into_fault(&mut second, "inside_source_advance");
    drop(second);

    // Boot 3: neither the item nor the cursor survived.
    let mut third = boot_collecting("inside-3", state.path(), &host_config, None);
    let source = third.call(
        "meta/mob_announcements/sources/get",
        json!({ "source_id": "inbox" }),
    )["source"]
        .clone();
    assert_eq!(source["cursor"]["version"], json!(1), "{source}");
    assert_eq!(source["cursor"]["token"], json!("c1"), "{source}");
    assert!(deliveries(&mut third).is_empty(), "nothing was captured");
    // The same step is new to the store: it commits now, and is delivered.
    let advanced = third.call("meta/mob_announcements/sources/advance", invoice_step());
    assert_eq!(advanced["replayed"], json!(false), "{advanced}");
    assert_eq!(
        advanced["items"][0]["outcome"],
        json!("announced"),
        "{advanced}"
    );
    assert_eq!(
        advanced["source"]["cursor"]["version"],
        json!(2),
        "{advanced}"
    );
    let batch = the_one_delivered_batch(&mut third);
    wait_until(
        "the invoice turn to reach the model",
        SETTLE_TIMEOUT,
        || invoice_turns(&log) > 0,
    );
    assert_eq!(invoice_turns(&log), 1, "{batch}");
    third.shutdown_and_reap();
}

#[test]
fn a_gateway_killed_after_an_advance_delivers_its_items_exactly_once() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    let mut first = boot_collecting("after-1", state.path(), &host_config, None);
    declare_live_inbox(&mut first);
    first.shutdown_and_reap();
    drop(first);

    // Boot 2 dies after the advance committed, before the collector hears
    // its answer.
    let mut second = boot_collecting(
        "after-2",
        state.path(),
        &host_config,
        Some("after_source_advance"),
    );
    advance_into_fault(&mut second, "after_source_advance");
    drop(second);

    // Boot 3: the collector retries its step and is answered the original;
    // the specialist gets the invoice in exactly one batch and one turn.
    let mut third = boot_collecting("after-3", state.path(), &host_config, None);
    let retried = third.call("meta/mob_announcements/sources/advance", invoice_step());
    assert_eq!(retried["replayed"], json!(true), "{retried}");
    assert_eq!(
        retried["items"][0]["outcome"],
        json!("announced"),
        "the original answer: {retried}"
    );
    assert_eq!(
        retried["source"]["cursor"]["version"],
        json!(2),
        "{retried}"
    );
    let batch = the_one_delivered_batch(&mut third);
    let observed = third.call(
        "meta/mob_announcements/deliveries/observe",
        json!({ "batch_id": batch["id"] }),
    );
    assert_eq!(
        observed["batch"]["items"].as_array().map(Vec::len),
        Some(1),
        "{observed}"
    );
    wait_until(
        "the invoice turn to reach the model",
        SETTLE_TIMEOUT,
        || invoice_turns(&log) > 0,
    );
    assert_eq!(invoice_turns(&log), 1, "{observed}");
    third.shutdown_and_reap();
}

/// How long a candidate launch is watched over queued work: an
/// authoritative launch that seals at once delivers it well inside this.
const CANDIDATE_WATCH: Duration = Duration::from_secs(10);

/// A candidate launch (`runtime_options.mob_composition.authority =
/// "candidate"`) over the state its authoritative launch adopts leaves that
/// launch's work alone. The item a collector advanced into a source while
/// its batch was held is still queued when the candidate boots, sealing at
/// once: the candidate delivers it in no batch and runs no turn on it, its
/// reads answer, and every change it is asked for is refused typed with
/// nothing written. The authoritative launch that follows delivers the
/// item in exactly one batch and one turn.
#[test]
fn a_candidate_launch_leaves_queued_work_and_changes_to_the_authoritative_launch() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    // Boot 1, authoritative: the source, the subscription and one item, owed
    // but held for a minute.
    let mut first = boot("candidate-1", state.path(), &host_config, None);
    declare_live_inbox(&mut first);
    let advanced = first.call("meta/mob_announcements/sources/advance", invoice_step());
    assert_eq!(
        advanced["items"][0]["outcome"],
        json!("announced"),
        "{advanced}"
    );
    assert!(
        deliveries(&mut first).is_empty(),
        "the item is queued, not delivered"
    );
    first.shutdown_and_reap();
    drop(first);

    // Boot 2, a candidate whose batches would seal at once.
    let mut params = init_params(state.path(), &host_config, "eager_materialize", 0);
    params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
    let mut candidate = boot_with_params("candidate-2", None, vec![roster_spec()], params);
    let source = candidate.call(
        "meta/mob_announcements/sources/get",
        json!({ "source_id": "inbox" }),
    )["source"]
        .clone();
    assert_eq!(source["cursor"]["version"], json!(2), "{source}");
    let mut next_step = invoice_step();
    next_step["operation_id"] = json!("schedule:collector:occurrence:2:v1");
    next_step["expected_version"] = json!(2);
    next_step["next_cursor"] = json!("c3");
    next_step["items"][0]["item_id"] = json!("msg-9");
    for (method, params) in [
        ("meta/mob_announcements/sources/advance", next_step),
        (
            "meta/mob_announcements/announce",
            json!({ "source_key": "release-1", "topics": [TOPIC], "body": "a release" }),
        ),
        (
            "meta/mob_announcements/sources/pause",
            json!({ "operation_id": "pause-inbox", "source_id": "inbox", "expected_revision": 1 }),
        ),
        (
            "meta/mob_announcements/subscriptions/put",
            json!({
                "operation_id": "subscribe-more",
                "subscription_id": "more-mail",
                "member": member(IDENTITY),
                "topics": [TOPIC]
            }),
        ),
    ] {
        let refused = candidate.request(method, params, RPC_TIMEOUT);
        assert_eq!(
            refused["error"]["code"],
            json!(-32047),
            "{method}: {refused}"
        );
        assert_eq!(
            refused["error"]["data"]["kind"],
            json!("candidate_launch"),
            "{method}: {refused}"
        );
    }
    let start = Instant::now();
    while start.elapsed() < CANDIDATE_WATCH {
        candidate.pump();
        assert!(
            deliveries(&mut candidate).is_empty(),
            "a candidate delivered queued work\n{}",
            candidate.stderr_tail()
        );
        thread::sleep(Duration::from_millis(250));
    }
    assert_eq!(
        invoice_turns(&log),
        0,
        "a candidate ran a turn on queued work"
    );
    let source = candidate.call(
        "meta/mob_announcements/sources/get",
        json!({ "source_id": "inbox" }),
    )["source"]
        .clone();
    assert_eq!(
        source["cursor"]["version"],
        json!(2),
        "the refused advance moved nothing: {source}"
    );
    assert_eq!(source["state"], json!("active"), "{source}");
    candidate.shutdown_and_reap();
    drop(candidate);

    // Boot 3, authoritative, sealing at once: the item comes once.
    let mut third = boot_collecting("candidate-3", state.path(), &host_config, None);
    let batch = the_one_delivered_batch(&mut third);
    wait_until(
        "the invoice turn to reach the model",
        SETTLE_TIMEOUT,
        || invoice_turns(&log) > 0,
    );
    assert_eq!(invoice_turns(&log), 1, "{batch}");
    third.shutdown_and_reap();
}

/// The mob of [`mob_config`] with the specialist's profile as its
/// orchestrator: Meerkat owes the orchestrator of a resumed mob an
/// informational turn.
fn orchestrated_mob_config() -> String {
    let config = mob_config();
    let id_line = format!("id = \"{MOB_ID}\"\n");
    assert!(config.contains(&id_line), "{config}");
    config.replacen(
        &id_line,
        &format!("{id_line}orchestrator = \"specialist\"\n"),
        1,
    )
}

/// The `meta/init` params of a boot of [`orchestrated_mob_config`] whose
/// roster is the specialist, materialized at startup.
fn orchestrated_init_params(state: &Path, host_config: &Path) -> Value {
    json!({
        "persistent_state": state,
        "mob_config": orchestrated_mob_config(),
        "has_roster_provider": true,
        "runtime_options": {
            "meerkat_config_path": host_config,
            "identity_bootstrap_mode": { "mode": "eager_materialize" }
        }
    })
}

/// What Meerkat's resume notification to a mob's orchestrator says: "Mob
/// '<id>' resumed with N active meerkats and M wiring links. ...".
const RESUME_NOTIFICATION_MARKER: &str = "resumed with";

/// How many model requests carried the orchestrator's resume notification
/// as their new input.
fn resume_notification_turns(log: &Arc<Mutex<ModelLog>>) -> usize {
    log.lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| last_message_text(request).contains(RESUME_NOTIFICATION_MARKER))
        .count()
}

/// A candidate launch runs no resume turn of the mob's orchestrator. The
/// definition names the specialist's profile as the orchestrator, so
/// Meerkat owes a resumed mob's orchestrator an informational turn. A
/// candidate booted over the state its authoritative launch adopts runs
/// none within the window; the authoritative launch that follows runs it
/// once.
#[test]
fn a_candidate_launch_runs_no_orchestrator_resume_turn() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    // Boot 1, authoritative: creates the mob and materializes its
    // orchestrator. A created mob is owed no resume turn.
    let mut first = boot_with_params(
        "orchestrated-1",
        None,
        vec![roster_spec()],
        orchestrated_init_params(state.path(), &host_config),
    );
    first.shutdown_and_reap();
    drop(first);
    assert_eq!(resume_notification_turns(&log), 0);

    // Boot 2, a candidate over the same state.
    let mut params = orchestrated_init_params(state.path(), &host_config);
    params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
    let mut candidate = boot_with_params("orchestrated-2", None, vec![roster_spec()], params);
    let start = Instant::now();
    while start.elapsed() < CANDIDATE_WATCH {
        candidate.pump();
        assert_eq!(
            resume_notification_turns(&log),
            0,
            "a candidate ran the orchestrator's resume turn\n{}",
            candidate.stderr_tail()
        );
        thread::sleep(Duration::from_millis(250));
    }
    candidate.shutdown_and_reap();
    drop(candidate);

    // Boot 3, authoritative: the orchestrator's resume turn runs, once.
    let mut third = boot_with_params(
        "orchestrated-3",
        None,
        vec![roster_spec()],
        orchestrated_init_params(state.path(), &host_config),
    );
    let start = Instant::now();
    while resume_notification_turns(&log) == 0 {
        assert!(
            start.elapsed() < SETTLE_TIMEOUT,
            "the authoritative launch never ran the orchestrator's resume turn\n{}",
            third.stderr_tail()
        );
        third.pump();
        thread::sleep(Duration::from_millis(100));
    }
    let settled = Instant::now();
    while settled.elapsed() < Duration::from_secs(3) {
        third.pump();
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        resume_notification_turns(&log),
        1,
        "the authoritative launch runs the orchestrator's resume turn once"
    );
    third.shutdown_and_reap();
}

/// The second input a member is sent while its first turn is held open.
const QUEUED_BEHIND_MARKER: &str = "QUEUED-BEHIND-THE-HELD-TURN";
/// Input a candidate launch is sent, and refuses.
const REFUSED_INPUT_MARKER: &str = "SENT-TO-THE-CANDIDATE";
/// Other changes a candidate launch refuses typed, before reading its
/// params: a gate decision and a gating evaluation in any tier, every way
/// of creating a session, and the member declaration mutations, which write
/// durable member intent.
const CANDIDATE_REFUSED_CHANGES: [&str; 10] = [
    "meta/gating/decide",
    "meta/gating/evaluate",
    "meta/routing/resolve",
    "meta/spawn_member",
    "meta/ensure_member",
    "meta/spawn_helper",
    "meta/fork_helper",
    "meta/attach_existing_session",
    "mob/adopt_member_identity_declaration",
    "mob/apply_member_tool_declaration",
];
/// A member declaration read, which a candidate still answers.
const MEMBER_DECLARATION_READ: &str = "mob/member_tool_declaration";

/// The operator mutations a candidate launch refuses typed, each with the
/// params that make it one: the writes to state the authoritative launch
/// reads from the shared state directory (the WorkGraph, routes, memory,
/// labels, the Console's access policy and sessions, blobs, flow runs,
/// jobs) or from the gateway home (the Flow Editor's default draft store),
/// the calls that run a tool, a monitor or `rkat` on the host or write
/// outside it, and the live channel verbs.
fn candidate_refused_operator_mutations() -> Vec<(&'static str, Value)> {
    let mut mutations = vec![
        ("meta/mobpacks/deploy", json!({ "execute": true })),
        ("meta/mobpacks/validate", json!({ "rkat_validate": true })),
        (
            "meta/session_store/bigquery",
            json!({ "operation": "stream_insert_rows" }),
        ),
        // The operation as the handler reads it: trimmed.
        (
            "meta/session_store/bigquery",
            json!({ "operation": " stream_insert_rows" }),
        ),
        // A gating evaluation in any tier, with an approval route (whose
        // request would go out through the delivery module) or without
        // one: a candidate records no evaluation, so it gives none.
        ("meta/gating/evaluate", gating_evaluate("R3", true)),
        ("meta/gating/evaluate", gating_evaluate("R3", false)),
        ("meta/gating/evaluate", gating_evaluate("R1", false)),
    ];
    mutations.extend(
        [
            "meta/workgraph/create",
            "meta/workgraph/update",
            "meta/workgraph/claim",
            "meta/workgraph/release",
            "meta/workgraph/close",
            "meta/workgraph/block",
            "meta/workgraph/unblock",
            "meta/workgraph/link",
            "meta/workgraph/evidence/add",
            "meta/workgraph/policy/escalate",
            "meta/workgraph/goal/create",
            "meta/workgraph/goal/confirm",
            "meta/workgraph/goal/request_close",
            "meta/workgraph/attention/pause",
            "meta/workgraph/attention/resume",
            "meta/workgraph/attention/reassign",
            "meta/workgraph/attention/prune",
            "meta/workgraph/attention/break_glass_reassign",
            "meta/workgraph/attention/reconcile",
            // The mob's operator instructions, which the authoritative
            // launch delivers to its members.
            "meta/set_instruction",
            "meta/revoke_instruction",
            "meta/call_tool",
            "meta/routing/routes/add",
            "meta/routing/routes/delete",
            "meta/memory/index",
            "meta/memory/quarantine/decide",
            "meta/agent_memory/remember",
            "meta/agent_memory/update",
            "meta/agent_memory/forget",
            "meta/agent_memory/forget_in_scope",
            "meta/agent_memory/purge",
            "meta/mob_labels/set",
            "meta/mob_labels/delete",
            "meta/run_labels/set",
            "meta/run_labels/delete",
            "meta/access/set",
            "meta/access/enable",
            "meta/access/rules/upsert",
            "meta/access/rules/delete",
            "meta/access/groups/set",
            "meta/access/groups/delete",
            "meta/console/revoke_sessions",
            "meta/console/recover_send",
            "meta/blob/upload",
            "meta/cancel_flow",
            "jobs/cancel",
            "jobs/retry",
            "monitors/start",
            "meta/live/close",
            "meta/live/refresh",
            "meta/live/send_input",
            "meta/live/commit_input",
            "meta/live/interrupt",
            "meta/live/truncate",
            "meta/live/playback_complete",
            "meta/live/replacement_required",
            "meta/live/playback_owner/register",
            "meta/live/playback_owner/revoke",
            "live/webrtc/answer",
            "meta/mobpacks/create",
            "meta/mobpacks/save",
            "meta/mobpacks/delete",
            "meta/mobpacks/undo",
            "meta/mobpacks/redo",
            MODULE_CALL,
            "meta/reconcile",
        ]
        .into_iter()
        .map(|method| (method, json!({}))),
    );
    mutations
}

/// A call passed through to a loaded module, which a candidate refuses
/// whether or not the module is loaded: a module call is opaque and can act.
const MODULE_CALL: &str = "custom-module/act";

/// The params of a `meta/gating/evaluate` of an action of tier
/// `risk_tier`, naming an approval route when `routed`.
fn gating_evaluate(risk_tier: &str, routed: bool) -> Value {
    let mut params = json!({ "action": "deploy", "actor_id": "ops", "risk_tier": risk_tier });
    if routed {
        params["approval_recipient"] = json!("lead@example.test");
        params["approval_channel"] = json!("email");
    }
    params
}

/// Reads and plans a candidate launch still answers, next to the mutations
/// it refuses: whatever they answer, it is not the candidate refusal.
fn candidate_served_reads() -> Vec<(&'static str, Value)> {
    vec![
        ("meta/mobpacks/deploy", json!({ "execute": false })),
        ("meta/mobpacks/validate", json!({})),
        (
            "meta/session_store/bigquery",
            json!({ "operation": "read_rows" }),
        ),
        ("meta/gating/pending", json!({})),
        ("meta/gating/audit", json!({})),
        ("meta/collect_completed", json!({})),
        ("meta/workgraph/list", json!({})),
        ("meta/mob_labels/get", json!({})),
        ("meta/routing/routes/list", json!({})),
        ("jobs/list", json!({})),
        ("meta/instruction_status", json!({})),
    ]
}
/// The stdio methods that admit member input or act on a member's runs.
const MEMBER_INPUT_METHODS: [&str; 13] = [
    "meta/send",
    "meta/send_message",
    "meta/interact",
    "meta/dispatch",
    "meta/delivery/send",
    "meta/cross_mob/send",
    "meta/run_flow",
    "meta/reload_member",
    "meta/stop_member_run",
    "meta/force_cancel_member",
    "meta/compact_member",
    "meta/member_activate_instruction",
    "meta/live/open",
];

/// How many model requests carried `marker` as their new input.
fn turns_on(log: &Arc<Mutex<ModelLog>>, marker: &str) -> usize {
    log.lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| last_message_text(request).contains(marker))
        .count()
}

/// Watch a candidate for [`CANDIDATE_WATCH`]: the model gets no request.
fn assert_candidate_runs_nothing(candidate: &mut Gateway, log: &Arc<Mutex<ModelLog>>) {
    let requests = log.lock().unwrap().requests.len();
    let start = Instant::now();
    while start.elapsed() < CANDIDATE_WATCH {
        candidate.pump();
        assert_eq!(
            log.lock().unwrap().requests.len(),
            requests,
            "a candidate ran stored member work\n{}",
            candidate.stderr_tail()
        );
        thread::sleep(Duration::from_millis(250));
    }
}

/// Every durable input row of the runtime store under `state`, as stored.
/// Read once a gateway has exited, through a read-only connection.
fn stored_input_rows(state: &Path) -> Vec<(String, String, rusqlite::types::Value)> {
    let connection = rusqlite::Connection::open_with_flags(
        state.join("runtime.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the runtime store read-only");
    let mut statement = connection
        .prepare(
            "SELECT runtime_id, input_id, state_json FROM runtime_input_states \
             ORDER BY runtime_id, input_id",
        )
        .expect("prepare the input row read");
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("read the input rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("decode the input rows")
}

/// A stored input row's state document, decoded.
fn stored_input_document(state_json: &rusqlite::types::Value) -> Value {
    let bytes = match state_json {
        rusqlite::types::Value::Blob(bytes) => bytes.as_slice(),
        rusqlite::types::Value::Text(text) => text.as_bytes(),
        other => panic!("a stored input row holds no state document: {other:?}"),
    };
    serde_json::from_slice(bytes).expect("decode a stored input row's state document")
}

/// Assert that a candidate's graceful shutdown left the stored input rows
/// `before`, which the authoritative launch before it kept, byte for byte
/// as `after` holds them. A candidate materializes no member: Meerkat keeps
/// every member of a non-authoritative composition dormant, so no member
/// runtime registers there, and not even the recovery a registration makes
/// (an input staged for a run that died with the launch before goes back
/// to queued) runs. That recovery is the authoritative launch's. Any change
/// is the candidate's.
fn assert_rows_kept_byte_for_byte(
    before: &[(String, String, rusqlite::types::Value)],
    after: &[(String, String, rusqlite::types::Value)],
) {
    let documents = |rows: &[(String, String, rusqlite::types::Value)]| {
        rows.iter()
            .map(|(runtime_id, input_id, state_json)| {
                format!(
                    "{runtime_id} {input_id}: {}",
                    stored_input_document(state_json)
                )
            })
            .collect::<Vec<_>>()
    };
    assert!(
        after == before,
        "the candidate's graceful shutdown leaves every stored input row byte for byte as \
         it found it\nas kept: {:#?}\nas left: {:#?}",
        documents(before),
        documents(after)
    );
}

/// How the fixture exits a gateway before reopening the same store.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GatewayExit {
    Shutdown,
    Kill,
}

impl GatewayExit {
    fn reap(self, mut gateway: Gateway) {
        if self == Self::Shutdown {
            gateway.shutdown_and_reap();
        }
        // Drop kills and waits for this child if it has not already exited.
    }
}

/// The preceding authoritative shutdown stopped the mob. The candidate
/// reports the listed identity as deferred, not as broken or bootstrapped.
fn assert_stopped_candidate_bootstrap(bootstrap: &Value) {
    assert_eq!(bootstrap["complete"], json!(true), "{bootstrap}");
    assert_eq!(bootstrap["ready"], json!(true), "{bootstrap}");
    assert_eq!(bootstrap["timed_out"], json!(false), "{bootstrap}");
    assert_eq!(bootstrap["counts"]["broken"], json!(0), "{bootstrap}");
    assert_eq!(bootstrap["counts"]["deferred"], json!(1), "{bootstrap}");
    assert_eq!(bootstrap["identities"], json!({}), "{bootstrap}");
    assert_eq!(
        bootstrap["deferred"],
        json!([{ "identity": IDENTITY, "reason": "mob_stopped" }]),
        "{bootstrap}"
    );
}

/// A candidate launch over a store that holds a member's open run and an
/// input queued behind it runs neither. The authoritative launch holds the
/// specialist's turn open and queues a second input behind it; its
/// graceful shutdown keeps both for the next start, as Meerkat 0.9.5 keeps
/// a durable member's work. The candidate over that state materializes no
/// member (Meerkat keeps every member of a non-authoritative composition
/// dormant and refuses its wakes) and holds the run starts of every stored
/// session, so the model gets no request, and it refuses member input
/// typed, so nothing is admitted. Its graceful shutdown leaves every stored
/// input row byte for byte as it found it: with no member runtime
/// registered there, not even the recovery of the held turn's input, staged
/// for a run that died with the launch before, runs. The authoritative
/// launch that follows makes that recovery and runs that input and the
/// queued one, once each, and nothing the candidate refused.
#[test]
fn a_candidate_launch_runs_no_stored_member_work_and_the_authoritative_launch_runs_it_once() {
    held_work_across_a_candidate("held-work", GatewayExit::Shutdown);
}

/// The same with the candidate killed instead of shut down: the
/// authoritative launch that follows still runs the stored work once each.
#[test]
fn a_killed_candidate_leaves_the_stored_member_work_to_the_authoritative_launch() {
    held_work_across_a_candidate("killed-held-work", GatewayExit::Kill);
}

fn held_work_across_a_candidate(label: &str, end: GatewayExit) {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    // Boot 1, authoritative: a held turn and an input queued behind it.
    let mut first = boot(&format!("{label}-1"), state.path(), &host_config, None);
    first.call(
        "meta/send",
        json!({ "identity": IDENTITY, "content": format!("{HOLD_MARKER}: reconcile the refunds") }),
    );
    wait_until("the held turn to reach the model", SETTLE_TIMEOUT, || {
        log.lock().unwrap().held
    });
    first.call(
        "meta/send",
        json!({ "identity": IDENTITY, "content": format!("{QUEUED_BEHIND_MARKER}: then summarize") }),
    );
    first.shutdown_and_reap();
    drop(first);
    assert_eq!(
        (
            turns_on(&log, HOLD_MARKER),
            turns_on(&log, QUEUED_BEHIND_MARKER)
        ),
        (1, 0)
    );
    let rows_before = stored_input_rows(state.path());
    let journal = mob_journal_kinds(state.path());

    // Boot 2, a candidate over the same state: it admits no member input,
    // and it runs nothing.
    let mut params = init_params(state.path(), &host_config, "eager_materialize", 0);
    params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
    let mut candidate = boot_with_params(&format!("{label}-2"), None, vec![roster_spec()], params);
    // A stopped mob's roster is not weighed, but the member still has its
    // stored status. Neither fact authorizes the candidate to run its turn.
    let bootstrap = candidate.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    let status = candidate.call("meta/status_identity", json!({ "identity": IDENTITY }));
    assert_stopped_candidate_bootstrap(&bootstrap);
    assert_eq!(status["state"], json!("active"), "{status}");
    for method in MEMBER_INPUT_METHODS {
        let refused = candidate.request(
            method,
            json!({ "identity": IDENTITY, "content": format!("{REFUSED_INPUT_MARKER}: {method}") }),
            RPC_TIMEOUT,
        );
        assert_eq!(
            refused["error"]["code"],
            json!(-32047),
            "{method}: {refused}"
        );
        assert_eq!(
            refused["error"]["data"]["kind"],
            json!("candidate_launch"),
            "{method}: {refused}"
        );
    }
    for method in CANDIDATE_REFUSED_CHANGES {
        let refused = candidate.request(method, json!({}), RPC_TIMEOUT);
        assert_eq!(
            refused["error"]["code"],
            json!(-32047),
            "{method}: {refused}"
        );
        assert_eq!(
            refused["error"]["data"]["kind"],
            json!("candidate_launch"),
            "{method}: {refused}"
        );
    }
    let read = candidate.request(
        MEMBER_DECLARATION_READ,
        json!({ "agent_identity": IDENTITY }),
        RPC_TIMEOUT,
    );
    assert!(
        read["error"]["code"] != json!(-32047)
            && read["error"]["data"]["kind"] != json!("candidate_launch"),
        "a candidate still answers {MEMBER_DECLARATION_READ}: {read}"
    );
    for (method, params) in candidate_refused_operator_mutations() {
        let refused = candidate.request(method, params, RPC_TIMEOUT);
        assert_eq!(
            (
                refused["error"]["code"].clone(),
                refused["error"]["data"]["kind"].clone()
            ),
            (json!(-32047), json!("candidate_launch")),
            "{method}: {refused}"
        );
    }
    for (method, params) in candidate_served_reads() {
        let served = candidate.request(method, params, RPC_TIMEOUT);
        assert!(
            served["error"]["code"] != json!(-32047)
                && served["error"]["data"]["kind"] != json!("candidate_launch"),
            "a candidate still answers {method}: {served}"
        );
    }
    assert_candidate_runs_nothing(&mut candidate, &log);
    end.reap(candidate);
    assert_rows_kept_byte_for_byte(&rows_before, &stored_input_rows(state.path()));
    assert_eq!(mob_journal_kinds(state.path()), journal);

    // Boot 3, authoritative: the held turn's input runs again, then the queued
    // input runs.
    let mut third = boot(&format!("{label}-3"), state.path(), &host_config, None);
    // It passes a module call through: the module is not loaded here.
    let module_call = third.request(MODULE_CALL, json!({}), RPC_TIMEOUT);
    assert_eq!(module_call["error"]["code"], json!(-32601), "{module_call}");
    wait_until(
        "the queued input's turn to reach the model",
        SETTLE_TIMEOUT,
        || turns_on(&log, QUEUED_BEHIND_MARKER) > 0,
    );
    let settled = Instant::now();
    while settled.elapsed() < Duration::from_secs(3) {
        third.pump();
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        (
            turns_on(&log, HOLD_MARKER),
            turns_on(&log, QUEUED_BEHIND_MARKER),
            turns_on(&log, REFUSED_INPUT_MARKER)
        ),
        (2, 1, 0),
        "the authoritative launch runs the held turn's input again and the queued input, \
         once each, and nothing the candidate refused ever runs"
    );
    third.shutdown_and_reap();
}

/// The roster of a new version: the specialist moves to the announcer role,
/// a migration the launch declares, and the lead is new.
fn next_version_roster() -> Vec<Value> {
    let mut moved = roster_spec();
    moved["profile"] = json!("announcer");
    vec![moved, lead_roster_spec()]
}

/// The `meta/init` params of a launch of [`next_version_roster`]: its role
/// migration declared, a candidate when `candidate` is set.
fn next_version_params(state: &Path, host_config: &Path, candidate: bool) -> Value {
    let mut params = init_params(state, host_config, "eager_materialize", 0);
    params["role_migrations"] = json!([{ "identity": IDENTITY, "from_role": "specialist" }]);
    if candidate {
        params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
    }
    params
}

/// A candidate launch of a new version whose roster adds an identity and
/// moves a stored member to another role defers both to the authoritative
/// launch: creating a member and moving one are roster changes a candidate
/// does not make, and neither is a broken identity. Its bootstrap completes
/// with no broken identity, lists both as deferred with their reasons, and
/// its census names them. The authoritative launch with the same roster
/// wakes both.
#[test]
fn a_candidate_launch_defers_a_new_identity_and_a_role_move_to_the_authoritative_launch() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    // Boot 1, authoritative: the specialist is stored under its role.
    let mut first = boot("next-version-1", state.path(), &host_config, None);
    let bootstrap = first.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    assert_eq!(
        bootstrap["identities"][IDENTITY]["state"],
        json!("active"),
        "{bootstrap}"
    );
    // Keep the mob running in storage so the candidate can weigh the roster.
    GatewayExit::Kill.reap(first);
    let journal = mob_journal_kinds(state.path());

    // Boot 2, a candidate of the next version over the same state.
    let mut candidate = boot_with_params(
        "next-version-2",
        None,
        next_version_roster(),
        next_version_params(state.path(), &host_config, true),
    );
    let bootstrap = candidate.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    assert_eq!(
        (
            bootstrap["complete"].clone(),
            bootstrap["timed_out"].clone(),
            bootstrap["counts"]["broken"].clone(),
            bootstrap["counts"]["deferred"].clone(),
            bootstrap["deferred"].clone(),
            bootstrap["identities"].get(LEAD).is_none()
                && bootstrap["identities"].get(IDENTITY).is_none(),
        ),
        (
            json!(true),
            json!(false),
            json!(0),
            json!(2),
            json!([
                { "identity": LEAD, "reason": "create_member" },
                { "identity": IDENTITY, "reason": "move_role" },
            ]),
            true,
        ),
        "the candidate defers the new identity and the role move, and breaks neither: \
         {bootstrap}"
    );
    // The candidate's init took the declared migration and applied none of
    // it: Core still runs the specialist under its stored role.
    let specialist = candidate.call("meta/get_member", json!({ "member_id": IDENTITY }));
    assert_eq!(specialist["role"], json!("specialist"), "{specialist}");
    candidate.wait_for_stderr("these identities are deferred", SETTLE_TIMEOUT);
    assert!(
        candidate.stderr_has_line(&[
            "candidate launch roster census",
            "deferred=2",
            &format!("{LEAD} (create_member)"),
            &format!("{IDENTITY} (move_role)"),
        ]),
        "the census names the deferred identities\n{}",
        candidate.stderr_tail()
    );
    candidate.shutdown_and_reap();
    drop(candidate);

    assert_eq!(mob_journal_kinds(state.path()), journal);

    // Boot 3, authoritative, with the same roster: it creates the lead and
    // moves the specialist.
    let mut third = boot_with_params(
        "next-version-3",
        None,
        next_version_roster(),
        next_version_params(state.path(), &host_config, false),
    );
    let bootstrap = third.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    assert_eq!(
        (
            bootstrap["complete"].clone(),
            bootstrap["ready"].clone(),
            bootstrap["counts"]["broken"].clone(),
            bootstrap.get("deferred").cloned(),
            bootstrap["identities"][LEAD]["state"].clone(),
            bootstrap["identities"][IDENTITY]["state"].clone(),
        ),
        (
            json!(true),
            json!(true),
            json!(0),
            None,
            json!("active"),
            json!("active"),
        ),
        "the authoritative launch wakes both: {bootstrap}"
    );
    let specialist = third.call("meta/get_member", json!({ "member_id": IDENTITY }));
    assert_eq!(
        specialist["role"],
        json!("announcer"),
        "the authoritative launch applies the migration: {specialist}"
    );
    third.shutdown_and_reap();
}

/// The kinds of the events the mob store under `state` journals, in order.
/// Read once a gateway has exited, through a read-only connection.
fn mob_journal_kinds(state: &Path) -> Vec<String> {
    let connection = rusqlite::Connection::open_with_flags(
        state.join("event_log.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the mob store read-only");
    let mut statement = connection
        .prepare("SELECT CAST(event_json AS TEXT) FROM mob_events ORDER BY cursor")
        .expect("prepare the journal read");
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("read the journal")
        .map(|event| {
            // A stored row is `{"schema_version": .., "event": <MobEvent>}`.
            let event: Value = serde_json::from_str(&event.expect("a journal row"))
                .expect("a journal row is JSON");
            event["event"]["kind"]["type"]
                .as_str()
                .unwrap_or("?")
                .to_string()
        })
        .collect()
}

/// A candidate launch in eager_materialize over a store with a member and
/// two dormant identities, which a roster pass retired when its roster no
/// longer listed them, their sessions kept by Core (a retire of the
/// identity only releases its member, which stays a member). The member Core
/// restores stays active. Neither dormant identity is seated, and each is
/// deferred with the change its seat would make. The announcer was seated
/// and never woken, so its session is unborn (Core's lazy residency: a seat
/// builds nothing, and the first wake creates the session): the runtime
/// store holds none, and its wake would start one, so it is deferred as
/// fresh_session. The recorder ran a turn before the roster dropped it, so
/// its session is born: its seat would bind a member to that stored
/// session, which Core journals in the shared mob store, so it is deferred
/// as resume_member. The preceding gateway exits without stopping the mob.
/// The candidate's bootstrap leaves the journal unchanged, with no broken
/// identity. The next authoritative launch seats both dormant identities.
#[test]
fn a_candidate_launch_defers_a_dormant_identity_instead_of_resuming_it() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let all = || {
        vec![
            roster_spec(),
            announcer_roster_spec(),
            recorder_roster_spec(),
        ]
    };

    // Boot 1, authoritative: every identity is a member, and only the
    // recorder runs a turn, which creates its session.
    let mut first = boot_with(
        "dormant-1",
        state.path(),
        &host_config,
        None,
        all(),
        "eager_materialize",
        HELD_DELAY_MS,
    );
    let bootstrap = first.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    assert_eq!(
        (
            bootstrap["identities"][IDENTITY]["state"].clone(),
            bootstrap["identities"][ANNOUNCER]["state"].clone(),
            bootstrap["identities"][RECORDER]["state"].clone(),
        ),
        (json!("active"), json!("active"), json!("active")),
        "{bootstrap}"
    );
    first.call(
        "meta/send",
        json!({ "identity": RECORDER, "content": format!("{RECORDER_MARKER}: say ok") }),
    );
    wait_until(
        "the recorder's turn to reach the model",
        SETTLE_TIMEOUT,
        || turns_on(&log, RECORDER_MARKER) > 0,
    );
    first.shutdown_and_reap();
    drop(first);
    // Boot 1b, authoritative, with a roster that lists neither the
    // announcer nor the recorder: its roster pass retires their members,
    // and Core keeps their sessions.
    let mut dropping = boot_with(
        "dormant-1b",
        state.path(),
        &host_config,
        None,
        vec![roster_spec()],
        "eager_materialize",
        HELD_DELAY_MS,
    );
    let bootstrap = dropping.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    assert_eq!(
        (
            bootstrap["ready"].clone(),
            bootstrap["identities"][IDENTITY]["state"].clone(),
            bootstrap["identities"].get(ANNOUNCER).is_none(),
            bootstrap["identities"].get(RECORDER).is_none(),
        ),
        (json!(true), json!("active"), true, true),
        "the roster pass retired the identities it no longer lists: {bootstrap}"
    );
    // The running-mob census distinguishes a fresh session from a resume.
    GatewayExit::Kill.reap(dropping);
    let journal = mob_journal_kinds(state.path());

    // Boot 2, a candidate over the same state.
    let mut params = init_params(
        state.path(),
        &host_config,
        "eager_materialize",
        HELD_DELAY_MS,
    );
    params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
    let mut candidate = boot_with_params("dormant-2", None, all(), params);
    let bootstrap = candidate.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    let specialist = candidate.call("meta/status_identity", json!({ "identity": IDENTITY }));
    let announcer = candidate.call("meta/status_identity", json!({ "identity": ANNOUNCER }));
    let recorder = candidate.call("meta/status_identity", json!({ "identity": RECORDER }));
    assert_eq!(
        (
            bootstrap["complete"].clone(),
            bootstrap["ready"].clone(),
            bootstrap["timed_out"].clone(),
            bootstrap["counts"]["broken"].clone(),
            bootstrap["counts"]["deferred"].clone(),
            bootstrap["deferred"].clone(),
            specialist["state"].clone(),
            announcer["state"].clone(),
            recorder["state"].clone(),
        ),
        (
            json!(true),
            json!(true),
            json!(false),
            json!(0),
            json!(2),
            json!([
                { "identity": ANNOUNCER, "reason": "fresh_session" },
                { "identity": RECORDER, "reason": "resume_member" },
            ]),
            json!("active"),
            json!("dormant"),
            json!("dormant"),
        ),
        "the candidate defers the dormant identities, the unborn seat as fresh_session and \
         the born one as resume_member, and keeps the restored member: \
         {bootstrap}\n{specialist}\n{announcer}\n{recorder}"
    );
    candidate.wait_for_stderr("these identities are deferred", SETTLE_TIMEOUT);
    assert!(
        candidate.stderr_has_line(&[
            "candidate launch roster census",
            "deferred=2",
            &format!("{ANNOUNCER} (fresh_session)"),
            &format!("{RECORDER} (resume_member)"),
        ]),
        "the census names the deferred identities\n{}",
        candidate.stderr_tail()
    );
    candidate.shutdown_and_reap();
    drop(candidate);
    assert_eq!(mob_journal_kinds(state.path()), journal);

    // Boot 3, authoritative: it seats both dormant identities again.
    let mut third = boot_with(
        "dormant-3",
        state.path(),
        &host_config,
        None,
        all(),
        "eager_materialize",
        HELD_DELAY_MS,
    );
    let bootstrap = third.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    assert_eq!(
        (
            bootstrap["complete"].clone(),
            bootstrap["counts"]["broken"].clone(),
            bootstrap.get("deferred").cloned(),
            bootstrap["identities"][ANNOUNCER]["state"].clone(),
            bootstrap["identities"][RECORDER]["state"].clone(),
        ),
        (
            json!(true),
            json!(0),
            None,
            json!("active"),
            json!("active")
        ),
        "the authoritative launch seats the dormant identities again: {bootstrap}"
    );
    third.shutdown_and_reap();
}

/// A candidate launch holds the members of a mob a member created as well:
/// child mobs share the gateway's runtime. The child mob's member is held
/// open on a batch when the authoritative launch shuts down, which keeps
/// its turn. The candidate over that state makes no model request, and the
/// authoritative launch that follows resumes the turn, once.
#[test]
fn a_candidate_launch_holds_a_child_mob_members_kept_turn() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    // Boot 1, authoritative: the child member's turn on a batch is held.
    let (mut first, _subscription) =
        host_subscribed_child("child-held-work-1", state.path(), &host_config, &log);
    announce_to_child(&mut first, &format!("{HOLD_MARKER}-child"));
    wait_until(
        "the child member's held turn to reach the model",
        SETTLE_TIMEOUT,
        || log.lock().unwrap().held,
    );
    first.shutdown_and_reap();
    drop(first);
    assert_eq!(turns_on(&log, HOLD_MARKER), 1);

    // Boot 2, a candidate over the same state: it runs nothing.
    let mut params = lead_init_params(state.path(), &host_config, false);
    params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
    let mut candidate =
        boot_with_params("child-held-work-2", None, vec![lead_roster_spec()], params);
    assert_candidate_runs_nothing(&mut candidate, &log);
    candidate.shutdown_and_reap();
    drop(candidate);

    // Boot 3, authoritative: the child member's kept turn resumes, once.
    let mut third = boot_lead("child-held-work-3", state.path(), &host_config, false);
    wait_until(
        "the child member's kept turn to reach the model again",
        SETTLE_TIMEOUT,
        || turns_on(&log, HOLD_MARKER) > 1,
    );
    let settled = Instant::now();
    while settled.elapsed() < Duration::from_secs(3) {
        third.pump();
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        turns_on(&log, HOLD_MARKER),
        2,
        "the authoritative launch resumes the child member's kept turn once"
    );
    third.shutdown_and_reap();
}

/// On a running mob the candidate names the omitted member it would retire,
/// without retiring it or touching its held work.
#[test]
fn a_candidate_launch_retires_no_member_its_roster_drops() {
    dropped_member_across_a_candidate(GatewayExit::Kill);
}

/// After graceful authoritative shutdown the candidate does not even weigh
/// the omitted member. Its next authoritative launch still resumes the work.
#[test]
fn a_candidate_launch_leaves_an_unlisted_member_of_a_stopped_mob_alone() {
    dropped_member_across_a_candidate(GatewayExit::Shutdown);
}

fn dropped_member_across_a_candidate(predecessor: GatewayExit) {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let both = || vec![roster_spec(), announcer_roster_spec()];

    // Boot 1, authoritative: the announcer has a durable, open turn.
    let mut first = boot_with(
        "dropped-member-1",
        state.path(),
        &host_config,
        None,
        both(),
        "eager_materialize",
        HELD_DELAY_MS,
    );
    first.call(
        "meta/send",
        json!({ "identity": ANNOUNCER, "content": format!("{HOLD_MARKER}: draft the release note") }),
    );
    wait_until("the held turn to reach the model", SETTLE_TIMEOUT, || {
        log.lock().unwrap().held
    });
    predecessor.reap(first);
    assert_eq!(turns_on(&log, HOLD_MARKER), 1);
    let journal = mob_journal_kinds(state.path());

    // Boot 2, a candidate whose roster drops the announcer.
    let mut params = init_params(
        state.path(),
        &host_config,
        "eager_materialize",
        HELD_DELAY_MS,
    );
    params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
    let mut candidate = boot_with_params("dropped-member-2", None, vec![roster_spec()], params);
    if predecessor == GatewayExit::Shutdown {
        let bootstrap = candidate.call(
            "meta/wait_identity_bootstrap",
            json!({ "timeout_ms": 60_000 }),
        );
        assert_stopped_candidate_bootstrap(&bootstrap);
        candidate.wait_for_stderr("these identities are deferred", SETTLE_TIMEOUT);
        assert!(candidate.stderr_has_line(&[
            "candidate launch roster census",
            "deferred=1",
            &format!("{IDENTITY} (mob_stopped)"),
        ]));
        assert!(!candidate.stderr_has_line(&["candidate launch roster census", ANNOUNCER]));
    } else {
        candidate.wait_for_stderr("the authoritative launch would retire", SETTLE_TIMEOUT);
        assert!(
            candidate.stderr_has_line(&[
                "candidate launch roster census",
                "would_retire=1",
                ANNOUNCER
            ]),
            "the census names the member the roster pass would retire\n{}",
            candidate.stderr_tail()
        );
    }
    for method in ["meta/retire", "meta/respawn", "meta/reset"] {
        let refused = candidate.request(method, json!({ "identity": IDENTITY }), RPC_TIMEOUT);
        assert_eq!(
            refused["error"]["code"],
            json!(-32047),
            "{method}: {refused}"
        );
        assert_eq!(
            refused["error"]["data"]["kind"],
            json!("candidate_launch"),
            "{method}: {refused}"
        );
    }
    assert_candidate_runs_nothing(&mut candidate, &log);
    candidate.shutdown_and_reap();
    drop(candidate);

    assert_eq!(mob_journal_kinds(state.path()), journal);

    // Boot 3, authoritative, listing the announcer again: its kept turn
    // resumes, once.
    let mut third = boot_with(
        "dropped-member-3",
        state.path(),
        &host_config,
        None,
        both(),
        "eager_materialize",
        HELD_DELAY_MS,
    );
    wait_until(
        "the announcer's kept turn to reach the model again",
        SETTLE_TIMEOUT,
        || turns_on(&log, HOLD_MARKER) > 1,
    );
    let settled = Instant::now();
    while settled.elapsed() < Duration::from_secs(3) {
        third.pump();
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        turns_on(&log, HOLD_MARKER),
        2,
        "the candidate retired nothing: the announcer's kept turn resumes once"
    );
    third.shutdown_and_reap();
}

/// A source's runner first fires at its declaration, within the schedule
/// host's own pickup of due occurrences.
const RUNNER_FIRE_TIMEOUT: Duration = Duration::from_secs(90);

/// A source declared with a runner gets a schedule that fires the host's
/// runnable (here an SDK one, `callback/schedule_fire`) with the source it
/// collects, without waiting a whole interval.
#[test]
fn a_source_runner_fires_the_hosts_runnable_with_its_source() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    let mut gateway = boot_with_runnables(
        "runner",
        state.path(),
        &host_config,
        None,
        vec![roster_spec()],
        "eager_materialize",
        0,
        &["inbox-collector"],
    );
    let declared = gateway.call(
        "meta/mob_announcements/sources/put",
        json!({
            "operation_id": "put-inbox",
            "source_id": "inbox",
            "identity": {
                "provider": "google.gmail",
                "principal": inbox_principal(),
                "scope": { "kind": "mailbox_label", "id": "INBOX" }
            },
            "connection": { "kind": "connect_setup", "id": "setup-1" },
            "observation": { "baseline": "delta", "deletions": "explicit" },
            "topics": [SOURCE_TOPIC],
            "audience": [{ "kind": "member", "member": member(IDENTITY) }],
            "runner": { "host_runnable": "inbox-collector", "every_seconds": 60 }
        }),
    );
    assert_eq!(
        declared["source"]["runner"],
        json!({ "host_runnable": "inbox-collector", "every_seconds": 60 })
    );
    // The schedule Meta keeps for the runner fires the host's runnable with
    // the source it collects.
    let start = Instant::now();
    while gateway.fires.is_empty() {
        assert!(
            start.elapsed() < RUNNER_FIRE_TIMEOUT,
            "the runner never fired\n{}",
            gateway.stderr_tail()
        );
        gateway.pump();
        thread::sleep(Duration::from_millis(200));
    }
    let fire = gateway.fires[0].clone();
    assert_eq!(fire["runnable"], json!("inbox-collector"), "{fire}");
    assert_eq!(
        fire["occurrence"]["payload"],
        json!({ "mob_id": MOB_ID, "source_id": "inbox" }),
        "{fire}"
    );
    gateway.shutdown_and_reap();
}

/// The collector's step that brings one item whose first turn the model
/// holds open.
fn held_item_step() -> Value {
    let mut step = invoice_step();
    step["operation_id"] = json!("schedule:collector:occurrence:2:v1");
    step["items"][0]["item_id"] = json!("msg-8");
    step["items"][0]["body"] = json!(format!("{HELD_ITEM_MARKER}: an invoice to check"));
    step
}

/// How many model requests carried the held item as their new input, and
/// how many of them under a redelivery notice.
fn held_item_turns(log: &Arc<Mutex<ModelLog>>) -> (usize, usize) {
    let log = log.lock().unwrap();
    let turns = log
        .requests
        .iter()
        .map(last_message_text)
        .filter(|text| text.contains(HELD_ITEM_MARKER))
        .collect::<Vec<_>>();
    let redelivered = turns
        .iter()
        .filter(|text| text.contains(REDELIVERY_NOTICE))
        .count();
    (turns.len(), redelivered)
}

/// The specialist's batches once the held item came again: the first, whose
/// turn ended unhandled, and the redelivery naming it.
fn the_redelivery(gateway: &mut Gateway, log: &Arc<Mutex<ModelLog>>) -> (Value, Value) {
    let start = Instant::now();
    while held_item_turns(log).1 == 0 {
        assert!(
            start.elapsed() < SETTLE_TIMEOUT,
            "the held item never came again with the notice: {:?}\n{}",
            deliveries(gateway),
            gateway.stderr_tail()
        );
        gateway.pump();
        thread::sleep(Duration::from_millis(100));
    }
    let batches = deliveries(gateway);
    assert_eq!(batches.len(), 2, "{batches:?}");
    let (first, again) = (batches[0].clone(), batches[1].clone());
    let body = again["body"].as_str().unwrap_or_default();
    assert!(
        body.contains(&format!(
            "{REDELIVERY_NOTICE} {}",
            first["id"].as_str().unwrap_or_default()
        )),
        "{body}"
    );
    assert!(body.contains(HELD_ITEM_MARKER), "{body}");
    (first, again)
}

/// The collector's step after the held item: one later item, whose turn's
/// request carries the specialist's transcript.
fn later_item_step() -> Value {
    let mut step = invoice_step();
    step["operation_id"] = json!("schedule:collector:occurrence:3:v1");
    step["expected_version"] = json!(2);
    step["next_cursor"] = json!("c3");
    step["items"][0]["item_id"] = json!("msg-9");
    step["items"][0]["body"] = json!(format!("{LATER_ITEM_MARKER}: a later invoice"));
    step
}

/// The specialist's one batch once what became of its turn is final,
/// checking at every read that there is never a second one.
fn the_one_settled_batch(gateway: &mut Gateway) -> Value {
    let start = Instant::now();
    loop {
        let all = deliveries(gateway);
        assert!(all.len() <= 1, "exactly one batch, never a second: {all:?}");
        if let Some(batch) = all.first()
            && batch["handling"]["state"]
                .as_str()
                .is_some_and(|state| state != "pending")
        {
            return batch.clone();
        }
        assert!(
            start.elapsed() < SETTLE_TIMEOUT,
            "the batch's handling never settled: {all:?}\n{}",
            gateway.stderr_tail()
        );
        gateway.pump();
        thread::sleep(Duration::from_millis(100));
    }
}

/// The texts of the request whose new input carries `marker`.
fn request_with(log: &Arc<Mutex<ModelLog>>, marker: &str) -> Vec<(String, String)> {
    let log = log.lock().unwrap();
    let requests = log
        .requests
        .iter()
        .filter(|request| last_message_text(request).contains(marker))
        .collect::<Vec<_>>();
    assert_eq!(requests.len(), 1, "one turn on {marker}");
    message_texts(requests[0])
}

/// A graceful shutdown no longer ends a durable member's turn: Meerkat 0.9.5
/// keeps its in-flight run for the member's next start. The held turn had
/// committed no round (its one model call never answered), so the restart
/// runs its kept input again, and the member handles the item once: its one
/// batch is handled, nothing is redelivered or held, no request carries a
/// notice, and the transcript holds the item once, answered once.
#[test]
fn a_turn_kept_across_a_shutdown_handles_its_items_once_after_restart() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    let mut first = boot_collecting("shutdown-1", state.path(), &host_config, None);
    declare_live_inbox(&mut first);
    first.call("meta/mob_announcements/sources/advance", held_item_step());
    wait_until("the held turn to reach the model", SETTLE_TIMEOUT, || {
        held_item_turns(&log).0 > 0
    });
    // The shutdown keeps the held turn for the next start.
    first.shutdown_and_reap();
    drop(first);
    assert_eq!(held_item_turns(&log), (1, 0));

    let mut second = boot_collecting("shutdown-2", state.path(), &host_config, None);
    wait_until("the kept turn to reach the model", SETTLE_TIMEOUT, || {
        held_item_turns(&log).0 > 1
    });
    let batch = the_one_settled_batch(&mut second);
    assert_eq!(
        batch["handling"]["state"],
        json!("handled"),
        "the kept turn completed: {batch}"
    );
    assert_eq!(batch["handling"]["redelivered"], json!(0), "{batch}");
    assert_eq!(batch["handling"]["held"], json!(0), "{batch}");
    let batch_id = batch["id"].as_str().unwrap_or_default().to_string();
    // The model got the batch as it was, without a notice: once in the
    // held turn and once in the kept turn after the restart.
    assert_eq!(held_item_turns(&log), (2, 0));
    let kept = log
        .lock()
        .unwrap()
        .requests
        .iter()
        .filter(|request| last_message_text(request).contains(HELD_ITEM_MARKER))
        .nth(1)
        .map(message_texts)
        .unwrap_or_default();
    let carrying = kept
        .iter()
        .filter(|(_, text)| text.contains(HELD_ITEM_MARKER))
        .collect::<Vec<_>>();
    assert_eq!(carrying.len(), 1, "{kept:?}");
    assert!(carrying[0].1.contains(&batch_id), "{kept:?}");

    // A later item's turn carries the transcript: the held item once, its
    // one answer, then the later batch, which does not carry it again.
    second.call("meta/mob_announcements/sources/advance", later_item_step());
    wait_until("the later turn to reach the model", SETTLE_TIMEOUT, || {
        log.lock()
            .unwrap()
            .requests
            .iter()
            .any(|request| last_message_text(request).contains(LATER_ITEM_MARKER))
    });
    let transcript = request_with(&log, LATER_ITEM_MARKER);
    let roles = transcript
        .iter()
        .map(|(role, _)| role.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        roles,
        ["system", "user", "assistant", "user"],
        "{transcript:?}"
    );
    assert!(transcript[1].1.contains(HELD_ITEM_MARKER), "{transcript:?}");
    assert!(transcript[1].1.contains(&batch_id), "{transcript:?}");
    assert_eq!(
        transcript[2].1, "noted the payment failures",
        "{transcript:?}"
    );
    assert!(
        transcript[3].1.contains(LATER_ITEM_MARKER),
        "{transcript:?}"
    );
    assert!(
        !transcript[3].1.contains(HELD_ITEM_MARKER),
        "{transcript:?}"
    );
    assert!(
        transcript
            .iter()
            .all(|(_, text)| !text.contains(REDELIVERY_NOTICE)),
        "{transcript:?}"
    );
    // Only the original batch ever carried the held item.
    let batches = deliveries(&mut second);
    assert_eq!(batches.len(), 2, "{batches:?}");
    let carrying = |marker: &str| {
        batches
            .iter()
            .filter(|batch| batch["body"].as_str().unwrap_or_default().contains(marker))
            .map(|batch| batch["id"].clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(carrying(HELD_ITEM_MARKER), [json!(batch_id)], "{batches:?}");
    assert_eq!(carrying(LATER_ITEM_MARKER).len(), 1, "{batches:?}");
    assert_eq!(held_item_turns(&log), (2, 0));
    second.shutdown_and_reap();
}

#[test]
fn a_member_respawned_mid_turn_gets_its_source_items_again_with_notice() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    let mut gateway = boot_collecting("respawn", state.path(), &host_config, None);
    declare_live_inbox(&mut gateway);
    gateway.call("meta/mob_announcements/sources/advance", held_item_step());
    wait_until("the held turn to reach the model", SETTLE_TIMEOUT, || {
        held_item_turns(&log).0 > 0
    });
    // The respawn retires the incarnation whose turn is held.
    gateway.call("meta/respawn", json!({ "identity": IDENTITY }));
    let (earlier, _) = the_redelivery(&mut gateway, &log);
    let observed = gateway.call(
        "meta/mob_announcements/deliveries/observe",
        json!({ "batch_id": earlier["id"] }),
    );
    assert_eq!(
        observed["handling"]["state"],
        json!("unhandled"),
        "{observed}"
    );
    gateway.shutdown_and_reap();
}

/// A source whose collections keep failing escalates: the host hears it as a
/// `meta/on_error` notification carrying the escalation and its event
/// cursor, and hears the same escalation id resolve once a collection
/// succeeds.
#[test]
fn an_escalation_reaches_the_host_as_meta_on_error_and_resolves_with_the_same_id() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let mut gateway = boot_collecting("escalation", state.path(), &host_config, None);
    declare_live_inbox(&mut gateway);
    for attempt in 1..=3 {
        gateway.call(
            "meta/mob_announcements/sources/record_failure",
            json!({
                "operation_id": format!("failure-{attempt}"),
                "source_id": "inbox",
                "expected_revision": 1,
                "expected_version": 1,
                "principal": inbox_principal(),
                "failure": { "class": "provider_unavailable" }
            }),
        );
    }
    let raised = gateway.wait_for_on_error("mob_announcement_escalated", 0, SETTLE_TIMEOUT);
    assert_eq!(
        raised["escalation"]["cause"],
        json!("failure_streak"),
        "{raised}"
    );
    assert_eq!(raised["event"], json!("raised"), "{raised}");
    assert_eq!(
        raised["escalation"]["subject"],
        json!({ "kind": "source", "mob_id": MOB_ID, "source_id": "inbox" }),
        "{raised}"
    );
    gateway.call(
        "meta/mob_announcements/sources/advance",
        json!({
            "operation_id": "recovered",
            "source_id": "inbox",
            "expected_revision": 1,
            "expected_version": 1,
            "principal": inbox_principal(),
            "next_cursor": "c2"
        }),
    );
    let resolved =
        gateway.wait_for_on_error("mob_announcement_escalation_resolved", 0, SETTLE_TIMEOUT);
    assert_eq!(
        resolved["escalation_id"], raised["escalation"]["escalation_id"],
        "{resolved}"
    );
    assert!(
        resolved["cursor"].as_u64() > raised["cursor"].as_u64(),
        "{raised} then {resolved}"
    );
    let read = gateway.call(
        "meta/mob_announcements/escalations/list",
        json!({ "after": raised["cursor"].as_u64().unwrap() - 1 }),
    );
    assert_eq!(read["events"].as_array().map(Vec::len), Some(2), "{read}");
    gateway.shutdown_and_reap();
}

/// An announcement carries no urgent notice. `meta/mob_announcements/announce`
/// with a `notice` parameter is refused as invalid params and announces
/// nothing: the same key and body sent without the parameter afterwards is
/// a first announcement, not a replay of one the refused call made.
#[test]
fn an_announcement_with_a_notice_parameter_is_refused_and_announces_nothing() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let mut gateway = boot("announce-notice", state.path(), &host_config, None);

    let plain = json!({
        "source_key": "urgent-announcement",
        "topics": [TOPIC],
        "body": "card declined during checkout"
    });
    let mut marked = plain.clone();
    marked["notice"] = json!("urgent");
    let refused = gateway.request("meta/mob_announcements/announce", marked, RPC_TIMEOUT);
    assert_eq!(
        refused["error"]["code"],
        json!(-32602),
        "an announcement that names a notice is refused as invalid params: {refused}"
    );
    assert!(
        refused.get("result").is_none(),
        "a refused announcement answers no result: {refused}"
    );

    let announced = gateway.call("meta/mob_announcements/announce", plain);
    assert_eq!(
        announced["replayed"],
        json!(false),
        "the refused call announced nothing under the key: {announced}"
    );
    gateway.shutdown_and_reap();
}

// ---------------------------------------------------------------------------
// The whole state directory across a candidate launch
// ---------------------------------------------------------------------------

/// What a state directory holds once its gateway has exited: every file
/// with its size and digest, and every row of every table of every SQLite
/// file in it.
struct DirectoryState {
    /// Each file by its path under the directory, with its size and digest.
    files: BTreeMap<String, String>,
    /// The rows of each table, by the SQLite file's path and the table.
    tables: BTreeMap<(String, String), Vec<String>>,
}

impl DirectoryState {
    /// Read `state`. The directory is copied first and the copy is what is
    /// opened, so that reading leaves no sidecar file in `state` itself.
    fn read(state: &Path) -> Self {
        let copy = tempfile::tempdir().expect("a directory for the copy");
        let mut files = BTreeMap::new();
        copy_tree(state, copy.path(), "", &mut files);
        let mut tables = BTreeMap::new();
        for path in files.keys() {
            let file = copy.path().join(path);
            if !is_sqlite_file(&file) {
                continue;
            }
            let connection = rusqlite::Connection::open(&file)
                .unwrap_or_else(|error| panic!("open the copy of {path}: {error}"));
            let version: i64 = connection
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap_or_else(|error| panic!("read the version of {path}: {error}"));
            let mut schema = vec![format!("user_version {version}")];
            let mut names = Vec::new();
            {
                let mut objects = connection
                    .prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
                    .unwrap_or_else(|error| panic!("read the schema of {path}: {error}"));
                let rows = objects
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    })
                    .unwrap_or_else(|error| panic!("read the schema of {path}: {error}"));
                for object in rows {
                    let (kind, name, sql) =
                        object.unwrap_or_else(|error| panic!("a schema row of {path}: {error}"));
                    schema.push(format!("{kind} {name}: {}", sql.unwrap_or_default()));
                    if kind == "table" {
                        names.push(name);
                    }
                }
            }
            tables.insert((path.clone(), "(schema)".to_string()), schema);
            for name in names {
                let rows = table_rows(&connection, &name);
                tables.insert((path.clone(), name), rows);
            }
        }
        Self { files, tables }
    }

    /// The rows of the metadata store that hold a member's tool record
    /// (the key `identity_tools/<identity>`), as they are dumped.
    fn tool_records(&self) -> Vec<String> {
        self.tables
            .get(&(
                "meta_metadata.sqlite3".to_string(),
                "meta_metadata".to_string(),
            ))
            .map(|rows| {
                rows.iter()
                    .filter(|row| row.contains("identity_tools/"))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    /// What differs between this state and `after`, in order.
    fn differences(&self, after: &Self) -> Vec<DirectoryDifference> {
        let mut found = Vec::new();
        let keys: std::collections::BTreeSet<&(String, String)> =
            self.tables.keys().chain(after.tables.keys()).collect();
        let mut files_with_row_changes = std::collections::BTreeSet::new();
        let none = Vec::new();
        for key in keys {
            let before_rows = self.tables.get(key).unwrap_or(&none);
            let after_rows = after.tables.get(key).unwrap_or(&none);
            let mut balance: BTreeMap<&String, i64> = BTreeMap::new();
            for row in before_rows {
                *balance.entry(row).or_default() -= 1;
            }
            for row in after_rows {
                *balance.entry(row).or_default() += 1;
            }
            for (row, count) in balance {
                let sign = match count.cmp(&0) {
                    std::cmp::Ordering::Less => "- row",
                    std::cmp::Ordering::Greater => "+ row",
                    std::cmp::Ordering::Equal => continue,
                };
                files_with_row_changes.insert(key.0.clone());
                for _ in 0..count.unsigned_abs() {
                    found.push(DirectoryDifference {
                        path: key.0.clone(),
                        table: key.1.clone(),
                        change: format!("{sign}: {row}"),
                    });
                }
            }
        }
        let paths: std::collections::BTreeSet<&String> =
            self.files.keys().chain(after.files.keys()).collect();
        for path in paths {
            let change = match (self.files.get(path), after.files.get(path)) {
                (None, Some(now)) => format!("+ file: {now}"),
                (Some(was), None) => format!("- file: {was}"),
                (Some(was), Some(now)) if was != now => {
                    // The bytes of a SQLite file whose rows changed are
                    // said by its rows.
                    if files_with_row_changes.contains(path) {
                        continue;
                    }
                    format!("~ file: {was} -> {now}")
                }
                _ => continue,
            };
            found.push(DirectoryDifference {
                path: path.clone(),
                table: String::new(),
                change,
            });
        }
        found.sort();
        found
    }
}

/// One thing that differs in a state directory after a launch.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct DirectoryDifference {
    /// The file, by its path under the state directory.
    path: String,
    /// The table of a row that differs; empty when the file itself differs.
    table: String,
    /// `+` what is new, `-` what is gone, `~` a file whose bytes changed.
    change: String,
}

impl std::fmt::Display for DirectoryDifference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let change: String = self.change.chars().take(360).collect();
        if self.table.is_empty() {
            write!(f, "{}: {change}", self.path)
        } else {
            write!(f, "{} [{}]: {change}", self.path, self.table)
        }
    }
}

/// Copy the tree under `from` into `to`, noting each file under its path
/// with its size and SHA-256.
fn copy_tree(from: &Path, to: &Path, under: &str, files: &mut BTreeMap<String, String>) {
    use sha2::{Digest, Sha256};

    let mut entries: Vec<_> = std::fs::read_dir(from)
        .unwrap_or_else(|error| panic!("list {}: {error}", from.display()))
        .map(|entry| entry.expect("a directory entry"))
        .collect();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = if under.is_empty() {
            name.clone()
        } else {
            format!("{under}/{name}")
        };
        let kind = entry.file_type().expect("the kind of a directory entry");
        if kind.is_dir() {
            let target = to.join(&name);
            std::fs::create_dir(&target).expect("make a directory of the copy");
            copy_tree(&entry.path(), &target, &path, files);
        } else if kind.is_file() {
            let bytes =
                std::fs::read(entry.path()).unwrap_or_else(|error| panic!("read {path}: {error}"));
            let digest = hex_of(Sha256::digest(&bytes).as_slice());
            std::fs::write(to.join(&name), &bytes).expect("write a file of the copy");
            files.insert(path, format!("{} bytes, sha256 {digest}", bytes.len()));
        } else {
            files.insert(path, "neither a file nor a directory".to_string());
        }
    }
}

/// Whether `file` starts as a SQLite database does.
fn is_sqlite_file(file: &Path) -> bool {
    std::fs::read(file).is_ok_and(|bytes| bytes.starts_with(b"SQLite format 3\0"))
}

/// Every row of `table`, each as one line: its row id where the table has
/// one, then its columns.
fn table_rows(connection: &rusqlite::Connection, table: &str) -> Vec<String> {
    let quoted = table.replace('"', "\"\"");
    let read = |sql: String| -> Result<Vec<String>, rusqlite::Error> {
        let mut statement = connection.prepare(&sql)?;
        let columns = statement.column_count();
        let rows = statement.query_map([], |row| {
            let mut line = String::new();
            for index in 0..columns {
                if index > 0 {
                    line.push_str(" | ");
                }
                line.push_str(&cell_text(row.get_ref(index)?));
            }
            Ok(line)
        })?;
        rows.collect()
    };
    read(format!("SELECT rowid, * FROM \"{quoted}\" ORDER BY rowid"))
        .or_else(|_| read(format!("SELECT * FROM \"{quoted}\"")))
        .unwrap_or_else(|error| vec![format!("unreadable: {error}")])
}

/// One column of a row, as text.
fn cell_text(value: rusqlite::types::ValueRef<'_>) -> String {
    use rusqlite::types::ValueRef;
    match value {
        ValueRef::Null => "NULL".to_string(),
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => number.to_string(),
        ValueRef::Text(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        ValueRef::Blob(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) => format!("blob {text}"),
            Err(_) => format!("blob x{}", hex_of(bytes)),
        },
    }
}

/// Bytes as lowercase hex.
fn hex_of(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// A write of a candidate launch to its state directory that is stated and
/// accepted, with the reason. A path or a table may hold `*` for any run of
/// characters.
struct DocumentedCandidateWrite {
    path: &'static str,
    table: &'static str,
    reason: &'static str,
}

impl DocumentedCandidateWrite {
    fn covers(&self, difference: &DirectoryDifference) -> bool {
        wildcard_match(self.path, &difference.path) && wildcard_match(self.table, &difference.table)
    }
}

/// Whether `text` is `pattern`, where each `*` of the pattern stands for
/// any run of characters.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(first) = parts.next() else {
        return text.is_empty();
    };
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// The writes of a candidate launch to the state directory it shares with
/// the authoritative launch. The list only shrinks: an entry that covers
/// nothing the row finds fails the row, and so does a difference no entry
/// covers.
const DOCUMENTED_CANDIDATE_WRITES: &[DocumentedCandidateWrite] = &[
    DocumentedCandidateWrite {
        path: "*-shm",
        table: "",
        reason: "the shared-memory sidecar of a SQLite file in WAL mode: every connection that \
                 opens the file makes or rewrites it, a reader's too, the last connection to \
                 close the file removes it, and it holds no row",
    },
    DocumentedCandidateWrite {
        path: "*-wal",
        table: "",
        reason: "the write-ahead sidecar of a SQLite file in WAL mode: opening the file makes \
                 it, the last connection to close the file removes it, and a row it holds \
                 shows as a row of its table",
    },
];

/// The member the roster drops, as the mob journals its retirement.
struct JournaledRetirement {
    cursor: i64,
    member: String,
    session: String,
}

/// The retirement of a member the mob store under `state` journals with
/// the session it released.
fn journaled_retirement(state: &Path) -> JournaledRetirement {
    let connection = rusqlite::Connection::open_with_flags(
        state.join("event_log.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the mob store read-only");
    let mut statement = connection
        .prepare("SELECT cursor, CAST(event_json AS TEXT) FROM mob_events ORDER BY cursor")
        .expect("prepare the journal read");
    let rows: Vec<(i64, String)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("read the journal")
        .collect::<Result<_, _>>()
        .expect("decode the journal");
    for (cursor, event) in rows {
        let event: Value = serde_json::from_str(&event).expect("a journal row is JSON");
        let kind = &event["event"]["kind"];
        let name: String = kind["type"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .filter(|letter| *letter != '_')
            .collect::<String>()
            .to_ascii_lowercase();
        if name != "memberretirementstarted" {
            continue;
        }
        if let (Some(member), Some(session)) =
            (kind["agent_identity"].as_str(), kind["session_id"].as_str())
        {
            return JournaledRetirement {
                cursor,
                member: member.to_string(),
                session: session.to_string(),
            };
        }
    }
    panic!("the mob store journals no member retirement with a session");
}

/// The file an earlier release kept one member's memory in, for the realm
/// `default`: the memory store imports it when it opens the realm.
const MARKDOWN_MEMORY_FILE: &str = "agent-memory/default/agent%3Aspecialist.md";

/// What the authoritative launch left for its next start, written into the
/// stores as that launch would have left it: one of the two pending
/// approvals past its deadline, the mob event cursor before the journaled
/// retirement with the retired member's idle-retire opt-in still stored, a
/// memory file of an earlier release not yet imported, a staged memory
/// batch older than the store keeps one, and an identity intent row in the
/// mob store that Core cannot read.
fn leave_work_for_the_next_start(state: &Path) -> String {
    let retirement = journaled_retirement(state);
    let metadata = rusqlite::Connection::open(state.join("meta_metadata.sqlite3"))
        .expect("open the metadata store");
    // Exercise the logical document across both SQLite representations.
    use meerkat_meta::runtime::{PersistentMetadataStore, SqliteMetadataStore};
    let store =
        SqliteMetadataStore::open(state.join("meta_metadata.sqlite3")).expect("open the realm");
    let stored = futures::executor::block_on(store.realm_document("gating/state"))
        .expect("read the approval document")
        .expect("the launch left its gating state");
    let mut gating: Value = serde_json::from_str(&stored).expect("the gating state is JSON");
    // Model the previous release, where this deadline lived only on
    // the pending row. V3 binds the deadline into the chain, too. The
    // read-only candidate must not migrate or expire this legacy document.
    gating["version"] = json!(2);
    gating
        .as_object_mut()
        .expect("a document")
        .remove("protocol");
    let pending = gating["pending"]
        .as_array_mut()
        .expect("the gating state lists its pending approvals");
    assert_eq!(pending.len(), 2, "two approvals are pending: {stored}");
    pending[0]["created_at_ms"] = json!(1_000);
    pending[0]["deadline_at_ms"] = json!(2_000);
    let overdue = pending[0]["pending_id"]
        .as_str()
        .expect("a pending approval has an id")
        .to_string();
    futures::executor::block_on(
        store.set_realm_document("gating/state", Some(&gating.to_string())),
    )
    .expect("store the legacy approval document");
    drop(store);
    metadata
        .execute(
            "INSERT OR REPLACE INTO meta_metadata (mob_id, key, value) \
             VALUES (?1, 'subscription_cursor', ?2)",
            [MOB_ID.to_string(), (retirement.cursor - 1).to_string()],
        )
        .expect("store the event cursor");
    metadata
        .execute(
            "INSERT OR REPLACE INTO meta_metadata (mob_id, key, value) VALUES (?1, ?2, ?3)",
            [
                MOB_ID.to_string(),
                format!("member_idle_retire/{}", retirement.member),
                json!({
                    "session_id": retirement.session,
                    "policy": { "seconds": 3_600 },
                    "recorded_at": "2026-01-01T00:00:00Z"
                })
                .to_string(),
            ],
        )
        .expect("store the idle-retire opt-in");
    drop(metadata);

    let markdown = state.join(MARKDOWN_MEMORY_FILE);
    std::fs::create_dir_all(markdown.parent().expect("the realm's directory"))
        .expect("make the realm's directory");
    std::fs::write(
        &markdown,
        "# Meta Agent Memory\n\n## A fact kept in a file\n\
         <!-- mobkit-agent-memory {\"memory_id\":\"kept-in-a-file\",\"tags\":[],\
         \"created_at_ms\":1,\"updated_at_ms\":1} -->\n\
         The refunds desk closes at five.\n\
         <!-- /mobkit-agent-memory -->\n",
    )
    .expect("write the memory file");
    let memory = rusqlite::Connection::open(state.join("agent-memory/default.sqlite3"))
        .expect("open the realm's memory store");
    memory
        .execute(
            "INSERT INTO stage (token, batch, created_at_ms) VALUES ('aged-stage-row', '{}', 1)",
            [],
        )
        .expect("store an aged staged batch");

    // An identity intent row Core cannot read, as a mob store written by a
    // later release, or damaged in place, holds one. Core's actor records
    // for such a row that it cannot repair it. A candidate's actor
    // reconciles no identity intent, so it records nothing: a row it added
    // to the mob store's identity tables would show in the comparison of
    // the whole directory.
    let mob =
        rusqlite::Connection::open(state.join("event_log.sqlite3")).expect("open the mob store");
    mob.execute(
        "INSERT INTO mob_identity_intents (mob_id, agent_identity, record_json) \
         VALUES (?1, 'agent:unreadable-intent', X'6e6f74206a736f6e')",
        [MOB_ID],
    )
    .expect("store an identity intent row that is not JSON");
    drop(mob);
    overdue
}

/// A candidate launch changes the state directory it shares with the
/// authoritative launch only in the ways [`DOCUMENTED_CANDIDATE_WRITES`]
/// states. The directory is one the authoritative launch left with work in
/// it: a member whose turn it kept open with an input queued behind it, a
/// member its roster dropped, two pending approvals of which one is past
/// its deadline, mob events it was not shown and the idle-retire opt-in of
/// the member they retire, Console frames of the members' turns, a memory
/// record, a memory file of an earlier release, an aged staged batch, an
/// identity intent row Core cannot read, and the tool record of a member
/// built with the tool of the host's agent customizer.
/// The candidate is started by the gateway's own launch, answers its reads
/// (a recall of the kept memory record and the manifest of a realm no
/// launch wrote among them) and is stopped. Every file of the directory and
/// every row of every
/// table of every SQLite file in it is compared before and after. The
/// candidate calls no tool of a host module, and it asks the customizer for
/// one build, of the member Core restored live, and writes no tool record.
#[test]
fn a_candidate_launch_changes_the_state_directory_only_as_documented() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    // Every launch has the host's router and delivery modules, which log
    // each request they answer, and the host's own agent customizer, which
    // gives every member it is asked to build one tool.
    let calls = config_dir.path().join("module-calls.log");
    let params = |candidate: bool| {
        let mut params = init_params(state.path(), &host_config, "eager_materialize", 0);
        params["runtime_options"]["agent_memory"] = json!(true);
        params["modules"] = routing_modules(&calls);
        params["has_agent_customizer"] = json!(true);
        if candidate {
            params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
        }
        params
    };

    // Launch 1, authoritative: the recorder runs a turn, so its session is
    // born.
    let mut first = boot_with_params(
        "whole-directory-1",
        None,
        vec![roster_spec(), recorder_roster_spec()],
        params(false),
    );
    first.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    first.call(
        "meta/send",
        json!({ "identity": RECORDER, "content": format!("{RECORDER_MARKER}: say ok") }),
    );
    wait_until(
        "the recorder's turn to reach the model",
        SETTLE_TIMEOUT,
        || turns_on(&log, RECORDER_MARKER) > 0,
    );
    first.shutdown_and_reap();
    let builds_of_the_first = first.customizer_builds;
    drop(first);

    // Launch 2, authoritative, with a roster that no longer lists the
    // recorder: it retires that member. It keeps a memory record, raises
    // two approvals, holds the specialist's turn open and queues an input
    // behind it.
    let mut second = boot_with_params(
        "whole-directory-2",
        None,
        vec![roster_spec()],
        params(false),
    );
    second.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    second.call(
        "meta/agent_memory/remember",
        json!({
            "identity": IDENTITY,
            "title": "Refund desk hours",
            "body": "The refunds desk answers until six."
        }),
    );
    for action in ["deploy", "rollback"] {
        let evaluated = second.call(
            "meta/gating/evaluate",
            json!({
                "action": action,
                "actor_id": "ops",
                "risk_tier": "r3",
                "approval_timeout_ms": 604_800_000_u64
            }),
        );
        assert!(
            evaluated["pending_id"].is_string(),
            "an R3 action waits for approval: {evaluated}"
        );
    }
    second.call(
        "meta/send",
        json!({ "identity": IDENTITY, "content": format!("{HOLD_MARKER}: reconcile the refunds") }),
    );
    wait_until("the held turn to reach the model", SETTLE_TIMEOUT, || {
        log.lock().unwrap().held
    });
    second.call(
        "meta/send",
        json!({ "identity": IDENTITY, "content": format!("{QUEUED_BEHIND_MARKER}: then summarize") }),
    );
    second.shutdown_and_reap();
    let builds_of_the_second = second.customizer_builds;
    drop(second);
    assert!(
        builds_of_the_first > 0 && builds_of_the_second > 0,
        "each authoritative launch asks the host's customizer for its members' builds: \
         {builds_of_the_first} and {builds_of_the_second}"
    );
    let overdue = leave_work_for_the_next_start(state.path());

    let before = DirectoryState::read(state.path());
    let asked_before_the_candidate = std::fs::read_to_string(&calls).unwrap_or_default();
    // The tool record of a member is written anew at every build of the
    // member, with a revision one higher and the time of the write. The
    // authoritative launches built the specialist with the customizer's
    // tool, so its record is there and names the tool.
    let tool_records_before = before.tool_records();
    println!("ROW: tool records before the candidate launch: {tool_records_before:?}");
    assert!(
        tool_records_before
            .iter()
            .any(|row| row.contains(IDENTITY) && row.contains(CUSTOMIZER_TOOL)),
        "the authoritative launches recorded the specialist's tools, the customizer's among \
         them: {tool_records_before:?}"
    );

    // Launch 3, a candidate over that directory: it answers its reads and
    // is stopped.
    let mut candidate =
        boot_with_params("whole-directory-3", None, vec![roster_spec()], params(true));
    candidate.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    let pending = candidate.call("meta/gating/pending", json!({}));
    assert!(
        pending.to_string().contains(&overdue),
        "the candidate shows the approval past its deadline as the store holds it: {pending}"
    );
    let mut reads = candidate_served_reads();
    reads.push((
        "meta/agent_memory/manifest",
        json!({ "identity": IDENTITY }),
    ));
    for (method, params) in reads {
        let served = candidate.request(method, params, RPC_TIMEOUT);
        assert!(
            served["error"]["code"] != json!(-32047),
            "a candidate still answers {method}: {served}"
        );
    }
    // A realm no launch ever wrote: its manifest is answered, and the read
    // makes no file (the directory is compared below).
    let never_written = candidate.call(
        "meta/agent_memory/manifest",
        json!({ "identity": IDENTITY, "realm": "never-written" }),
    );
    println!("ROW: the manifest of a realm no launch wrote: {never_written}");
    // A recall answers the record the authoritative launch kept, and counts
    // nothing on it: the realm's rows are compared below.
    let recalled = candidate.call(
        "meta/agent_memory/recall",
        json!({ "identity": IDENTITY, "selection": "always" }),
    );
    assert!(
        recalled.to_string().contains("Refund desk hours"),
        "a candidate's recall answers the record the realm holds: {recalled}"
    );
    // What the candidate left to the authoritative launch in that realm is
    // counted by kind in the realm's census line: the aged staged batch and
    // the memory file its open left, and the recall's usage mark.
    candidate.wait_for_stderr("usage_marks=1", SETTLE_TIMEOUT);
    assert!(
        candidate.stderr_has_line(&[
            "candidate launch census",
            "staged_batches=1",
            "memory_files=1",
            "usage_marks=1",
        ]),
        "the realm's census line counts what the candidate left, by kind\n{}",
        candidate.stderr_tail()
    );
    assert_candidate_runs_nothing(&mut candidate, &log);
    candidate.shutdown_and_reap();
    let builds_of_the_candidate = candidate.customizer_builds;
    println!(
        "ROW: member builds the candidate launch asked the host's customizer for: \
         {builds_of_the_candidate}"
    );
    drop(candidate);

    // What the candidate asked of the host's module programs, which log
    // every request they answer: it called none of their tools.
    let asked = std::fs::read_to_string(&calls).unwrap_or_default();
    let asked_by_the_candidate: Vec<&str> = asked
        .strip_prefix(asked_before_the_candidate.as_str())
        .unwrap_or(asked.as_str())
        .lines()
        .collect();
    println!("ROW: what the candidate launch asked of the modules: {asked_by_the_candidate:?}");
    assert!(
        asked_by_the_candidate
            .iter()
            .all(|line| !line.contains(":call:")),
        "a candidate launch called a tool of a host module: {asked_by_the_candidate:?}"
    );

    let after = DirectoryState::read(state.path());
    let tool_records_after = after.tool_records();
    println!("ROW: tool records after the candidate launch: {tool_records_after:?}");
    let differences = before.differences(&after);
    let mut undocumented = Vec::new();
    for difference in &differences {
        match DOCUMENTED_CANDIDATE_WRITES
            .iter()
            .find(|entry| entry.covers(difference))
        {
            Some(entry) => println!("DOCUMENTED ({}): {difference}", entry.reason),
            None => {
                println!("NOT DOCUMENTED: {difference}");
                undocumented.push(difference.to_string());
            }
        }
    }
    let unused: Vec<String> = DOCUMENTED_CANDIDATE_WRITES
        .iter()
        .filter(|entry| {
            !differences
                .iter()
                .any(|difference| entry.covers(difference))
        })
        .map(|entry| format!("{} [{}]: {}", entry.path, entry.table, entry.reason))
        .collect();
    assert!(
        undocumented.is_empty(),
        "a candidate launch changed its state directory in {} ways no entry of the documented \
         list covers:\n{}",
        undocumented.len(),
        undocumented.join("\n")
    );
    assert!(
        unused.is_empty(),
        "the documented list holds entries for writes the candidate no longer makes; remove \
         them:\n{}",
        unused.join("\n")
    );
    // No tool record is written: every one is as it was, its revision and
    // its time included. The candidate's customizer gave the member it was
    // asked to build another tool than the authoritative launches' did, so
    // a record the candidate wrote would name that tool and no longer name
    // theirs.
    assert_eq!(
        tool_records_before, tool_records_after,
        "a candidate launch wrote a member's tool record"
    );
    assert!(
        tool_records_after
            .iter()
            .all(|row| !row.contains(CANDIDATE_CUSTOMIZER_TOOL)),
        "a tool record names the tool of the candidate's customizer: {tool_records_after:?}"
    );
    // Core holds the one member that owes work (the specialist's held turn
    // and the input behind it) for its unpublished customizer tools, with
    // its run starts held. A candidate publishes that member's customizer
    // tools once, in its own process: one build asked of the host's
    // customizer, for a member that runs nothing here. No session of the
    // member is live in a candidate, and nothing of the build reaches the
    // directory.
    assert_eq!(
        builds_of_the_candidate, 1,
        "a candidate launch asks the host's customizer for the build of the one member Core \
         holds for its unpublished tools, once"
    );
}

// ---------------------------------------------------------------------------
// A candidate launch over the first start of a published release
// ---------------------------------------------------------------------------

/// The state directory the published 0.9.21 gateway left after its first
/// start, as a gzip tar (the README beside it says what made it and what it
/// holds).
const PUBLISHED_FIRST_START_ARCHIVE: &str =
    "tests/fixtures/released_0_9_21_first_start/state.tar.gz";

/// The archive's digest: the row runs over these bytes and no others.
const PUBLISHED_FIRST_START_SHA256: &str =
    "03c62d10820ba2ebd239d4651b09c7175d9cca2adb2bda20a744603de7ba3a49";

/// The mob the published gateway was started with, which the directory's
/// mob store holds. A launch over the directory supplies this definition.
const PUBLISHED_FIRST_START_MOB: &str = r#"
[mob]
id = "first-start-fixture"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
"#;

/// The one member of that mob.
const PUBLISHED_FIRST_START_MEMBER: &str = "agent:worker";

/// That mob's id, as [`PUBLISHED_FIRST_START_MOB`] names it.
const PUBLISHED_FIRST_START_MOB_ID: &str = "first-start-fixture";

/// A candidate launch of this build over the state directory a published
/// release wrote makes no store, steps none and changes no row. The
/// directory is the release's own and not this build's, so it shows what a
/// directory this build wrote cannot: a schema step this build would apply
/// to a store of the release, and the stores the release's start never
/// made. The candidate has the agent memory store and mob announcements
/// enabled, which the release's start had off, and the directory holds no
/// gateway signing key (a repository keeps none); a launch that speaks for
/// its composition would make the memory directory, the announcement
/// database and the key.
#[test]
fn a_candidate_launch_over_a_published_first_start_makes_no_store_and_changes_no_row() {
    use sha2::{Digest, Sha256};

    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join(PUBLISHED_FIRST_START_ARCHIVE);
    let packed = std::fs::read(&archive)
        .unwrap_or_else(|error| panic!("read {}: {error}", archive.display()));
    assert_eq!(
        hex_of(Sha256::digest(&packed).as_slice()),
        PUBLISHED_FIRST_START_SHA256,
        "the archive is the one its README describes"
    );
    let unpacked = tempfile::tempdir().expect("a directory for the fixture");
    tar::Archive::new(flate2::read::GzDecoder::new(packed.as_slice()))
        .unpack(unpacked.path())
        .expect("unpack the fixture");
    let state = unpacked.path().join("state");
    // The candidate is told a host config of its own, which is empty: the
    // release's start had none, and the offline test client needs none.
    let config_dir = tempfile::tempdir().expect("config dir");
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, "").expect("write host config");

    let before = DirectoryState::read(&state);
    for store in [
        "continuity.sqlite3",
        "event_log.sqlite3",
        "meta_console.sqlite3",
        "meta_metadata.sqlite3",
        "runtime.sqlite",
        "schedule.sqlite",
        "workgraph.sqlite3",
    ] {
        assert!(
            before
                .tables
                .contains_key(&(store.to_string(), "(schema)".to_string())),
            "the published first start left the store {store}: {:?}",
            before.files.keys().collect::<Vec<_>>()
        );
    }

    let mut candidate = boot_with_params(
        "published-first-start-candidate",
        None,
        vec![json!({
            "identity": PUBLISHED_FIRST_START_MEMBER,
            "profile": "worker",
            "addressability": "addressable",
            "display_name": null,
            "labels": {},
            "context": null,
            "additional_instructions": []
        })],
        json!({
            "persistent_state": state,
            "mob_config": PUBLISHED_FIRST_START_MOB,
            "has_roster_provider": true,
            "runtime_options": {
                "meerkat_config_path": host_config,
                "demo_llm": true,
                "agent_memory": true,
                "identity_bootstrap_mode": { "mode": "eager_materialize" },
                "mob_composition": { "authority": "candidate" },
                "mob_announcements": {
                    "enabled": true,
                    "batch": {
                        "max_count": 256,
                        "max_bytes": 1_048_576,
                        "max_delay_ms": 0,
                        "min_wake_interval_ms": 0
                    }
                }
            }
        }),
    );
    candidate.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    for (method, params) in [
        ("meta/capabilities", json!({})),
        (
            "meta/status_identity",
            json!({ "identity": PUBLISHED_FIRST_START_MEMBER }),
        ),
        ("meta/gating/pending", json!({})),
        (
            "meta/agent_memory/manifest",
            json!({ "identity": PUBLISHED_FIRST_START_MEMBER }),
        ),
        (
            "meta/agent_memory/recall",
            json!({ "identity": PUBLISHED_FIRST_START_MEMBER, "selection": "always" }),
        ),
        (
            "meta/mob_announcements/deliveries/list",
            json!({
                "member": {
                    "mob_id": PUBLISHED_FIRST_START_MOB_ID,
                    "identity": PUBLISHED_FIRST_START_MEMBER
                }
            }),
        ),
    ] {
        let served = candidate.request(method, params, RPC_TIMEOUT);
        assert!(
            served.get("error").is_none(),
            "a candidate over the published directory answers {method}: {served}"
        );
    }
    candidate.shutdown_and_reap();

    // Three stores of the directory still hold pages in their `-wal` file
    // after the release's clean stop (continuity, the Console log and the
    // metadata store), and a candidate launch of this build leaves those
    // files as they are. Were a launch to close its last connection to one
    // of them, SQLite would copy the pages into the store's file and remove
    // the log: the checkpoint the configuration reference describes for a
    // candidate (the file's bytes change, its rows and schema do not). The
    // list below does not cover it, so a difference of that kind here is
    // that checkpoint and not a new write.
    let after = DirectoryState::read(&state);
    let differences = before.differences(&after);
    let mut undocumented = Vec::new();
    for difference in &differences {
        match DOCUMENTED_CANDIDATE_WRITES
            .iter()
            .find(|entry| entry.covers(difference))
        {
            Some(entry) => println!("DOCUMENTED ({}): {difference}", entry.reason),
            None => {
                println!("NOT DOCUMENTED: {difference}");
                undocumented.push(difference.to_string());
            }
        }
    }
    assert!(
        undocumented.is_empty(),
        "a candidate launch changed the state directory a published release wrote in {} ways \
         no entry of the documented list covers:\n{}",
        undocumented.len(),
        undocumented.join("\n")
    );
    // Said by itself, though the comparison holds it: the schema of every
    // store and its version are among the rows compared, and no file is
    // there that was not.
    let made: Vec<&String> = after
        .files
        .keys()
        .filter(|path| !before.files.contains_key(*path))
        .collect();
    assert!(made.is_empty(), "a candidate launch made files: {made:?}");
    // The launch says what it left undone for each store it did not make.
    for said in [
        "holds no mob announcement store and none is made",
        "holds no gateway signing key and none is minted",
    ] {
        assert!(
            candidate.stderr_has_line(&["candidate launch census", said]),
            "the candidate's census says: {said}\n{}",
            candidate.stderr_tail()
        );
    }
}

// ---------------------------------------------------------------------------
// What a candidate launch sends to nobody
// ---------------------------------------------------------------------------

/// The file of a gateway's pairings with runtime hosts, in its state
/// directory.
const HOST_PAIRING_FILE: &str = "runtime-host-pairings.json";

/// The endpoint of a paired runtime host: it counts the connections it is
/// offered and answers none of them.
struct CountingHost {
    address: String,
    connections: Arc<std::sync::atomic::AtomicUsize>,
}

impl CountingHost {
    fn start() -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        let address = format!(
            "tcp://{}",
            listener.local_addr().expect("the listener's address")
        );
        let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&connections);
        thread::spawn(move || {
            for connection in listener.incoming() {
                if connection.is_ok() {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            }
        });
        Self {
            address,
            connections,
        }
    }

    fn connections(&self) -> usize {
        self.connections.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Write the pairing file of `state` as a gateway paired with one runtime
/// host at `host`'s endpoint leaves it. Returns the file's bytes.
fn pair_with(state: &Path, host: &CountingHost) -> Vec<u8> {
    let mut hosts = serde_json::Map::new();
    hosts.insert(
        meerkat_meta::GatewayPeerKeys::ephemeral().pubkey_b64(),
        json!({
            "endpoint": host.address,
            "host_label": "paired-host",
            "paired_at_unix_secs": 1,
            "pairing_generation": 1
        }),
    );
    let bytes =
        serde_json::to_vec_pretty(&json!({ "hosts": hosts })).expect("encode the pairing file");
    std::fs::write(state.join(HOST_PAIRING_FILE), &bytes).expect("write the pairing file");
    bytes
}

/// The `meta/init` params of a candidate launch over `state`.
fn candidate_params(state: &Path, host_config: &Path) -> Value {
    let mut params = init_params(state, host_config, "eager_materialize", 0);
    params["runtime_options"]["mob_composition"] = json!({ "authority": "candidate" });
    params
}

/// A candidate launch contacts no runtime host its gateway is paired with,
/// and leaves the pairing file as it found it. The state directory holds
/// the gateway's signing key and a pairing with one host, whose endpoint
/// counts the connections it is offered. A candidate over it is watched
/// for ten seconds and stopped: the host was offered no connection and the
/// pairing file holds the bytes it held. The authoritative launch that
/// follows probes the host, as every launch did.
#[test]
fn a_candidate_launch_probes_no_paired_runtime_host() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    // Launch 1, authoritative: the directory gets its stores and the
    // gateway's signing key.
    let mut first = boot("paired-host-1", state.path(), &host_config, None);
    first.shutdown_and_reap();
    drop(first);
    let host = CountingHost::start();
    let pairings = pair_with(state.path(), &host);

    // Launch 2, a candidate.
    let mut candidate = boot_with_params(
        "paired-host-2",
        None,
        vec![roster_spec()],
        candidate_params(state.path(), &host_config),
    );
    candidate.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    assert_candidate_runs_nothing(&mut candidate, &log);
    let offered_by_the_candidate = host.connections();
    candidate.shutdown_and_reap();
    drop(candidate);
    let left = std::fs::read(state.path().join(HOST_PAIRING_FILE)).expect("read the pairing file");

    // Launch 3, authoritative: it probes the host it is paired with.
    let mut third = boot("paired-host-3", state.path(), &host_config, None);
    wait_until(
        "the authoritative launch to probe its paired host",
        SETTLE_TIMEOUT,
        || {
            third.pump();
            host.connections() > offered_by_the_candidate
        },
    );
    third.shutdown_and_reap();

    assert_eq!(
        offered_by_the_candidate, 0,
        "a candidate launch connected to a runtime host its gateway is paired with"
    );
    assert_eq!(
        String::from_utf8_lossy(&left),
        String::from_utf8_lossy(&pairings),
        "a candidate launch rewrote the pairing file"
    );
}

/// A candidate launch mints no signing key for its gateway. The state
/// directory is one the authoritative launch left, with its key file taken
/// away. A candidate over it starts, answers a read, and is stopped: the
/// directory still holds no key. The authoritative launch that follows
/// mints one, as every launch did.
#[test]
fn a_candidate_launch_mints_no_gateway_signing_key() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let key = state.path().join(meerkat_meta::GATEWAY_PEER_KEY_FILE);

    // Launch 1, authoritative: the directory gets its stores and a key.
    let mut first = boot("no-key-1", state.path(), &host_config, None);
    first.shutdown_and_reap();
    drop(first);
    assert!(key.exists(), "the authoritative launch mints the key");
    std::fs::remove_file(&key).expect("take the key file away");

    // Launch 2, a candidate over the directory without a key.
    let mut candidate = boot_with_params(
        "no-key-2",
        None,
        vec![roster_spec()],
        candidate_params(state.path(), &host_config),
    );
    let status = candidate.request(
        "meta/status_identity",
        json!({ "identity": IDENTITY }),
        RPC_TIMEOUT,
    );
    let minted_while_it_ran = key.exists();
    candidate.shutdown_and_reap();
    drop(candidate);
    let left_by_the_candidate = key.exists();

    // Launch 3, authoritative: it mints the key.
    let mut third = boot("no-key-3", state.path(), &host_config, None);
    let minted_by_the_authoritative_launch = key.exists();
    third.shutdown_and_reap();

    assert!(
        status.get("error").is_none(),
        "a candidate without a signing key still answers its reads: {status}"
    );
    assert!(
        !minted_while_it_ran && !left_by_the_candidate,
        "a candidate launch minted the gateway's signing key"
    );
    assert!(
        minted_by_the_authoritative_launch,
        "the authoritative launch mints the gateway's signing key"
    );
}

/// The router and delivery modules of a gateway: the module fixture, which
/// appends one line to `calls` for every tool call it answers.
fn routing_modules(calls: &Path) -> Value {
    let module = |id: &str| {
        json!({
            "id": id,
            "command": env!("CARGO_BIN_EXE_mcp_fixture"),
            "args": ["--module", id],
            "boundary": "mcp",
            "env": { "META_PHASE_C_LOG_PATH": calls }
        })
    };
    json!([module("router"), module("delivery")])
}

/// How many calls the router module answered, by the lines it appended to
/// `calls`.
fn router_calls(calls: &Path) -> usize {
    std::fs::read_to_string(calls)
        .unwrap_or_default()
        .lines()
        .filter(|line| line.starts_with("router:call:"))
        .count()
}

/// A candidate launch resolves no route: `meta/routing/resolve` runs the
/// host's router module, so a candidate refuses it typed and calls no
/// module for it. The authoritative launch resolves the same request with
/// one call to its router.
#[test]
fn a_candidate_launch_resolves_no_route_and_calls_no_router_module() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");
    let calls = config_dir.path().join("module-calls.log");
    let resolve = json!({ "recipient": "ops@example.test", "channel": "notification" });

    // Launch 1, authoritative: its router answers the resolution.
    let mut params = init_params(state.path(), &host_config, "eager_materialize", 0);
    params["modules"] = routing_modules(&calls);
    let mut first = boot_with_params("resolve-1", None, vec![roster_spec()], params);
    let resolved = first.request("meta/routing/resolve", resolve.clone(), RPC_TIMEOUT);
    let called_by_the_authoritative_launch = router_calls(&calls);
    first.shutdown_and_reap();
    drop(first);
    assert!(
        resolved.get("error").is_none(),
        "the authoritative launch resolves the route: {resolved}"
    );
    assert_eq!(
        called_by_the_authoritative_launch, 1,
        "the authoritative launch's resolution is one call to its router module"
    );

    // Launch 2, a candidate with the same modules.
    let mut params = candidate_params(state.path(), &host_config);
    params["modules"] = routing_modules(&calls);
    let mut candidate = boot_with_params("resolve-2", None, vec![roster_spec()], params);
    let refused = candidate.request("meta/routing/resolve", resolve, RPC_TIMEOUT);
    let called_after_the_candidate = router_calls(&calls);
    candidate.shutdown_and_reap();

    assert_eq!(
        (
            refused["error"]["code"].clone(),
            refused["error"]["data"]["kind"].clone()
        ),
        (json!(-32047), json!("candidate_launch")),
        "a candidate refuses meta/routing/resolve: {refused}"
    );
    assert_eq!(
        called_after_the_candidate, called_by_the_authoritative_launch,
        "a candidate launch called the router module"
    );
}

/// A candidate launch commits nothing to the Console log, from its start
/// to its stop. The Console's store takes any commit another connection
/// makes to the log's file as a change of the whole log (SQLite's
/// `data_version`, which moves on a commit that changes no row too), and a
/// change makes a reader of the log start over. So this row does not
/// compare rows: it holds a connection of its own on the log and reads that
/// number before the candidate starts, each second while the candidate
/// idles through three periods of the Console's session history pass, and
/// after the candidate has stopped.
#[test]
fn a_candidate_launch_commits_nothing_to_the_console_log() {
    let state = tempfile::tempdir().expect("state dir");
    let config_dir = tempfile::tempdir().expect("config dir");
    let log = Arc::new(Mutex::new(ModelLog::default()));
    let base_url = start_model(Arc::clone(&log));
    let host_config = config_dir.path().join("config.toml");
    std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

    // Launch 1, authoritative: a member's turn, so the log holds frames.
    let mut first = boot("console-commits-1", state.path(), &host_config, None);
    first.call(
        "meta/send",
        json!({ "identity": IDENTITY, "content": format!("{RECORDER_MARKER}: say ok") }),
    );
    wait_until(
        "the member's turn to reach the model",
        SETTLE_TIMEOUT,
        || turns_on(&log, RECORDER_MARKER) > 0,
    );
    first.shutdown_and_reap();
    drop(first);

    let console = rusqlite::Connection::open_with_flags(
        state.path().join("meta_console.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("open the Console log read-only");
    let data_version = || -> i64 {
        console
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .expect("read the log's data version")
    };
    let frames: i64 = console
        .query_row("SELECT COUNT(*) FROM console_frames", [], |row| row.get(0))
        .expect("count the frames");
    assert!(
        frames > 0,
        "the authoritative launch left frames in the Console log"
    );
    let before = data_version();

    // Launch 2, a candidate: started, idle for sixteen seconds, stopped.
    let mut candidate = boot_with_params(
        "console-commits-2",
        None,
        vec![roster_spec()],
        candidate_params(state.path(), &host_config),
    );
    candidate.call(
        "meta/wait_identity_bootstrap",
        json!({ "timeout_ms": 60_000 }),
    );
    let mut read = vec![data_version()];
    let idle = Instant::now();
    while idle.elapsed() < Duration::from_secs(16) {
        candidate.pump();
        thread::sleep(Duration::from_secs(1));
        read.push(data_version());
    }
    candidate.shutdown_and_reap();
    drop(candidate);
    read.push(data_version());

    println!(
        "ROW: the Console log's data version was {before} before the candidate; from its start \
         to after its stop it read {read:?}"
    );
    assert!(
        read.iter().all(|version| *version == before),
        "a candidate launch committed to the Console log: its data version was {before} before \
         the launch and read {read:?} from the launch's start to after its stop"
    );
}
