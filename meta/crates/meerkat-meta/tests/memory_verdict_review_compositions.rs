//! Which launches give an agent's `memory` tool the two actions over the
//! usage audit's verdicts (`verdicts`, `keep`), read from the tool each
//! built agent's model is offered.
//!
//! Only a memory steward's usage audit queues a verdict on a record, so a
//! launch offers the two actions where it runs a steward and nowhere else.
//! Each launch here is booted with its steward on and with it off, an agent
//! of it takes one turn, and the row reads the `memory` tool of that turn's
//! model request:
//!
//! - the stdio gateway (`rpc_gateway --persistent`, the executable this
//!   package builds) with a loopback chat-completions model that keeps every
//!   request it is sent: an agent of the launch mob, and an agent of a mob
//!   the host creates beside it (`meta/mobs/create`, `meta/identity/create`);
//! - the library builder with a roster: a roster agent, and a Console side
//!   chat forked from it (`meta/fork_member`);
//! - the library builder without a roster: a spawned member, a Console side
//!   chat forked from it, and a member the host declares private to a person.
//!
//! With the steward on, the tool lists `verdicts` and `keep` among its
//! actions, takes their two arguments and says what they do. With it off the
//! tool is the one the last release shipped: its description and its input
//! schema have the sha256 digests that release's tool had. A Console side
//! chat and a member private to a person are offered the released tool also
//! where the launch's other agents are offered the two actions.
//!
//! No provider is called: the gateway's agents run on the loopback model
//! and no provider key reaches the gateway, the builder's agents run on a
//! model double, and a steward that is on dreams at its cadence, hours after
//! a launch.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::pin::Pin;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use meerkat_client::{LlmClient, LlmError, LlmEvent, LlmRequest};
use meerkat_core::Message;
use meerkat_core::types::StopReason;
use meerkat_meta::identity_first::{
    AgentAddressability, AgentIdentity, DurableAgentSpec, MutableRosterProvider,
};
use meerkat_meta::memory::steward::StewardConfig;
use meerkat_meta::memory_wiring::MemoryEnginesConfig;
use meerkat_meta::{
    AgentMemoryConfig, AuthPolicy, BigQueryNaming, ConsolePolicy, RuntimeDecisionInputs,
    RuntimeOpsPolicy, TrustedOidcRuntimeConfig, UnifiedRuntime, UnifiedRuntimeBuilder,
    build_runtime_decision_state,
};
use meerkat_mob::{MobDefinition, ProfileName, SpawnMemberSpec};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

#[path = "support/gateway_shutdown.rs"]
mod gateway_shutdown;

/// The one definition of the normalized-provider-accounting contract every
/// Meta LLM double must satisfy.
#[path = "support/llm_usage.rs"]
mod llm_usage;

const MEMORY_TOOL: &str = "memory";

/// sha256 of the description the `memory` tool had at the last release.
const RELEASED_DESCRIPTION_SHA256: &str =
    "ae0e82a99e4a9fc60cee11ae276f8b8d08d3c9f6f05769acf26e0a01d9639ff1";

/// sha256 of the input schema the `memory` tool had at the last release, in
/// canonical JSON ([`canonical`]).
const RELEASED_SCHEMA_SHA256: &str =
    "1b9ef06b09245cbe920c508fb2e5835f82b7095c27654adb7459fcd28b451c48";

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in &digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// `value` as JSON with every object's keys sorted and no white space.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(members) => {
            let mut keys: Vec<&String> = members.keys().collect();
            keys.sort();
            let members: Vec<String> = keys
                .into_iter()
                .map(|key| {
                    format!(
                        "{}:{}",
                        Value::String(key.clone()),
                        canonical(&members[key.as_str()])
                    )
                })
                .collect();
            format!("{{{}}}", members.join(","))
        }
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        scalar => scalar.to_string(),
    }
}

/// The `memory` tool one model request offered.
#[derive(Clone, Debug)]
struct OfferedMemoryTool {
    description: String,
    schema: Value,
}

impl OfferedMemoryTool {
    /// The actions the tool's schema lists.
    fn actions(&self) -> Value {
        self.schema["properties"]["action"]["enum"].clone()
    }

    /// The tool is the one the last release shipped, with the one argument
    /// every `memory` tool has gained since: `review_by`, a string. Without
    /// that argument the input schema is the released one, digest for
    /// digest.
    fn assert_is_the_released_tool(&self, whose: &str) {
        assert_eq!(
            self.actions(),
            json!(["remember", "update", "forget", "recall", "propose_to_mob"]),
            "{whose} is offered the released tool's actions"
        );
        assert_eq!(
            sha256_hex(self.description.as_bytes()),
            RELEASED_DESCRIPTION_SHA256,
            "{whose} is offered the released tool's description: {}",
            self.description
        );
        let mut schema = self.schema.clone();
        let review_by = schema
            .get_mut("properties")
            .and_then(Value::as_object_mut)
            .and_then(|properties| properties.remove("review_by"));
        assert_eq!(
            review_by.as_ref().map(|argument| &argument["type"]),
            Some(&json!("string")),
            "{whose} is offered the argument `review_by`: {}",
            self.schema
        );
        assert_eq!(
            sha256_hex(canonical(&schema).as_bytes()),
            RELEASED_SCHEMA_SHA256,
            "without `review_by`, {whose} is offered the released tool's input schema: {}",
            self.schema
        );
    }

    /// The tool has the two actions over the usage audit's verdicts: their
    /// names among its actions, their two arguments, and words for both.
    fn assert_offers_the_verdict_review(&self, whose: &str) {
        assert_eq!(
            self.actions(),
            json!([
                "remember",
                "update",
                "forget",
                "recall",
                "propose_to_mob",
                "verdicts",
                "keep"
            ]),
            "{whose} is offered the two actions over the verdicts"
        );
        for argument in ["cursor", "reason"] {
            assert_eq!(
                self.schema["properties"][argument]["type"],
                json!("string"),
                "{whose} is offered the argument `{argument}`: {}",
                self.schema
            );
        }
        for action in ["`verdicts`", "`keep`"] {
            assert!(
                self.description.contains(action),
                "{whose} is told what {action} does: {}",
                self.description
            );
        }
    }
}

// ---------------------------------------------------------------------------
// The stdio gateway: its launch mob and a mob it hosts beside it
// ---------------------------------------------------------------------------

const LAUNCH_MOB: &str = "verdict-review-launch";
const SECOND_MOB: &str = "verdict-review-second";
const MODEL: &str = "verdict-review-model";
const PROFILE: &str = "worker";

/// The launch mob's one roster agent.
const OF_THE_LAUNCH_MOB: &str = "launch-clerk";
/// The agent the host creates in the second mob.
const OF_THE_SECOND_MOB: &str = "second-clerk";

const TURN_OF_THE_LAUNCH_MOB: &str = "LAUNCH-CLERK-TURN say what you know";
const TURN_OF_THE_SECOND_MOB: &str = "SECOND-CLERK-TURN say what you know";

/// Hang detectors, not latency bounds.
const INIT_WAIT: Duration = Duration::from_mins(3);
const ANSWER_WAIT: Duration = Duration::from_mins(2);
const EXIT_WAIT: Duration = Duration::from_mins(1);

/// A mob of one profile that keeps memory, on the loopback model, whose
/// agents run turn by turn.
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
memory = true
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

/// The host's configuration: the loopback model, bound in the realm of
/// each of the two mobs.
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
display_name = "Verdict review test model"
family = "{MODEL}"
"#
    );
    config.push_str(&realm_binding("global"));
    config.push_str(&realm_binding(&format!("mob.{LAUNCH_MOB}")));
    config.push_str(&realm_binding(&format!("mob.{SECOND_MOB}")));
    config
}

/// A streamed answer that ends the turn.
const DONE_REPLY: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n\
                          data: {\"choices\":[{\"finish_reason\":\"stop\"}],\
                          \"usage\":{\"prompt_tokens\":10,\"completion_tokens\":1}}\n\n\
                          data: [DONE]\n\n";

/// The loopback model: it keeps every request it is sent.
struct Model {
    base_url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

async fn chat_completions(
    axum::extract::State(requests): axum::extract::State<Arc<Mutex<Vec<Value>>>>,
    axum::Json(request): axum::Json<Value>,
) -> impl axum::response::IntoResponse {
    requests.lock().unwrap().push(request);
    ([("content-type", "text/event-stream")], DONE_REPLY)
}

async fn models() -> impl axum::response::IntoResponse {
    axum::Json(json!({ "data": [] }))
}

impl Model {
    fn start() -> Self {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let state = Arc::clone(&requests);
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
                    .with_state(state);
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
        Self {
            base_url: format!("http://{address}"),
            requests,
        }
    }

    /// The `memory` tool of the first request the model was sent that holds
    /// `turn_text`: the first model request of the turn with that text. The
    /// chat-completions route sends a tool's description as it is, and this
    /// tool's input schema as it is (it holds nothing the route rewrites).
    fn memory_tool_of_the_turn(&self, turn_text: &str) -> OfferedMemoryTool {
        let requests = self.requests.lock().unwrap();
        let request = requests
            .iter()
            .find(|request| request.to_string().contains(turn_text))
            .unwrap_or_else(|| {
                panic!(
                    "the model was sent no request that holds {turn_text:?}; it was sent {}",
                    requests.len()
                )
            });
        let function = request["tools"]
            .as_array()
            .and_then(|tools| {
                tools
                    .iter()
                    .map(|tool| &tool["function"])
                    .find(|function| function["name"] == json!(MEMORY_TOOL))
            })
            .unwrap_or_else(|| panic!("the turn {turn_text:?} is offered `memory`: {request}"));
        OfferedMemoryTool {
            description: function["description"]
                .as_str()
                .expect("the tool's description")
                .to_string(),
            schema: function["parameters"].clone(),
        }
    }
}

struct Gateway {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
    stderr: Arc<Mutex<Vec<String>>>,
    next_id: u64,
}

impl Gateway {
    fn spawn(scratch: &Path) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rpc_gateway"));
        command
            .arg("--persistent")
            .current_dir(scratch)
            .env("XDG_STATE_HOME", scratch.join("xdg-state"))
            .env("XDG_CONFIG_HOME", scratch.join("xdg-config"))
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
            "RKAT_GOOGLE_API_KEY",
            "GOOGLE_API_KEY",
            "RKAT_XAI_API_KEY",
            "XAI_API_KEY",
            "RKAT_SELF_HOSTED_API_KEY",
        ] {
            command.env_remove(name);
        }
        let mut child = command.spawn().expect("spawn rpc_gateway --persistent");
        let stdin = child.stdin.take().expect("gateway stdin");
        let stdout = child.stdout.take().expect("gateway stdout");
        let child_stderr = child.stderr.take().expect("gateway stderr");
        let (tx, lines) = mpsc::channel();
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
            child,
            stdin: Some(stdin),
            lines,
            stderr,
            next_id: 0,
        }
    }

    /// A gateway launched on `state` with agent memory, the loopback model
    /// of `host_config`, an identity policy that lets its host create
    /// agents, and a memory steward when `steward` says so.
    fn launched(scratch: &Path, state: &Path, host_config: &Path, steward: bool) -> Self {
        let mut gateway = Self::spawn(scratch);
        let mut agent_memory = json!({ "selection": "always" });
        if steward {
            agent_memory["steward"] = json!({ "enabled": true });
        }
        let launched = gateway.answer_to(
            "meta/init",
            json!({
                "persistent_state": state,
                "mob_config": mob_config(LAUNCH_MOB),
                "has_roster_provider": true,
                "runtime_options": {
                    "meerkat_config_path": host_config,
                    "identity_creation": {
                        "enabled": true,
                        "approval": {
                            "rules": [{ "change": ["create"], "outcome": { "kind": "allow" } }]
                        }
                    },
                    "agent_memory": agent_memory,
                }
            }),
            INIT_WAIT,
        );
        assert!(
            launched.get("error").is_none(),
            "the launch is accepted: {launched}\n{}",
            gateway.stderr_tail()
        );
        gateway
    }

    fn send(&mut self, message: &Value) {
        let stdin = self.stdin.as_mut().expect("gateway stdin remains open");
        writeln!(stdin, "{message}").expect("write");
        stdin.flush().expect("flush");
    }

    fn stderr_tail(&self) -> String {
        let Ok(sink) = self.stderr.lock() else {
            return "[stderr unavailable]".to_string();
        };
        let start = sink.len().saturating_sub(80);
        format!("--- gateway stderr ---\n{}", sink[start..].join("\n"))
    }

    /// The gateway's request to its host is answered as the SDK host of
    /// the row answers: the launch mob's roster is one agent, and the host
    /// has no other provider.
    fn answer_callback(&mut self, message: &Value) {
        let (Some(asked), Some(id)) = (
            message.get("method").and_then(Value::as_str),
            message.get("id").cloned(),
        ) else {
            return;
        };
        let answer = match asked {
            "callback/roster_provider/roster" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": [{
                    "identity": OF_THE_LAUNCH_MOB,
                    "profile": PROFILE,
                    "addressability": "addressable",
                    "display_name": null,
                    "labels": {},
                    "context": null,
                    "additional_instructions": []
                }],
            }),
            other => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("no handler for {other}") },
            }),
        };
        self.send(&answer);
    }

    /// One request and its answer, error or not.
    fn answer_to(&mut self, method: &str, params: Value, wait: Duration) -> Value {
        self.next_id += 1;
        let id = format!("r{}", self.next_id);
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let start = Instant::now();
        loop {
            let remaining = wait.saturating_sub(start.elapsed());
            let line = self.lines.recv_timeout(remaining).unwrap_or_else(|_| {
                panic!(
                    "no answer to {method} within {wait:?}\n{}",
                    self.stderr_tail()
                )
            });
            let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            if message["id"] == json!(id) && message.get("method").is_none() {
                return message;
            }
            self.answer_callback(&message);
        }
    }

    /// The result of a request that must succeed.
    fn result(&mut self, method: &str, params: Value) -> Value {
        let answer = self.answer_to(method, params.clone(), ANSWER_WAIT);
        assert!(
            answer.get("error").is_none(),
            "{method} {params} succeeds: {answer}\n{}",
            self.stderr_tail()
        );
        answer["result"].clone()
    }

    /// One tracked turn of the agent `name`, of the launch mob (`None`) or
    /// of the mob `mob_id`, waited until it completes.
    fn turn(&mut self, mob_id: Option<&str>, name: &str, text: &str) {
        let mut send = json!({ "identity": name, "content": text, "track_turn": true });
        if let Some(mob_id) = mob_id {
            send["mob_id"] = json!(mob_id);
        }
        let sent = self.result("meta/send", send);
        let ticket = sent["turn"]["ticket"]
            .as_str()
            .unwrap_or_else(|| panic!("an untracked turn: {sent}"))
            .to_string();
        let mut wait = json!({ "identity": name, "ticket": ticket, "timeout_ms": 90_000 });
        if let Some(mob_id) = mob_id {
            wait["mob_id"] = json!(mob_id);
        }
        let waited = self.result("meta/wait_for_turn", wait);
        assert_eq!(
            waited["state"],
            json!("completed"),
            "the turn {text:?} of {name} completes: {waited}\n{}",
            self.stderr_tail()
        );
    }

    /// The shutdown handshake, which must complete its cleanup, then the
    /// exit: no process holds the state directory afterwards.
    fn shut_down(mut self, context: &str) {
        let shutdown = self.answer_to("meta/shutdown", json!({}), INIT_WAIT);
        gateway_shutdown::assert_persistent_shutdown_completed(
            &shutdown,
            &format!("{context}\n{}", self.stderr_tail()),
        );
        drop(self.stdin.take());
        let start = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().expect("poll gateway exit") {
                break status;
            }
            assert!(
                start.elapsed() < EXIT_WAIT,
                "{context}: the gateway did not exit within {EXIT_WAIT:?}\n{}",
                self.stderr_tail()
            );
            while let Ok(line) = self.lines.try_recv() {
                if let Ok(message) = serde_json::from_str::<Value>(line.trim()) {
                    self.answer_callback(&message);
                }
            }
            thread::sleep(Duration::from_millis(25));
        };
        assert!(
            status.success(),
            "{context}: exit status {status}\n{}",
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

/// One gateway launch, with a memory steward when `steward` says so: the
/// host creates a second mob beside the launch mob and an agent in it, the
/// launch mob's roster agent and that agent each take one turn, and the
/// launch is shut down. The `memory` tool each turn's model request
/// offered: the launch mob's agent's, then the second mob's agent's.
fn memory_tools_of_a_gateway_launch(steward: bool) -> (OfferedMemoryTool, OfferedMemoryTool) {
    let model = Model::start();
    let scratch = tempfile::tempdir().expect("scratch tempdir");
    let state = scratch.path().join("state");
    let host_config = scratch.path().join("host-config.toml");
    std::fs::write(&host_config, host_config_text(&model.base_url)).expect("write host config");

    let mut gateway = Gateway::launched(scratch.path(), &state, &host_config, steward);
    let created = gateway.result(
        "meta/mobs/create",
        json!({ "mob_config": mob_config(SECOND_MOB) }),
    );
    assert_eq!(created["mob"]["mob_id"], json!(SECOND_MOB), "{created}");
    assert_eq!(created["mob"]["state"], json!("running"), "{created}");
    let agent = gateway.result(
        "meta/identity/create",
        json!({
            "mob_id": SECOND_MOB,
            "request_id": format!("create-{OF_THE_SECOND_MOB}"),
            "agents": [{ "name": OF_THE_SECOND_MOB, "profile": PROFILE }],
        }),
    );
    assert_eq!(
        agent["outcome"],
        json!("done"),
        "the host creates the second mob's agent: {agent}"
    );

    gateway.turn(None, OF_THE_LAUNCH_MOB, TURN_OF_THE_LAUNCH_MOB);
    gateway.turn(Some(SECOND_MOB), OF_THE_SECOND_MOB, TURN_OF_THE_SECOND_MOB);
    let tools = (
        model.memory_tool_of_the_turn(TURN_OF_THE_LAUNCH_MOB),
        model.memory_tool_of_the_turn(TURN_OF_THE_SECOND_MOB),
    );
    gateway.shut_down("the launch in which an agent of each mob took a turn");
    tools
}

/// A gateway launched with a memory steward (`agent_memory.steward`): the
/// model of an agent of its launch mob, built by the gateway's own
/// bootstrap, is offered the `memory` tool with the two actions over the
/// usage audit's verdicts, and so is the model of an agent of a mob the
/// host created beside the launch mob.
#[test]
fn a_gateway_with_a_memory_steward_offers_the_agents_of_its_mobs_the_two_actions_over_the_verdicts()
{
    let (of_the_launch_mob, of_the_second_mob) = memory_tools_of_a_gateway_launch(true);
    of_the_launch_mob.assert_offers_the_verdict_review("an agent of the launch mob");
    of_the_second_mob
        .assert_offers_the_verdict_review("an agent of a mob created beside the launch mob");
}

/// The same launch without a steward: both agents are offered the `memory`
/// tool the last release shipped, digest for digest.
#[test]
fn a_gateway_without_a_memory_steward_offers_the_agents_of_its_mobs_the_released_memory_tool() {
    let (of_the_launch_mob, of_the_second_mob) = memory_tools_of_a_gateway_launch(false);
    of_the_launch_mob.assert_is_the_released_tool("an agent of the launch mob");
    of_the_second_mob
        .assert_is_the_released_tool("an agent of a mob created beside the launch mob");
}

// ---------------------------------------------------------------------------
// The library builder
// ---------------------------------------------------------------------------

/// The roster's one agent, and the member spawned where there is no roster.
const AGENT: &str = "host-a";
/// The Console side chat forked from [`AGENT`].
const SIDE_CHAT: &str = "host-a-side";
/// The member the host declares private to a person.
const PRIVATE_MEMBER: &str = "ledger";

const TURN_OF_THE_AGENT: &str = "AGENT-TURN say what you know";
const TURN_OF_THE_SIDE_CHAT: &str = "SIDE-CHAT-TURN say what you know";
const TURN_OF_THE_PRIVATE_MEMBER: &str = "PRIVATE-MEMBER-TURN say what you know";

const TURN_BOUND: Duration = Duration::from_secs(90);

static NEXT_MOB: AtomicU64 = AtomicU64::new(0);

/// A mob id of this process's own: concurrently running rows must not share
/// a supervisor route.
fn fresh_mob_id() -> String {
    format!(
        "verdict-review-builder-{}-{}",
        std::process::id(),
        NEXT_MOB.fetch_add(1, Ordering::Relaxed)
    )
}

/// Turn-driven workers whose sessions persist, as a durable fork needs.
/// With a roster the profile declares memory, as the agents of a gateway
/// with agent memory on do.
fn definition(with_a_roster: bool) -> MobDefinition {
    let memory = if with_a_roster { "memory = true" } else { "" };
    MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{}"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.worker.tools]
comms = true
{memory}
"#,
        fresh_mob_id()
    ))
    .expect("parse the definition")
}

/// The memory engines of a launch: none, or the steward alone.
fn engines(steward: bool) -> MemoryEnginesConfig {
    MemoryEnginesConfig {
        steward: StewardConfig {
            enabled: steward,
            ..StewardConfig::default()
        },
        ..MemoryEnginesConfig::default()
    }
}

fn controller() -> meerkat_core::ControllerModelSelection {
    meerkat_core::ControllerModelSelection::new(
        meerkat_core::SessionLlmIdentity {
            model: "gpt-5.5".into(),
            provider: meerkat_core::Provider::OpenAI,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        },
        serde_json::from_value(json!({"realm": "verdict-review-builder", "account": "keeping"}))
            .expect("nonsecret identity of the fixture transport"),
        "keeping-profile".into(),
        "keeping-transport".into(),
    )
}

/// One model request, as the members' model kept it.
#[derive(Clone)]
struct KeptRequest {
    /// The request's last message that is no system notice, as JSON text.
    last: String,
    /// The `memory` tool the request offered, if it offered one.
    memory: Option<OfferedMemoryTool>,
}

/// The members' model: it keeps, of every request, the last message and the
/// `memory` tool the request offers, and answers in text.
#[derive(Clone, Default)]
struct KeepingClient {
    requests: Arc<Mutex<Vec<KeptRequest>>>,
}

impl KeepingClient {
    /// The `memory` tool of the first model request whose last message
    /// holds `turn_text`, waited for.
    async fn memory_tool_of_the_turn(&self, turn_text: &str) -> OfferedMemoryTool {
        let deadline = Instant::now() + TURN_BOUND;
        loop {
            let asked = self
                .requests
                .lock()
                .unwrap()
                .iter()
                .find(|request| request.last.contains(turn_text))
                .cloned();
            if let Some(asked) = asked {
                return asked
                    .memory
                    .unwrap_or_else(|| panic!("the turn {turn_text:?} is offered `memory`"));
            }
            assert!(
                Instant::now() < deadline,
                "a model request asks {turn_text:?} within {TURN_BOUND:?}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

impl LlmClient for KeepingClient {
    fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
        Some(controller())
    }

    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        let last = request
            .messages
            .iter()
            .rev()
            .find(|message| !matches!(message, Message::SystemNotice(_)))
            .and_then(|message| serde_json::to_string(message).ok())
            .unwrap_or_default();
        let memory = request
            .tools
            .iter()
            .find(|tool| tool.name.as_ref() == MEMORY_TOOL)
            .map(|tool| OfferedMemoryTool {
                description: tool.description.clone(),
                schema: tool.input_schema.clone(),
            });
        self.requests
            .lock()
            .unwrap()
            .push(KeptRequest { last, memory });
        let [usage, done] =
            llm_usage::usage_then_done(request, meerkat::Provider::OpenAI, StopReason::EndTurn);
        Box::pin(async_stream::stream! {
            yield Ok(LlmEvent::TextDelta { delta: "noted".to_string(), meta: None });
            yield Ok(usage);
            yield Ok(done);
        })
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

fn decision_state() -> meerkat_meta::RuntimeDecisionState {
    build_runtime_decision_state(RuntimeDecisionInputs {
        bigquery: BigQueryNaming {
            dataset: "verdict_review_dataset".to_string(),
            table: "verdict_review_table".to_string(),
        },
        trusted_meta_toml: r#"
[[modules]]
id = "router"
command = "router-bin"
args = []
restart_policy = "always"
"#
        .to_string(),
        auth: AuthPolicy {
            default_provider: meerkat_meta::AuthProvider::GoogleOAuth,
            email_allowlist: vec!["root@example.test".to_string()],
        },
        trusted_oidc: TrustedOidcRuntimeConfig {
            discovery_json:
                r#"{"issuer":"https://trusted.meta.local","jwks_uri":"https://trusted.meta.local/.well-known/jwks.json"}"#
                    .to_string(),
            jwks_json: r#"{"keys":[{"kid":"kid-current","kty":"oct","alg":"HS256","k":"cGhhc2U3LXRydXN0ZWQtY3VycmVudC1zZWNyZXQ"}]}"#
                .to_string(),
            audience: "meerkat-console".to_string(),
            require_verified_email: false,
            shared_account_tokens: false,
        },
        console: ConsolePolicy {
            require_app_auth: false,
            ..ConsolePolicy::default()
        },
        ops: RuntimeOpsPolicy::default(),
        release_metadata_json: include_str!("../assets/release-targets.json").to_string(),
    })
    .expect("decision state builds")
}

/// One JSON-RPC call through the Console.
async fn console_rpc(console: &axum::Router, method: &str, params: Value) -> Value {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": "test",
        "method": method,
        "params": params,
    });
    let response = console
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/console/rpc")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .expect("rpc request"),
        )
        .await
        .expect("rpc response");
    assert_eq!(response.status(), StatusCode::OK);
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("rpc body");
    serde_json::from_slice(&body).expect("rpc json")
}

/// One JSON-RPC call through the dispatcher the stdio gateway serves.
async fn stdio_rpc(
    runtime: &UnifiedRuntime,
    roster: &Arc<MutableRosterProvider>,
    method: &str,
    params: Value,
) -> Value {
    let ctx = meerkat_meta::rpc::IdentityFirstContext {
        runtime: runtime
            .identity_runtime()
            .expect("identity runtime installed"),
        roster_provider: roster.clone(),
        topology_provider: None,
        customizer: None,
        agent_memory_provider: None,
        mob_definition: None,
        transcript_edit_service: None,
        compaction_floors: None,
    };
    let raw = meerkat_meta::handle_unified_rpc_json(
        runtime,
        &json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string(),
        Duration::from_mins(1),
        None,
        Some(&ctx),
    )
    .await;
    serde_json::from_str(&raw).expect("json-rpc response")
}

/// Fork [`AGENT`] into the side chat [`SIDE_CHAT`] on the Console, asked
/// again while the agent's last run is still ending.
async fn fork_the_side_chat(runtime: &UnifiedRuntime) {
    let console = runtime.build_reference_app_router(decision_state());
    let deadline = Instant::now() + TURN_BOUND;
    let forked = loop {
        let forked = console_rpc(
            &console,
            "meta/fork_member",
            json!({ "source_member_id": AGENT, "agent_identity": SIDE_CHAT }),
        )
        .await;
        let data = &forked["error"]["data"];
        let not_yet =
            data["cause"] == json!("running") || data["kind"] == json!("fork_source_unavailable");
        if !not_yet || Instant::now() >= deadline {
            break forked;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(
        forked["error"].is_null(),
        "the side chat is forked: {forked:#}"
    );
}

/// What the models of one builder launch were offered as `memory`.
struct OfferedByABuilderLaunch {
    /// The roster agent's, or the spawned member's.
    agent: OfferedMemoryTool,
    /// The Console side chat's, forked from that agent.
    side_chat: OfferedMemoryTool,
    /// The member's the host declares private to a person, where the launch
    /// has no roster.
    private_member: Option<OfferedMemoryTool>,
}

/// One launch of the library builder with a roster on a state directory of
/// its own, with the bundled agent memory stack and its steward when
/// `steward` says so: the roster's agent takes one turn, a Console side
/// chat is forked from it and takes one.
async fn offered_by_a_builder_launch_with_a_roster(steward: bool) -> OfferedByABuilderLaunch {
    let state = tempfile::tempdir().expect("state dir");
    let client = KeepingClient::default();
    let roster = Arc::new(MutableRosterProvider::new(vec![DurableAgentSpec {
        identity: AgentIdentity::parse(AGENT).unwrap(),
        profile: ProfileName::from("worker"),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: None,
        backend: None,
        binding: None,
        placement: None,
    }]));
    let builder = UnifiedRuntimeBuilder::default()
        .definition(definition(true))
        .persistent_state(state.path())
        .continuity_from_state_dir(state.path())
        .await
        .expect("open the state directory's identity substrate")
        .roster_provider(roster.clone())
        .identity_runtime_instance_id("memory-verdict-review-compositions")
        .persistent_agent_memory_stack(AgentMemoryConfig::default(), engines(steward))
        .default_llm_client(Arc::new(client.clone()));
    let runtime = Box::pin(builder.build())
        .await
        .expect("the library builder builds a launch with a roster");

    let sent = stdio_rpc(
        &runtime,
        &roster,
        "meta/send",
        json!({"identity": AGENT, "content": TURN_OF_THE_AGENT}),
    )
    .await;
    assert!(sent["error"].is_null(), "the send is admitted: {sent:#?}");
    let agent = client.memory_tool_of_the_turn(TURN_OF_THE_AGENT).await;

    fork_the_side_chat(&runtime).await;
    let sent = stdio_rpc(
        &runtime,
        &roster,
        "meta/send_message",
        json!({"member_id": SIDE_CHAT, "message": TURN_OF_THE_SIDE_CHAT}),
    )
    .await;
    assert!(
        sent["error"].is_null(),
        "the message is admitted: {sent:#?}"
    );
    let side_chat = client.memory_tool_of_the_turn(TURN_OF_THE_SIDE_CHAT).await;

    runtime.shutdown().await;
    OfferedByABuilderLaunch {
        agent,
        side_chat,
        private_member: None,
    }
}

/// One turn of the member `name`, asked `text`, waited until it completes.
async fn turn_of(runtime: &UnifiedRuntime, name: &str, text: &str) {
    runtime
        .mob_handle()
        .member(&meerkat_mob::AgentIdentity::from(name))
        .await
        .expect("the member's handle")
        .start_turn(
            meerkat_core::types::ContentInput::Text(text.to_string()),
            meerkat_core::types::HandlingMode::Queue,
            meerkat_mob::MemberTurnOptions::new(),
            None,
        )
        .await
        .expect("the turn starts")
        .wait()
        .await
        .expect("the turn completes");
}

/// One launch of the library builder without a roster on a state directory
/// of its own, with the bundled agent memory stack and its steward when
/// `steward` says so: a spawned member takes one turn, a Console side chat
/// is forked from it and takes one, and a member the host declares private to
/// a person takes one.
async fn offered_by_a_builder_launch_without_a_roster(steward: bool) -> OfferedByABuilderLaunch {
    let state = tempfile::tempdir().expect("state dir");
    let client = KeepingClient::default();
    let runtime = Box::pin(
        UnifiedRuntime::builder()
            .definition(definition(false))
            .persistent_state(state.path())
            .persistent_agent_memory_stack(AgentMemoryConfig::default(), engines(steward))
            .default_llm_client(Arc::new(client.clone()))
            .build(),
    )
    .await
    .expect("the library builder builds a launch without a roster");

    runtime
        .spawn_many(vec![SpawnMemberSpec::from_wire(
            "worker".to_string(),
            AGENT.to_string(),
            None,
            None,
            None,
        )])
        .await
        .expect("spawn the member");
    turn_of(&runtime, AGENT, TURN_OF_THE_AGENT).await;
    let agent = client.memory_tool_of_the_turn(TURN_OF_THE_AGENT).await;

    fork_the_side_chat(&runtime).await;
    turn_of(&runtime, SIDE_CHAT, TURN_OF_THE_SIDE_CHAT).await;
    let side_chat = client.memory_tool_of_the_turn(TURN_OF_THE_SIDE_CHAT).await;

    // A host may declare the label on a member it spawns.
    Box::pin(
        runtime.mob_handle().spawn_spec(
            SpawnMemberSpec::new("worker", meerkat_mob::AgentIdentity::from(PRIVATE_MEMBER))
                .with_labels(BTreeMap::from([(
                    "console.private_to".to_string(),
                    "console-caller:v1:aa".to_string(),
                )])),
        ),
    )
    .await
    .expect("spawn a member private to a person");
    turn_of(&runtime, PRIVATE_MEMBER, TURN_OF_THE_PRIVATE_MEMBER).await;
    let private_member = client
        .memory_tool_of_the_turn(TURN_OF_THE_PRIVATE_MEMBER)
        .await;

    runtime.shutdown().await;
    OfferedByABuilderLaunch {
        agent,
        side_chat,
        private_member: Some(private_member),
    }
}

/// The library builder with a roster and the bundled agent memory stack
/// whose steward is enabled (`persistent_agent_memory_stack`): the model of
/// a roster agent is offered the `memory` tool with the two actions over the
/// usage audit's verdicts. A Console side chat forked from that agent is
/// offered the tool the last release shipped.
#[tokio::test(flavor = "multi_thread")]
async fn a_builder_launch_with_a_roster_offers_an_agent_the_two_actions_and_its_side_chat_the_released_tool()
 {
    let offered = offered_by_a_builder_launch_with_a_roster(true).await;
    offered
        .agent
        .assert_offers_the_verdict_review("a roster agent");
    offered
        .side_chat
        .assert_is_the_released_tool("a Console side chat of a roster agent");
}

/// The library builder without a roster and the same stack with its steward
/// enabled: the model of a spawned member is offered the two actions. A
/// Console side chat forked from that member, and a member the host
/// declares private to a person, are offered the tool the last release
/// shipped.
#[tokio::test(flavor = "multi_thread")]
async fn a_builder_launch_without_a_roster_offers_a_member_the_two_actions_and_a_side_chat_and_a_private_member_the_released_tool()
 {
    let offered = offered_by_a_builder_launch_without_a_roster(true).await;
    offered
        .agent
        .assert_offers_the_verdict_review("a spawned member");
    offered
        .side_chat
        .assert_is_the_released_tool("a Console side chat of a spawned member");
    offered
        .private_member
        .expect("the private member took a turn")
        .assert_is_the_released_tool("a member private to a person");
}

/// The library builder with a roster, the same stack and no steward: the
/// roster agent and its Console side chat are both offered the `memory`
/// tool the last release shipped, digest for digest.
#[tokio::test(flavor = "multi_thread")]
async fn a_builder_launch_with_a_roster_and_no_steward_offers_the_released_memory_tool() {
    let offered = offered_by_a_builder_launch_with_a_roster(false).await;
    offered.agent.assert_is_the_released_tool("a roster agent");
    offered
        .side_chat
        .assert_is_the_released_tool("a Console side chat of a roster agent");
}

/// The library builder without a roster, the same stack and no steward: the
/// spawned member, its Console side chat and the member private to a person
/// are each offered the `memory` tool the last release shipped, digest for
/// digest.
#[tokio::test(flavor = "multi_thread")]
async fn a_builder_launch_without_a_roster_or_a_steward_offers_the_released_memory_tool() {
    let offered = offered_by_a_builder_launch_without_a_roster(false).await;
    offered
        .agent
        .assert_is_the_released_tool("a spawned member");
    offered
        .side_chat
        .assert_is_the_released_tool("a Console side chat of a spawned member");
    offered
        .private_member
        .expect("the private member took a turn")
        .assert_is_the_released_tool("a member private to a person");
}
