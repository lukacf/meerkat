//! A mob behind the shipped stdio gateway answers where it stands.
//!
//! Each row is the `rpc_gateway --persistent` binary as a process over a
//! state directory of its own, driven over real stdio as an SDK drives it.
//! The model is a loopback chat-completions server run by this test (a
//! self-hosted server that needs no key): a user message holding
//! `CALL <tool> <json>` makes it call that tool, a user message that starts
//! with the held-turn marker waits at the row's gate before it is answered,
//! everything else is answered "ok", and every request is recorded, so what
//! an agent's tool call was answered is read from the agent's next request.
//!
//! A caller of the gateway is told a mob's standing in two ways, and each
//! has its row on the gateway's own composition. An operator asks
//! `meta/mobs/standing` for a mob of the host. An agent with mob scope over
//! a mob asks its own `mob_list_members` with `include_standing: true`.
//! Both answers are Meerkat's own standing of the mob.

#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use meerkat_contracts::{
    MobStandingResult, WireMobStanding, WireMobStandingComposed, WireMobStandingCounts,
    WireMobStandingReason, WireMobUnknownCause,
};
use serde_json::{Value, json};

#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

const MOB_ID: &str = "gateway-mob-standing-process";
/// The mob the foreman creates with its own tool.
const CHILD: &str = "gateway-mob-standing-process-child";
const MODEL: &str = "gateway-mob-standing-test";
/// A member whose profile holds the mob tools.
const FOREMAN: &str = "foreman";
/// A member whose profile does not.
const CLERK: &str = "clerk";
/// The member the foreman seats in its mob while it is quiet.
const QUIET_WORKER: &str = "quiet-worker";
/// The member the foreman seats with a first message the model holds.
const HELD_WORKER: &str = "held-worker";
/// A user message that starts with this is answered only once the row
/// opened the gate.
const HELD_TURN: &str = "HOLD-THIS-TURN-FOR-THE-STANDING-ROW";
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

const INIT_TIMEOUT: Duration = Duration::from_mins(3);
const RPC_TIMEOUT: Duration = Duration::from_mins(2);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_mins(3);
const EXIT_TIMEOUT: Duration = Duration::from_mins(1);
/// Bounds a failure only; a passing row never waits for it.
const SETTLE_BOUND: Duration = Duration::from_mins(3);

fn mob_config() -> String {
    format!(
        r#"
[mob]
id = "{MOB_ID}"

[profiles.clerk]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.clerk.tools]
comms = true

[profiles.foreman]
model = "{MODEL}"
provider = "self_hosted"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.foreman.tools]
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

/// The host configuration: the loopback model for the gateway's realms and
/// for the realm of the mob the foreman creates.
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
display_name = "Gateway mob standing test model"
family = "{MODEL}"
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{MOB_ID}")));
    config.push_str(&realm_binding(&format!("mob.{CHILD}")));
    config
}

// ---------------------------------------------------------------------------
// Loopback model
// ---------------------------------------------------------------------------

/// What the model shares with the row: every request, and the gate of the
/// held turns (how many entered, and whether they may end).
struct Model {
    requests: Mutex<Vec<Value>>,
    entered: tokio::sync::watch::Sender<usize>,
    open: tokio::sync::watch::Sender<bool>,
}

impl Model {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::default(),
            entered: tokio::sync::watch::Sender::new(0),
            open: tokio::sync::watch::Sender::new(false),
        })
    }

    fn open_gate(&self) {
        self.open.send_replace(true);
    }

    /// Wait, from the row's own thread, until `count` held turns entered.
    fn wait_entered(&self, count: usize, context: &dyn Fn() -> String) {
        let start = Instant::now();
        while *self.entered.borrow() < count {
            assert!(
                start.elapsed() < SETTLE_BOUND,
                "the held turn never reached the model\n{}",
                context()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Opens the gate when the row unwinds, so a failed assertion does not
/// leave the model holding a request.
struct OpenOnDrop(Arc<Model>);

impl Drop for OpenOnDrop {
    fn drop(&mut self) {
        self.0.open_gate();
    }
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

/// The text of the last message of `request` when a user wrote it.
fn last_user_text(request: &Value) -> Option<String> {
    let last = request["messages"].as_array()?.last()?;
    (last["role"].as_str() == Some("user")).then(|| message_text(last))
}

/// The tool call the last message of `request` asks for: a user message
/// with a line `CALL <tool> <json arguments>`.
fn scripted_call(request: &Value) -> Option<(String, String)> {
    let text = last_user_text(request)?;
    let rest = &text[text.find("CALL ")? + "CALL ".len()..];
    let (name, arguments) = rest.split_once(' ')?;
    let arguments: Value = serde_json::Deserializer::from_str(arguments)
        .into_iter::<Value>()
        .next()?
        .ok()?;
    Some((name.to_string(), arguments.to_string()))
}

async fn chat_completions(
    axum::extract::State(model): axum::extract::State<Arc<Model>>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    let call = scripted_call(&request);
    // A held turn is a request whose last message is the user's and starts
    // with the marker. A request that only quotes the marker (the foreman's
    // own call that hands it to a member) is not held.
    let held =
        last_user_text(&request).is_some_and(|text| text.trim_start().starts_with(HELD_TURN));
    let number = {
        let mut requests = model.requests.lock().unwrap();
        requests.push(request);
        requests.len()
    };
    if held {
        model.entered.send_modify(|entered| *entered += 1);
        let mut open = model.open.subscribe();
        let _ = open.wait_for(|open| *open).await;
    }
    let usage = json!({ "prompt_tokens": 1, "completion_tokens": 1 });
    let chunks = match call {
        Some((name, arguments)) => vec![
            json!({ "choices": [{ "delta": { "tool_calls": [{
                "index": 0,
                "id": format!("call_{number}"),
                "type": "function",
                "function": { "name": name, "arguments": arguments }
            }] } }] }),
            json!({ "choices": [{ "finish_reason": "tool_calls" }], "usage": usage }),
        ],
        None => vec![
            json!({ "choices": [{ "delta": { "content": "ok" } }] }),
            json!({ "choices": [{ "finish_reason": "stop" }], "usage": usage }),
        ],
    };
    let mut payload = String::new();
    for chunk in chunks {
        payload.push_str(&format!("data: {chunk}\n\n"));
    }
    payload.push_str("data: [DONE]\n\n");
    ([("content-type", "text/event-stream")], payload)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

fn start_model(model: Arc<Model>) -> String {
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
    model: Arc<Model>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

impl Gateway {
    /// The stdio gateway over a fresh state directory, its host
    /// configuration the loopback model's, with two members: `clerk`, whose
    /// profile switches on comms, and `foreman`, whose profile also switches
    /// on the mob tools. The process holds no provider key and a state root
    /// of its own.
    fn boot(label: &str, model: Arc<Model>) -> Self {
        let state = tempfile::tempdir().expect("state dir");
        let config_dir = tempfile::tempdir().expect("config dir");
        let base_url = start_model(Arc::clone(&model));
        let host_config = config_dir.path().join("config.toml");
        std::fs::write(&host_config, host_config_text(&base_url)).expect("write host config");

        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .current_dir(config_dir.path())
            .env_remove("RUST_LOG")
            // A state root of the row's own: the default one is shared by
            // every gateway process of the user.
            .env("XDG_STATE_HOME", config_dir.path().join("xdg-state"))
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
        let mut gateway = Self {
            label: label.to_string(),
            child,
            stdin: Some(stdin),
            lines: rx,
            stderr,
            next_id: 0,
            model,
            _dirs: (state, config_dir),
        };
        let response = gateway.request(
            "meta/init",
            json!({
                "persistent_state": gateway._dirs.0.path(),
                "mob_config": mob_config(),
                "has_roster_provider": true,
                "runtime_options": {
                    "meerkat_config_path": host_config,
                    "identity_bootstrap_mode": { "mode": "eager_materialize" }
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

    fn send(&mut self, value: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(stdin, "{}", serde_json::to_string(value).expect("encode"))
            .expect("write request");
        stdin.flush().expect("flush request");
    }

    fn stderr_tail(&self) -> String {
        stderr_tail_of(&self.label, &self.stderr)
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
                let member = |identity: &str| {
                    json!({
                        "identity": identity,
                        "profile": identity,
                        "addressability": "addressable",
                        "display_name": null,
                        "labels": {},
                        "context": null,
                        "additional_instructions": []
                    })
                };
                self.send(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": [member(CLERK), member(FOREMAN)]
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

    /// One turn of the member `identity` on `content`, to its end: what
    /// the member's tool call of that turn was answered, read from the
    /// request the member's model got next.
    fn turn_of(&mut self, identity: &str, content: &str) -> String {
        let before = self.model.requests.lock().unwrap().len();
        let sent = self.call(
            "meta/send",
            json!({ "identity": identity, "content": content, "track_turn": true }),
        );
        let ticket = sent["turn"]["ticket"]
            .as_str()
            .unwrap_or_else(|| panic!("[{}] the send tracks its turn: {sent}", self.label))
            .to_string();
        let waited = self.call(
            "meta/wait_for_turn",
            json!({ "identity": identity, "ticket": ticket, "timeout_ms": 90_000 }),
        );
        assert_eq!(
            waited["state"],
            "completed",
            "[{}] the member's turn ends: {waited}\n{}",
            self.label,
            self.stderr_tail()
        );
        let requests = self.model.requests.lock().unwrap();
        requests[before..]
            .iter()
            .filter_map(|request| request["messages"].as_array()?.last())
            .filter(|last| last["role"].as_str() == Some("tool"))
            .map(message_text)
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The foreman's own tool call `tool` with `arguments`, answered as
    /// JSON. A refusal is not JSON of the shape the row reads and fails the
    /// read that follows with the answer's text.
    fn foreman_calls(&mut self, tool: &str, arguments: &Value) -> Value {
        let answer = self.turn_of(FOREMAN, &format!("CALL {tool} {arguments}"));
        serde_json::from_str(&answer).unwrap_or_else(|error| {
            panic!(
                "[{}] the foreman's {tool} answers JSON ({error}): {answer:?}\n{}",
                self.label,
                self.stderr_tail()
            )
        })
    }

    /// The standing of [`CHILD`] as the foreman reads it with its own
    /// `mob_list_members` and `include_standing: true`, with the members
    /// the same result lists.
    fn standing_by_the_foremans_tool(&mut self) -> (Standing, Vec<String>) {
        let listed = self.foreman_calls(
            "mob_list_members",
            &json!({ "mob_id": CHILD, "include_standing": true }),
        );
        let standing: Standing =
            serde_json::from_value(listed["standing"].clone()).unwrap_or_else(|error| {
                panic!(
                    "[{}] the result carries the mob's standing ({error}): {listed}\n{}",
                    self.label,
                    self.stderr_tail()
                )
            });
        let mut members: Vec<String> = listed["members"]
            .as_array()
            .unwrap_or_else(|| panic!("[{}] the result lists members: {listed}", self.label))
            .iter()
            .map(|member| {
                member["agent_identity"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect();
        members.sort();
        (standing, members)
    }

    /// The standing of `mob_id` as an operator reads it:
    /// `meta/mobs/standing`, read into the type Meerkat's own answer has.
    fn standing_by_the_operators_method(&mut self, mob_id: &str) -> MobStandingResult {
        let answered = self.call("meta/mobs/standing", json!({ "mob_id": mob_id }));
        serde_json::from_value(answered.clone()).unwrap_or_else(|error| {
            panic!(
                "[{}] meta/mobs/standing answers Meerkat's standing ({error}): {answered}\n{}",
                self.label,
                self.stderr_tail()
            )
        })
    }

    /// [`Self::standing_by_the_operators_method`], asked until `done` says
    /// so. An `unknown` on the way is a correct answer only with its cause.
    fn operators_standing_until(
        &mut self,
        mob_id: &str,
        when: &str,
        done: impl Fn(&MobStandingResult) -> bool,
    ) -> MobStandingResult {
        let start = Instant::now();
        let mut last: Option<MobStandingResult> = None;
        loop {
            let answered = self.standing_by_the_operators_method(mob_id);
            if answered.standing == WireMobStanding::Unknown {
                assert!(
                    !answered.causes.is_empty(),
                    "{when}: an unknown standing names its cause: {answered:?}"
                );
            }
            if done(&answered) {
                return answered;
            }
            if last.as_ref() != Some(&answered) {
                eprintln!("ROW {when}: on the way: {answered:?}");
            }
            assert!(
                start.elapsed() < SETTLE_BOUND,
                "[{}] {when}: the method never read it so; last answer: {answered:?}\n{}",
                self.label,
                self.stderr_tail()
            );
            last = Some(answered);
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// [`Self::standing_by_the_foremans_tool`], asked in one turn after
    /// another until it says `idle`. An `unknown` on the way is a correct
    /// answer only with its cause.
    fn idle_standing_by_the_foremans_tool(&mut self, when: &str) -> (Standing, Vec<String>) {
        let start = Instant::now();
        loop {
            let answered = self.standing_by_the_foremans_tool();
            if answered.0.standing == WireMobStanding::Idle {
                return answered;
            }
            answered.0.assert_no_unknown_without_a_cause(when);
            eprintln!("ROW {when}: on the way to idle: {:?}", answered.0);
            assert!(
                start.elapsed() < SETTLE_BOUND,
                "[{}] {when}: the tool never read the mob idle; last answer: {:?}\n{}",
                self.label,
                answered.0,
                self.stderr_tail()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn stderr_tail_of(label: &str, stderr: &Mutex<Vec<String>>) -> String {
    let Ok(sink) = stderr.lock() else {
        return "[stderr unavailable]".to_string();
    };
    let start = sink.len().saturating_sub(60);
    format!(
        "--- [{label}] gateway stderr (last {} lines) ---\n{}",
        sink.len() - start,
        sink[start..].join("\n")
    )
}

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One standing, in the wire's typed words: the `standing` member of a
/// `mob_list_members` result.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
struct Standing {
    standing: WireMobStanding,
    #[serde(default)]
    reason: Option<WireMobStandingReason>,
    #[serde(default)]
    causes: Vec<WireMobUnknownCause>,
    #[serde(default)]
    counts: Option<WireMobStandingCounts>,
}

const ZERO_COUNTS: WireMobStandingCounts = WireMobStandingCounts {
    roster_transitions: 0,
    runs: 0,
    parked_admission: 0,
    foreground_owners: 0,
};

impl Standing {
    fn assert_idle(&self, when: &str) {
        assert_eq!(self.standing, WireMobStanding::Idle, "{when}: {self:?}");
        assert_eq!(self.reason, None, "{when}: {self:?}");
        assert!(
            self.causes.is_empty(),
            "{when}: idle names no cause: {self:?}"
        );
        assert_eq!(self.counts, Some(ZERO_COUNTS), "{when}: {self:?}");
    }

    fn assert_no_unknown_without_a_cause(&self, when: &str) {
        if self.standing == WireMobStanding::Unknown {
            assert!(
                !self.causes.is_empty(),
                "{when}: an unknown standing names its cause: {self:?}"
            );
        }
    }
}

/// On the shipped stdio gateway an agent of the launch's mob creates a mob
/// with its own tool and seats a member in it. Asked with its own
/// `mob_list_members` and `include_standing: true`:
///
/// - the quiet mob with its member reads `idle`: no reason, no cause, the
///   four counts at zero, and the same result lists the member;
/// - while a second member's first turn is held open by the model, the same
///   call reads `busy`, with a run counted and no cause;
/// - after that turn ended it reads `idle` again, and lists both members.
///
/// The gateway then shuts down whole.
#[test]
fn an_agent_on_the_stdio_gateway_reads_its_mob_idle_and_busy_while_a_member_turn_is_held() {
    let started = Instant::now();
    let model = Model::new();
    let _open_on_unwind = OpenOnDrop(Arc::clone(&model));
    let mut gateway = Gateway::boot("standing", Arc::clone(&model));
    eprintln!(
        "ROW the stdio gateway answered init after {:?}",
        started.elapsed()
    );

    let created = gateway.foreman_calls(
        "mob_create",
        &json!({ "definition": {
            "id": CHILD,
            "profiles": { "worker": {
                "model": MODEL,
                "provider": "self_hosted",
                "runtime_mode": "turn_driven",
                "tools": { "comms": true }
            } }
        } }),
    );
    eprintln!("ROW the foreman's mob_create on the stdio gateway: {created}");
    let seated = gateway.foreman_calls(
        "mob_spawn_member",
        &json!({ "mob_id": CHILD, "profile": "worker", "member_id": QUIET_WORKER }),
    );
    eprintln!("ROW the foreman's mob_spawn_member on the stdio gateway: {seated}");

    let (at_rest, members) = gateway.idle_standing_by_the_foremans_tool("at rest");
    eprintln!("ROW the stdio gateway, the agent's mob at rest: {at_rest:?}, members {members:?}");
    at_rest.assert_idle("at rest");
    assert_eq!(members, vec![QUIET_WORKER.to_owned()]);

    // A second member whose first message the model holds: its turn is
    // open while the foreman asks.
    let held_seat = gateway.foreman_calls(
        "mob_spawn_member",
        &json!({
            "mob_id": CHILD,
            "profile": "worker",
            "member_id": HELD_WORKER,
            "initial_message": format!("{HELD_TURN} and then say ok"),
        }),
    );
    eprintln!("ROW the foreman seats a member with a held first turn: {held_seat}");
    let stderr = Arc::clone(&gateway.stderr);
    model.wait_entered(1, &|| stderr_tail_of("standing", &stderr));
    eprintln!(
        "ROW the held turn reached the model after {:?}",
        started.elapsed()
    );
    let (held, _) = gateway.standing_by_the_foremans_tool();
    eprintln!("ROW the stdio gateway, a member's turn held: {held:?}");
    assert_eq!(held.standing, WireMobStanding::Busy, "{held:?}");
    assert!(held.causes.is_empty(), "busy names no cause: {held:?}");
    assert!(
        held.counts.is_some_and(|counts| counts.runs > 0),
        "the held turn is a counted run: {held:?}"
    );

    model.open_gate();
    let (after_turn, members) = gateway.idle_standing_by_the_foremans_tool("after the turn ended");
    eprintln!("ROW the stdio gateway, after the turn ended: {after_turn:?}, members {members:?}");
    after_turn.assert_idle("after the turn ended");
    assert_eq!(
        members,
        vec![HELD_WORKER.to_owned(), QUIET_WORKER.to_owned()]
    );

    gateway.shutdown_and_reap();
    eprintln!(
        "ROW the stdio gateway shut down whole after {:?}",
        started.elapsed()
    );
}

/// The mob the foreman creates, with [`QUIET_WORKER`] seated in it.
fn foreman_creates_its_mob(gateway: &mut Gateway) {
    gateway.foreman_calls(
        "mob_create",
        &json!({ "definition": {
            "id": CHILD,
            "profiles": { "worker": {
                "model": MODEL,
                "provider": "self_hosted",
                "runtime_mode": "turn_driven",
                "tools": { "comms": true }
            } }
        } }),
    );
    gateway.foreman_calls(
        "mob_spawn_member",
        &json!({ "mob_id": CHILD, "profile": "worker", "member_id": QUIET_WORKER }),
    );
}

/// The standing of `mob_id` with nothing in flight and nothing unread.
fn idle(mob_id: &str) -> MobStandingResult {
    MobStandingResult {
        mob_id: mob_id.to_string(),
        standing: WireMobStanding::Idle,
        reason: None,
        causes: Vec::new(),
        counts: Some(ZERO_COUNTS),
        composed: None,
    }
}

/// The answer the gateway's host reads for a mob whose agent owns a mob
/// with members, when it could read both: the composed word, no cause, the
/// mob's own counts at zero, and the mark with what the mob said by itself.
fn composed(mob_id: &str, word: WireMobStanding) -> MobStandingResult {
    MobStandingResult {
        mob_id: mob_id.to_string(),
        standing: word,
        reason: None,
        causes: Vec::new(),
        counts: Some(ZERO_COUNTS),
        composed: Some(WireMobStandingComposed {
            own_standing: WireMobStanding::Unknown,
            own_causes: vec![WireMobUnknownCause::OwnedMobMembersUnread],
        }),
    }
}

/// An operator of the shipped stdio gateway asks `meta/mobs/standing`, the
/// gateway's method for the read, and is answered Meerkat's own standing of
/// the mob:
///
/// - the gateway lists the method and names the feature `mob_standing`;
/// - the quiet launch mob with its two members reads `idle`: no reason, no
///   cause, the four counts at zero, and no mark;
/// - the mob an agent created reads `idle` with its quiet member, `busy`
///   with a run counted while a member's turn is held open by the model,
///   and `idle` again after it;
/// - composed over that mob: while its agent owns the mob with members,
///   the launch mob reads `idle` with the mark `composed` while both are
///   quiet, `busy` with the mark and its own counts at zero while the turn
///   is held in the agent's mob, and `idle` with the mark again after it;
///   once the agent destroyed the mob it reads `idle` with no mark;
/// - an id the host does not have, and a request that names no mob, are
///   refused as on `meta/mobs/get`; Core's own method name `mob/standing`
///   is not a method of the gateway.
///
/// The gateway then shuts down whole.
#[test]
fn an_operator_on_the_stdio_gateway_reads_a_mob_idle_busy_and_composed_over_its_agents_mob() {
    let model = Model::new();
    let _open_on_unwind = OpenOnDrop(Arc::clone(&model));
    let mut gateway = Gateway::boot("operator", Arc::clone(&model));

    let capabilities = gateway.call("meta/capabilities", json!({}));
    let names = |member: &str| -> Vec<String> {
        capabilities[member]
            .as_array()
            .map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    };
    assert!(
        names("methods")
            .iter()
            .any(|method| method == "meta/mobs/standing"),
        "the gateway lists the method: {capabilities}"
    );
    assert_eq!(
        names("feature_capabilities")
            .iter()
            .filter(|name| name.as_str() == "mob_standing")
            .count(),
        1,
        "and names the feature, once: {capabilities}"
    );

    let is_idle = |stood: &MobStandingResult| stood.standing == WireMobStanding::Idle;
    let launch = gateway.operators_standing_until(MOB_ID, "the launch mob at rest", is_idle);
    eprintln!("ROW the operator's read of the launch mob at rest: {launch:?}");
    assert_eq!(launch, idle(MOB_ID));

    foreman_creates_its_mob(&mut gateway);
    let at_rest = gateway.operators_standing_until(CHILD, "the agent's mob at rest", is_idle);
    eprintln!("ROW the operator's read of the agent's mob at rest: {at_rest:?}");
    assert_eq!(at_rest, idle(CHILD));

    // The launch mob, whose agent now owns a mob with a member: the host
    // reads both mobs and composes the answer. The foreman's own turn has
    // ended by the time the answer is the composed idle.
    let is_composed_idle =
        |stood: &MobStandingResult| *stood == composed(MOB_ID, WireMobStanding::Idle);
    let owning = gateway.operators_standing_until(
        MOB_ID,
        "the launch mob while its agent owns a quiet mob with a member",
        is_composed_idle,
    );
    eprintln!("ROW the operator's read of the launch mob whose agent owns a quiet mob: {owning:?}");

    // A member's first turn, held open by the model.
    gateway.foreman_calls(
        "mob_spawn_member",
        &json!({
            "mob_id": CHILD,
            "profile": "worker",
            "member_id": HELD_WORKER,
            "initial_message": format!("{HELD_TURN} and then say ok"),
        }),
    );
    let stderr = Arc::clone(&gateway.stderr);
    model.wait_entered(1, &|| stderr_tail_of("operator", &stderr));
    let held = gateway.standing_by_the_operators_method(CHILD);
    eprintln!("ROW the operator's read of the agent's mob, a member's turn held: {held:?}");
    assert_eq!(held.standing, WireMobStanding::Busy, "{held:?}");
    assert_eq!(held.reason, None, "{held:?}");
    assert!(held.causes.is_empty(), "busy names no cause: {held:?}");
    assert!(
        held.counts.is_some_and(|counts| counts.runs > 0),
        "the held turn is a counted run: {held:?}"
    );
    assert_eq!(held.composed, None, "the agent's mob answers by itself");
    let above = gateway.operators_standing_until(
        MOB_ID,
        "the launch mob while a turn is held in the mob its agent owns",
        |stood| *stood == composed(MOB_ID, WireMobStanding::Busy),
    );
    eprintln!("ROW the operator's read of the launch mob, a turn held below: {above:?}");

    model.open_gate();
    let after_turn = gateway.operators_standing_until(CHILD, "after the turn ended", is_idle);
    eprintln!("ROW the operator's read of the agent's mob after the turn ended: {after_turn:?}");
    assert_eq!(after_turn, idle(CHILD));
    let quiet_again = gateway.operators_standing_until(
        MOB_ID,
        "the launch mob after the turn below ended",
        is_composed_idle,
    );
    eprintln!("ROW the operator's read of the launch mob after the turn below: {quiet_again:?}");

    // What the method refuses: an id the host does not have, by that id and
    // never as an absent mob's standing, and a request that names no mob.
    let nobody = "gateway-mob-standing-process-nobody";
    let refused = gateway.request(
        "meta/mobs/standing",
        json!({ "mob_id": nobody }),
        RPC_TIMEOUT,
    );
    eprintln!("ROW the operator's read of an id the host does not have: {refused}");
    assert_eq!(
        refused["error"]["code"].as_i64(),
        Some(INVALID_PARAMS),
        "{refused}"
    );
    assert_eq!(
        refused["error"]["data"]["kind"],
        json!("foreign_mob_target"),
        "{refused}"
    );
    assert_eq!(
        refused["error"]["data"]["requested_mob_id"],
        json!(nobody),
        "{refused}"
    );
    let unnamed = gateway.request("meta/mobs/standing", json!({}), RPC_TIMEOUT);
    assert_eq!(
        unnamed["error"]["code"].as_i64(),
        Some(INVALID_PARAMS),
        "a request without a mob never means the launch mob: {unnamed}"
    );
    let cores = gateway.request("mob/standing", json!({ "mob_id": CHILD }), RPC_TIMEOUT);
    assert_eq!(
        cores["error"]["code"].as_i64(),
        Some(METHOD_NOT_FOUND),
        "Core's method name is not the gateway's: {cores}"
    );

    // Once the agent destroyed its mob the launch mob is told idle by
    // itself again: no mark.
    let destroyed = gateway.foreman_calls("mob_destroy", &json!({ "mob_id": CHILD }));
    eprintln!("ROW the foreman's mob_destroy on the stdio gateway: {destroyed}");
    let finished = gateway.operators_standing_until(
        MOB_ID,
        "the launch mob after its agent destroyed its mob",
        |stood| *stood == idle(MOB_ID),
    );
    eprintln!("ROW the operator's read of the launch mob after the destroy: {finished:?}");

    gateway.shutdown_and_reap();
}
