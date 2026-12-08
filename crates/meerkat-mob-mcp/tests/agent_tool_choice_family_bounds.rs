//! What a store-owned agent's choice of built-in tools gives on a host
//! that mounts more with the built-in family than the family's own tools.
//!
//! A build with the built-in tools on mounts the model switch tool too
//! where the host can switch a session's model (more than one model
//! reachable, and a host that realizes the switch). It also registers the
//! skill tools, which stay off unless a policy names them. An agent's row
//! that adds one built-in tool gives its agent that tool and nothing
//! beside it; a row that switches the whole family on gives its agent the
//! family. In both cases a helper the agent delegates to is offered none
//! of it: not the family's tools, not a skill tool, not the model switch
//! tool.
//!
//! End to end over the production runtime-backed session service with the
//! real agent mob tools and no LLM client override, so each build resolves
//! its provider from the realm's config as production does: one OpenAI
//! binding whose backend is a loopback Responses endpoint, which reaches
//! every catalog model of the provider. One mob holds three store-owned
//! agents: `chosen`, whose row holds the tool choice, and `plain`, whose
//! row holds none, both of a profile with the built-in tools off; and
//! `fitted`, of a profile with the built-in tools on, which shows what
//! this host mounts with the family. An agent's tools are read from its
//! live session; a helper's from the request its model is sent.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_core::{ContentInput, HandlingMode, Provider, RealmConfigSection};
use meerkat_mob::{
    AgentIdentity, BoundedResultSpec, CreatedIdentityRequest, CreatedIdentitySpec,
    IdentityChangeConsentInput, IdentityChangeOutcome, IdentityChangeRequesterInput,
    IdentityOperation, IdentityPolicyOutcome, IdentityToolChoiceGate, IdentityToolFamily,
    IdentityToolOverrides, IdentityToolSwitch, MobDefinition, MobId, MobRuntimeMode,
    MobSessionService, ProfileBinding, ProfileName, StoreOwnedIdentityCreate, WorkOrigin, WorkSpec,
};
use meerkat_mob_mcp::MobMcpState;
use serde_json::{Value, json};
use support::participant_profile;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// The profile of the two agents the rows compare: the agent mob tools,
/// and no built-in tools.
const AGENT: &str = "agent";
/// The agents' profile with the built-in tools on.
const FITTED_PROFILE: &str = "fitted";

/// The agent whose row holds the tool choice.
const CHOSEN: &str = "chosen";
/// The agent of the same profile whose row holds no choice.
const PLAIN: &str = "plain";
/// The agent whose profile has the built-in tools on.
const FITTED: &str = "fitted";

/// The built-in tool a row adds by itself.
const ADDED_TOOL: &str = "datetime";
/// The model switch tool.
const MODEL_SWITCH_TOOL: &str = "brain_swap";

/// The catalog model every agent runs on, behind the one binding.
const MODEL: &str = "gpt-5.4";
const REALM: &str = "global";
const BINDING: &str = "loopback";

/// An agent's own turn, followed by the agent's name.
const AGENT_TURN: &str = "AGENT-TURN-7F-OF-";
/// The task of the helper an agent delegates to, followed by the agent.
const HELPER_TASK: &str = "HELPER-TASK-7F-OF-";
/// The id of the one call an agent's turn makes.
const DELEGATE_CALL: &str = "call-delegate";

/// A row's choice of one built-in tool, added by itself.
fn one_builtin_tool() -> IdentityToolOverrides {
    IdentityToolOverrides::default().with_tools([ADDED_TOOL])
}

/// A row's choice of the whole built-in family.
fn the_builtin_family() -> IdentityToolOverrides {
    IdentityToolOverrides::from_families([(
        IdentityToolFamily::Builtins,
        IdentityToolSwitch::Enable,
    )])
}

/// The names of every tool of the build's vocabularies `vocabularies`.
fn names_of(vocabularies: &[&str]) -> BTreeSet<String> {
    vocabularies
        .iter()
        .flat_map(|vocabulary| {
            meerkat::tool_family_names(vocabulary)
                .unwrap_or_else(|| panic!("the build has no vocabulary '{vocabulary}'"))
        })
        .map(str::to_string)
        .collect()
}

/// The tools of the built-in family: what a row may add one by one.
fn the_familys_tools() -> BTreeSet<String> {
    names_of(&["tasks", "utility"])
}

/// What a build can mount with the built-in family beside the family's own
/// tools: the model switch tool, and the skill tools, which a build
/// registers and no policy of it switches on.
fn composed_beside_the_family() -> BTreeSet<String> {
    names_of(&["skills", "brain_swap"])
}

// ===========================================================================
// Loopback OpenAI Responses endpoint
// ===========================================================================

/// The tools each helper's model was offered on its first request, by the
/// agent that delegated to it.
type Offered = Arc<Mutex<BTreeMap<String, BTreeSet<String>>>>;

/// A loopback Responses endpoint: an agent's own turn calls `delegate`
/// and then answers; a helper answers its task, and the tools its request
/// offers are recorded.
struct Endpoint {
    base_url: String,
    helpers: Offered,
    task: tokio::task::JoinHandle<()>,
}

impl Endpoint {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the loopback endpoint");
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let helpers = Offered::default();
        let task = {
            let helpers = Arc::clone(&helpers);
            tokio::spawn(async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else {
                        return;
                    };
                    tokio::spawn(serve_one(stream, Arc::clone(&helpers)));
                }
            })
        };
        Self {
            base_url,
            helpers,
            task,
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Reads one HTTP request from `stream`, answers it, and closes.
async fn serve_one(mut stream: tokio::net::TcpStream, helpers: Offered) {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 8192];
    let header_end = loop {
        let Ok(read) = stream.read(&mut chunk).await else {
            return;
        };
        if read == 0 {
            return;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position + 4;
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let content_length = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while buffer.len() < header_end + content_length {
        let Ok(read) = stream.read(&mut chunk).await else {
            return;
        };
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let (content_type, payload) = if head.starts_with("POST") {
        let body: Value = serde_json::from_slice(&buffer[header_end..]).unwrap_or(Value::Null);
        ("text/event-stream", answer(&body, &helpers))
    } else {
        (
            "application/json",
            r#"{"object":"list","data":[]}"#.to_string(),
        )
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{payload}",
        payload.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The agent's name that follows `marker` in `text`, if `marker` is there.
fn name_after(text: &str, marker: &str) -> Option<String> {
    let at = text.find(marker)? + marker.len();
    let name: String = text[at..]
        .chars()
        .take_while(char::is_ascii_lowercase)
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Whether a Responses request body carries the result of the call
/// `call_id`.
fn carries_result_of(body: &Value, call_id: &str) -> bool {
    body["input"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|item| item["type"] == "function_call_output" && item["call_id"] == call_id)
    })
}

/// Scripts the answer to one request as a Responses event stream. A turn's
/// request carries its session's history, so an agent's turn is told by
/// the result of its call first, then by its own marker; a helper's task
/// holds its marker alone.
fn answer(body: &Value, helpers: &Offered) -> String {
    let input = body["input"].to_string();
    let item = if carries_result_of(body, DELEGATE_CALL) {
        text_item("delegated")
    } else if let Some(agent) = name_after(&input, AGENT_TURN) {
        json!({
            "type": "function_call",
            "id": "fc_delegate",
            "call_id": DELEGATE_CALL,
            "name": "delegate",
            "status": "completed",
            "arguments": json!({
                "task": format!("{HELPER_TASK}{agent}"),
                "member_id": format!("helper-of-{agent}"),
                "result_label": "helper_result",
                "max_text_bytes": 4096,
            })
            .to_string(),
        })
    } else if let Some(agent) = name_after(&input, HELPER_TASK) {
        helpers.lock().unwrap().entry(agent).or_insert_with(|| {
            body["tools"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|tool| tool["name"].as_str())
                .map(str::to_string)
                .collect()
        });
        text_item("helped")
    } else {
        text_item("ok")
    };
    let events = [
        json!({"type": "response.created", "response": {"id": "resp_1"}}),
        json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
        json!({
            "type": "response.completed",
            "response": {
                "id": "resp_1",
                "status": "completed",
                "output": [item],
                "usage": {"input_tokens": 1, "output_tokens": 1, "total_tokens": 2},
            },
        }),
    ];
    let mut payload = String::new();
    for event in events {
        payload.push_str(&format!("data: {event}\n\n"));
    }
    payload.push_str("data: [DONE]\n\n");
    payload
}

fn text_item(text: &str) -> Value {
    json!({
        "type": "message",
        "id": "msg_1",
        "role": "assistant",
        "content": [{"type": "output_text", "text": text, "annotations": []}],
    })
}

// ===========================================================================
// The scene
// ===========================================================================

/// The realm `global` (the one every realm inherits) with one OpenAI
/// binding whose backend is `endpoint`: the provider's default, so every
/// catalog model of the provider is reached through it.
fn config(endpoint: &Endpoint) -> meerkat::Config {
    let mut config = meerkat::Config::default();
    let mut section = RealmConfigSection::default();
    section.backend.insert(
        BINDING.to_string(),
        meerkat_core::BackendProfileConfig {
            provider: Provider::OpenAI.as_str().to_string(),
            backend_kind: "openai_api".to_string(),
            base_url: Some(endpoint.base_url.clone()),
            options: Value::Null,
            server: None,
        },
    );
    section.auth.insert(
        BINDING.to_string(),
        meerkat_core::AuthProfileConfig {
            provider: Provider::OpenAI.as_str().to_string(),
            auth_method: "api_key".to_string(),
            source: meerkat_core::CredentialSourceSpec::InlineSecret {
                secret: "synthetic-key-loopback".to_string(),
            },
            constraints: Default::default(),
            metadata_defaults: Default::default(),
        },
    );
    section.binding.insert(
        BINDING.to_string(),
        meerkat_core::ProviderBindingConfig {
            backend_profile: BINDING.to_string(),
            auth_profile: BINDING.to_string(),
            credential_account: None,
            default_model: None,
            policy: Default::default(),
            provider_default: true,
        },
    );
    section.default_binding = Some(BINDING.to_string());
    config.realm.insert(REALM.to_string(), section);
    config
}

/// The scene's definition: the agents' profile mounts the agent mob tools
/// and leaves the built-in tools off; the fitted profile is the agents'
/// with the built-in tools on.
fn definition(mob_id: &MobId) -> MobDefinition {
    let mut agent = participant_profile("an agent");
    agent.model = MODEL.to_string();
    agent.provider = Some(Provider::OpenAI);
    agent.tools.mob = true;
    // The rows drive each agent's own turn from outside the mob.
    agent.external_addressable = true;
    agent.runtime_mode = MobRuntimeMode::TurnDriven;
    assert!(!agent.tools.builtins && agent.tools.deny.is_empty());
    let mut fitted = agent.clone();
    fitted.tools.builtins = true;
    let mut definition = MobDefinition::explicit(mob_id.clone());
    definition.profiles = BTreeMap::from([
        (
            ProfileName::from(AGENT),
            ProfileBinding::Inline(Box::new(agent)),
        ),
        (
            ProfileName::from(FITTED_PROFILE),
            ProfileBinding::Inline(Box::new(fitted)),
        ),
    ]);
    definition
}

/// One mob with the three store-owned agents, over the production
/// composition on its configured provider.
struct Scene {
    state: Arc<MobMcpState>,
    mob_id: MobId,
    endpoint: Endpoint,
    _temp: tempfile::TempDir,
}

impl Scene {
    /// The scene in which `chosen`'s row holds `choice`.
    async fn new(choice: IdentityToolOverrides) -> Self {
        let endpoint = Endpoint::start().await;
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_id = MobId::from(format!("bounds-{}", uuid::Uuid::new_v4().simple()));
        let state =
            support::agent_mob_tools_state_on_configured_providers(temp.path(), config(&endpoint));
        state
            .mob_create_definition(definition(&mob_id))
            .await
            .expect("create the mob");
        let handle = state.handle_for(&mob_id).await.expect("mob handle");
        let operation = "create-the-agents";
        let create = StoreOwnedIdentityCreate::new(
            IdentityOperation::new(
                operation,
                meerkat_core::approval::decision::Sha256Digest::of(operation.as_bytes())
                    .as_str()
                    .to_string(),
            ),
            IdentityChangeRequesterInput::host("console"),
            [
                CreatedIdentitySpec::new(CHOSEN, AGENT).with_tool_overrides(choice),
                CreatedIdentitySpec::new(PLAIN, AGENT),
                CreatedIdentitySpec::new(FITTED, FITTED_PROFILE),
            ]
            .into_iter()
            .map(CreatedIdentityRequest::new)
            .collect(),
        )
        // The rows store a choice: what is built of it is their subject.
        .with_tool_choice_gate(IdentityToolChoiceGate::opened_for_a_test_target());
        let created = handle
            .create_store_owned_identities(
                create,
                IdentityChangeConsentInput::Policy(IdentityPolicyOutcome::Allow),
            )
            .await
            .expect("the create runs");
        assert!(
            matches!(created.change, IdentityChangeOutcome::Committed { .. }),
            "the create committed: {created:?}"
        );
        for agent in [CHOSEN, PLAIN, FITTED] {
            handle
                .ensure_member_live(&AgentIdentity::from(agent))
                .await
                .unwrap_or_else(|error| panic!("the build of {agent} failed: {error}"));
        }
        Self {
            state,
            mob_id,
            endpoint,
            _temp: temp,
        }
    }

    /// The tools `agent`'s live session mounts.
    async fn mounted(&self, agent: &str) -> BTreeSet<String> {
        let handle = self
            .state
            .handle_for(&self.mob_id)
            .await
            .expect("mob handle");
        let session = handle
            .resolve_bridge_session_id(&AgentIdentity::from(agent))
            .await
            .unwrap_or_else(|| panic!("{agent} holds a session"));
        MobSessionService::live_visible_tool_defs(self.state.session_service().as_ref(), &session)
            .await
            .expect("read the live session's tools")
            .unwrap_or_else(|| panic!("the live session of {agent} reports its tools"))
            .into_iter()
            .map(|tool| tool.name.as_str().to_string())
            .collect()
    }

    /// The tools of `chosen` and of `plain`, on a host that mounts the
    /// model switch tool with the built-in family. That is the scene's
    /// precondition, read from the agent whose profile has the family: it
    /// holds the family's tools and the model switch tool, and the agent
    /// with no choice holds none of either.
    async fn the_two_agents(&self) -> (BTreeSet<String>, BTreeSet<String>) {
        let fitted = self.mounted(FITTED).await;
        assert!(
            fitted.contains(ADDED_TOOL) && fitted.contains(MODEL_SWITCH_TOOL),
            "this host mounts the model switch tool with the built-in family: {fitted:?}"
        );
        let plain = self.mounted(PLAIN).await;
        let beyond_its_profile: BTreeSet<&String> = plain
            .iter()
            .filter(|name| {
                the_familys_tools().contains(*name) || composed_beside_the_family().contains(*name)
            })
            .collect();
        assert!(
            beyond_its_profile.is_empty(),
            "the agent with no choice has what its profile gives: {plain:?}"
        );
        (self.mounted(CHOSEN).await, plain)
    }

    /// Run `agent`'s own turn, in which it delegates with the call's
    /// default tooling, to its end.
    async fn delegates(&self, agent: &str) {
        let handle = self
            .state
            .handle_for(&self.mob_id)
            .await
            .expect("mob handle");
        let spec = BoundedResultSpec::new("turn", 4096).expect("bounded result spec");
        let work = handle
            .start_work_for_identity_bounded(
                AgentIdentity::from(agent),
                WorkSpec::new(
                    ContentInput::Text(format!("{AGENT_TURN}{agent}")),
                    WorkOrigin::Internal,
                ),
                HandlingMode::Queue,
                spec.clone(),
            )
            .await
            .unwrap_or_else(|error| panic!("the turn of {agent} starts: {error}"));
        match tokio::time::timeout(Duration::from_mins(2), work.wait_bounded(spec)).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => panic!("the turn of {agent} failed: {error}"),
            Err(elapsed) => panic!("the turn of {agent} did not complete: {elapsed}"),
        }
    }

    /// The tools the helper `agent` delegated to was offered on its first
    /// request.
    fn helper_of(&self, agent: &str) -> BTreeSet<String> {
        self.endpoint
            .helpers
            .lock()
            .unwrap()
            .get(agent)
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "the helper of {agent} made no request: {:?}",
                    self.endpoint.helpers.lock().unwrap().keys()
                )
            })
    }

    /// Both agents delegate: the tools of the helper of `chosen` and of
    /// the helper of `plain`.
    async fn helpers_of_both(&self) -> (BTreeSet<String>, BTreeSet<String>) {
        self.delegates(CHOSEN).await;
        self.delegates(PLAIN).await;
        (self.helper_of(CHOSEN), self.helper_of(PLAIN))
    }

    async fn teardown(self) {
        let _ = self.state.mob_destroy(&self.mob_id).await;
    }
}

/// What is wrong with the helper of an agent that holds a choice of
/// built-in tools: `helper` is what its model is offered, `of_plain` what
/// the helper of the agent with no choice is offered. It is offered no
/// tool of the built-in family, no skill tool and no model switch tool,
/// and what its sibling's helper is offered otherwise.
fn the_helpers_faults(helper: &BTreeSet<String>, of_plain: &BTreeSet<String>) -> Vec<String> {
    let mut faults = Vec::new();
    let of_the_family: Vec<String> = helper.intersection(&the_familys_tools()).cloned().collect();
    if !of_the_family.is_empty() {
        faults.push(format!(
            "the helper is offered {of_the_family:?} of the built-in family"
        ));
    }
    let beside: Vec<String> = helper
        .intersection(&composed_beside_the_family())
        .cloned()
        .collect();
    if !beside.is_empty() {
        faults.push(format!(
            "the helper is offered {beside:?}, which a build mounts with the built-in family"
        ));
    }
    if faults.is_empty() && helper != of_plain {
        faults.push(format!(
            "the helper's tools are not its sibling's helper's: {helper:?}, not {of_plain:?}"
        ));
    }
    faults
}

/// Row: an agent whose row adds one built-in tool has that tool and
/// nothing beside it, and its helper has none of it. The agents' profile
/// has the built-in tools off, on a host that mounts the model switch tool
/// with the family. The agent with the added tool mounts what its sibling
/// mounts and the one tool: no other tool of the family, no skill tool, no
/// model switch tool. Both delegate with the call's default tooling: the
/// helper of the agent with the added tool is offered what its sibling's
/// helper is.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_added_builtin_tool_gives_its_agent_that_tool_alone_and_its_helper_none() {
    let scene = Scene::new(one_builtin_tool()).await;
    let (chosen, plain) = scene.the_two_agents().await;
    let mut faults = Vec::new();
    let gained: BTreeSet<String> = chosen.difference(&plain).cloned().collect();
    if gained != BTreeSet::from([ADDED_TOOL.to_string()]) {
        faults.push(format!(
            "the row adds {ADDED_TOOL} and its agent's build gained {gained:?}"
        ));
    }
    if !plain.is_subset(&chosen) {
        faults.push(format!(
            "the agent lost tools its profile gives: {chosen:?}, not all of {plain:?}"
        ));
    }
    let (of_chosen, of_plain) = scene.helpers_of_both().await;
    faults.extend(the_helpers_faults(&of_chosen, &of_plain));
    assert!(faults.is_empty(), "{faults:#?}");
    scene.teardown().await;
}

/// Row: an agent whose row switches the whole built-in family on has the
/// family, and its helper has none of it. The agents' profile has the
/// built-in tools off, on a host that mounts the model switch tool with
/// the family. The agent mounts everything of the family that the agent
/// whose profile has the family mounts: the family's tools, and the model
/// switch tool with them. Both agents delegate with the call's default
/// tooling: the helper of the agent with the family is offered no tool of
/// it, no skill tool and no model switch tool, and what its sibling's
/// helper is offered otherwise.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_builtin_family_a_row_switches_on_is_its_agents_and_its_helper_has_none_of_it() {
    let scene = Scene::new(the_builtin_family()).await;
    let (chosen, _plain) = scene.the_two_agents().await;
    let fitted = scene.mounted(FITTED).await;
    let mut faults = Vec::new();
    let mut with_the_family = the_familys_tools();
    with_the_family.insert(MODEL_SWITCH_TOOL.to_string());
    let missing: Vec<String> = fitted
        .intersection(&with_the_family)
        .filter(|name| !chosen.contains(*name))
        .cloned()
        .collect();
    if !missing.is_empty() {
        faults.push(format!(
            "the agent's build lacks {missing:?} of the family its row switches on"
        ));
    }
    let (of_chosen, of_plain) = scene.helpers_of_both().await;
    faults.extend(the_helpers_faults(&of_chosen, &of_plain));
    assert!(faults.is_empty(), "{faults:#?}");
    scene.teardown().await;
}
