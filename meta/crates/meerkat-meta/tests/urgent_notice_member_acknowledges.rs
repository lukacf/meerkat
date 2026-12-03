#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
//! A member's own model acknowledges an operator's urgent notice, end to
//! end through the gateway on real persistent stores.
//!
//! The host sends a keyed `meta/send` marked urgent to an identity. The
//! member's turn shows the notice with its `Delivery ID` line; the member's
//! model calls `acknowledge_arrival` with the id that line shows; and the
//! host reads `meta/input_facts` of the input it was answered: told, then
//! acknowledged.
//!
//! Nothing here acknowledges for the member: no machine call, no request of
//! any door. The model double reads the id from the notice it is shown, as
//! a model does, and calls the tool the request offers it.

use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meerkat_client::{LlmError, LlmEvent, LlmRequest};
use meerkat_core::types::StopReason;
use meerkat_meta::UnifiedRuntimeBuilder;
use meerkat_meta::identity_first::contracts::{AgentCustomizer, LeaseProvider, TopologyProvider};
use meerkat_meta::identity_first::orchestrator::RestoreOutcome;
use meerkat_meta::identity_first::{
    AgentAddressability, AgentBuildContext, AgentBuildDraft, AgentIdentity, AgentRuntimeServices,
    ContinuityStore, CustomizerError, DurabilityPolicy, DurableAgentSpec,
    IdentityFirstRuntimeContext, IdentityRuntime, IdentityRuntimeConfig, LocalContinuityStore,
    LocalLeaseProvider, ManagedPeerEdge, MobSessionBridge, MutableRosterProvider, SessionBridge,
    TopologyContext, TopologyError,
};
use meerkat_meta::mob_handle_runtime::SessionCreatedContext;
use meerkat_mob::{MobDefinition, ProfileName};
use serde_json::{Value, json};

#[path = "support/llm_usage.rs"]
mod llm_usage;

const WAIT: Duration = Duration::from_secs(30);
const IDENTITY: &str = "personal:alice";
const NOTICE: &str = "Stop the rollout.";
/// The tool the member acknowledges an arrival with.
const ACKNOWLEDGE: &str = "acknowledge_arrival";
/// The id the model's provider gives its one tool call.
const CALL_ID: &str = "call-acknowledge-the-notice";
/// The label a notice shows its id under.
const DELIVERY_ID_LABEL: &str = "Delivery ID: ";

fn spec() -> DurableAgentSpec {
    DurableAgentSpec {
        identity: AgentIdentity::parse(IDENTITY).unwrap(),
        profile: ProfileName::from("personal"),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: Some(meerkat_mob::MobRuntimeMode::TurnDriven),
        backend: None,
        binding: None,
        placement: None,
    }
}

const MOB_TOML: &str = r#"
[mob]
id = "MOB_ID_PLACEHOLDER"

[profiles.personal]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "turn_driven"

[profiles.personal.tools]
comms = true
"#;

fn definition() -> MobDefinition {
    let mob_id = format!("notice-acknowledged-{}", uuid::Uuid::new_v4());
    MobDefinition::from_toml(&MOB_TOML.replace("MOB_ID_PLACEHOLDER", &mob_id))
        .expect("parse the mob definition")
}

struct EmptyTopology;
#[async_trait]
impl TopologyProvider for EmptyTopology {
    async fn compute_edges(
        &self,
        _target_identities: &[AgentIdentity],
        _context: &TopologyContext,
    ) -> Result<Vec<ManagedPeerEdge>, TopologyError> {
        Ok(vec![])
    }
}

struct NoopCustomizer;
#[async_trait]
impl AgentCustomizer for NoopCustomizer {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        _draft: &mut AgentBuildDraft,
    ) -> Result<(), CustomizerError> {
        Ok(())
    }
    async fn after_create(
        &self,
        _identity: &AgentIdentity,
        _session_id: &meerkat_core::types::SessionId,
        _context: &SessionCreatedContext,
    ) -> Result<(), CustomizerError> {
        Ok(())
    }
}

/// A point of the member's turn that the row stops the model at and lets
/// go, so it can read the host's facts at that point.
#[derive(Default)]
struct Gate {
    entered: tokio::sync::Notify,
    released: tokio::sync::Notify,
}

impl Gate {
    /// The model's side: say the point is reached and wait to be let go.
    async fn pass(&self) {
        self.entered.notify_one();
        self.released.notified().await;
    }

    /// The row's side: whether the model reached the point in time.
    async fn entered(&self) -> bool {
        tokio::time::timeout(WAIT, self.entered.notified())
            .await
            .is_ok()
    }

    /// The row's side: let the model go on from the point.
    fn release(&self) {
        self.released.notify_one();
    }
}

/// What the model double saw and did.
#[derive(Clone, Default)]
struct Seen {
    /// The tools the request that showed the notice offered.
    offered: Vec<String>,
    /// The ids the model called the acknowledgement tool with, one a call.
    called_with: Vec<String>,
    /// The message that brought the call's result back to the model.
    result: Option<String>,
}

/// A model that acknowledges a notice it is shown: when its messages show a
/// `Delivery ID` line, it has not called yet and the request offers
/// `acknowledge_arrival`, it calls the tool with the id the newest such
/// line shows; when its newest message is that call's result, it answers in
/// text and ends its turn. It answers anything else in text.
#[derive(Clone, Default)]
struct AcknowledgingModel {
    seen: Arc<Mutex<Seen>>,
    /// Stopped at before the model answers the request that shows the notice.
    before_the_call: Arc<Gate>,
    /// Stopped at before the model answers the request that holds the call's
    /// result.
    after_the_result: Arc<Gate>,
}

impl AcknowledgingModel {
    fn seen(&self) -> Seen {
        self.seen.lock().unwrap().clone()
    }
}

/// The id a message shows on its `Delivery ID` line, read from the
/// message's JSON.
fn shown_delivery_id(message: &str) -> Option<String> {
    let (_, after) = message.split_once(DELIVERY_ID_LABEL)?;
    let id: String = after
        .chars()
        .take_while(|c| c.is_ascii_hexdigit() || *c == '-')
        .collect();
    (!id.is_empty()).then_some(id)
}

enum Step {
    /// The messages show a notice not yet answered: its id, and whether
    /// the tool is offered.
    ShownTheNotice {
        id: String,
        offered: bool,
    },
    /// The newest message holds the result of the model's call.
    ReadsTheResult,
    Other,
}

impl meerkat_client::LlmClient for AcknowledgingModel {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
        let messages: Vec<String> = request
            .messages
            .iter()
            .map(|message| serde_json::to_string(message).expect("a message serializes"))
            .collect();
        // The notice's line is its own entry before the host's text, so the
        // newest entry that shows a line is looked for, newest first.
        let step = if let Some(result) = messages.last().filter(|m| m.contains(CALL_ID)) {
            self.seen.lock().unwrap().result = Some(result.clone());
            Step::ReadsTheResult
        } else if messages.iter().any(|m| m.contains(CALL_ID)) {
            Step::Other
        } else if let Some(id) = messages.iter().rev().find_map(|m| shown_delivery_id(m)) {
            let offered: Vec<String> = request
                .tools
                .iter()
                .map(|tool| tool.name.to_string())
                .collect();
            let is_offered = offered.iter().any(|name| name == ACKNOWLEDGE);
            let mut seen = self.seen.lock().unwrap();
            seen.offered = offered;
            if is_offered {
                seen.called_with.push(id.clone());
            }
            Step::ShownTheNotice {
                id,
                offered: is_offered,
            }
        } else {
            Step::Other
        };
        let calls = matches!(step, Step::ShownTheNotice { offered: true, .. });
        let [usage, done] = llm_usage::usage_then_done(
            request,
            meerkat::Provider::OpenAI,
            if calls {
                StopReason::ToolUse
            } else {
                StopReason::EndTurn
            },
        );
        let before_the_call = Arc::clone(&self.before_the_call);
        let after_the_result = Arc::clone(&self.after_the_result);
        Box::pin(async_stream::stream! {
            match step {
                Step::ShownTheNotice { id, offered } => {
                    before_the_call.pass().await;
                    if offered {
                        yield Ok(LlmEvent::ToolCallComplete {
                            id: CALL_ID.to_string(),
                            name: ACKNOWLEDGE.to_string(),
                            args: json!({"delivery_id": id}),
                            meta: None,
                        });
                    } else {
                        yield Ok(LlmEvent::TextDelta {
                            delta: "I have no tool to acknowledge it with.".to_string(),
                            meta: None,
                        });
                    }
                }
                Step::ReadsTheResult => {
                    after_the_result.pass().await;
                    yield Ok(LlmEvent::TextDelta {
                        delta: "Acknowledged.".to_string(),
                        meta: None,
                    });
                }
                Step::Other => {
                    yield Ok(LlmEvent::TextDelta { delta: "ok".to_string(), meta: None });
                }
            }
            yield Ok(usage);
            yield Ok(done);
        })
    }

    fn provider(&self) -> meerkat::Provider {
        meerkat::Provider::OpenAI
    }

    fn health_check<'life0, 'async_trait>(
        &'life0 self,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<(), LlmError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async { Ok(()) })
    }
}

/// One boot of the gateway over `state_path`: the unified runtime, its
/// identity runtime and the RPC context, with the identity restored.
struct Boot {
    unified: meerkat_meta::UnifiedRuntime,
    ctx: meerkat_meta::rpc::IdentityFirstContext,
}

impl Boot {
    async fn start(state_path: &std::path::Path, model: &AcknowledgingModel) -> Self {
        let definition = definition();
        let specs = vec![spec()];
        let mut unified = UnifiedRuntimeBuilder::default()
            .definition(definition.clone())
            .persistent_state(state_path)
            .comms(true)
            .default_llm_client(Arc::new(model.clone()))
            .build()
            .await
            .expect("build UnifiedRuntime");
        let identity_rt = Self::identity_runtime(&unified, state_path);
        let context = Arc::new(IdentityFirstRuntimeContext::new(
            identity_rt,
            Arc::new(MutableRosterProvider::new(specs.clone())),
            Some(Arc::new(EmptyTopology) as Arc<dyn TopologyProvider>),
            Some(Arc::new(NoopCustomizer) as Arc<dyn AgentCustomizer>),
            Some(definition.clone()),
        ));
        let result = unified
            .install_and_bootstrap_identity_first_context(context, &specs)
            .await
            .expect("install and restore the identity-first runtime");
        for spec in &specs {
            assert!(
                matches!(
                    result.outcomes.get(&spec.identity),
                    Some(RestoreOutcome::Created { .. } | RestoreOutcome::Resumed { .. })
                ),
                "{:?}",
                result.outcomes
            );
        }
        let ctx = meerkat_meta::rpc::IdentityFirstContext {
            runtime: unified
                .identity_runtime()
                .expect("identity runtime installed"),
            roster_provider: Arc::new(MutableRosterProvider::new(specs)),
            topology_provider: None,
            customizer: None,
            agent_memory_provider: None,
            mob_definition: Some(definition),
            transcript_edit_service: None,
            compaction_floors: None,
        };
        Self { unified, ctx }
    }

    fn identity_runtime(
        unified: &meerkat_meta::UnifiedRuntime,
        state_path: &std::path::Path,
    ) -> Arc<IdentityRuntime> {
        let bridge: Arc<dyn SessionBridge> = Arc::new(MobSessionBridge::with_session_service(
            unified.mob_handle(),
            unified
                .mob_runtime()
                .session_service()
                .cloned()
                .expect("the persistent runtime has a session service"),
        ));
        let store = Arc::new(
            LocalContinuityStore::open(state_path.join("continuity.db")).expect("continuity store"),
        );
        Arc::new(
            IdentityRuntime::new(IdentityRuntimeConfig {
                continuity_store: store as Arc<dyn ContinuityStore>,
                lease_provider: Arc::new(LocalLeaseProvider::new()) as Arc<dyn LeaseProvider>,
                runtime_instance_id: "notice-acknowledged".to_string(),
                has_runtime_store: true,
                durability_policy: DurabilityPolicy::SyncWriteThrough,
                bridge: Some(bridge),
                default_timeout: None,
            })
            .with_runtime_services(AgentRuntimeServices::new(unified.mob_handle())),
        )
    }

    /// One JSON-RPC call; the whole reply.
    async fn call(&self, method: &str, params: Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let reply = meerkat_meta::rpc::handle_unified_rpc_json(
            &self.unified,
            &request.to_string(),
            WAIT,
            None,
            Some(&self.ctx),
        )
        .await;
        serde_json::from_str(&reply).expect("json-rpc reply")
    }

    /// One JSON-RPC call that must succeed; its result.
    async fn rpc(&self, method: &str, params: Value) -> Value {
        let reply = self.call(method, params).await;
        assert!(reply.get("error").is_none(), "{method} failed: {reply}");
        reply["result"].clone()
    }

    /// `meta/send` of `params`, replayed until its status is `admitted`;
    /// the admitted pair (session id and input id).
    async fn send_until_admitted(&self, params: Value) -> Value {
        tokio::time::timeout(WAIT, async {
            loop {
                let result = self.rpc("meta/send", params.clone()).await;
                if result["continuation"]["status"]["state"] == json!("admitted") {
                    break result["continuation"]["status"].clone();
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("the send is admitted")
    }

    /// `meta/send_status` of an admitted pair until its input is terminal.
    async fn status_until_terminal(&self, pair: &Value) {
        tokio::time::timeout(WAIT, async {
            loop {
                let read = self.rpc("meta/send_status", pair_params(pair)).await;
                if read["state"]["terminal_outcome"].is_string() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("the input reaches a terminal state");
    }

    /// The `facts` of one `meta/input_facts` of an admitted pair, which
    /// must be an answer that holds the facts and nothing beside them.
    async fn input_facts(&self, pair: &Value) -> Value {
        let result = self.rpc("meta/input_facts", pair_params(pair)).await;
        let members: Vec<&str> = result
            .as_object()
            .expect("meta/input_facts answers an object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            members,
            vec!["facts"],
            "the answer holds the facts and nothing else: {result}"
        );
        result["facts"].clone()
    }

    async fn shutdown(self) {
        self.unified.shutdown().await;
    }
}

/// The parameters `meta/send_status` and `meta/input_facts` read an admitted
/// pair of [`IDENTITY`] with.
fn pair_params(pair: &Value) -> Value {
    json!({
        "identity": IDENTITY,
        "session_id": pair["session_id"],
        "input_id": pair["input_id"],
    })
}

/// The time a fact carries, which must be an RFC 3339 time.
fn fact_time(fact: &Value) -> chrono::DateTime<chrono::FixedOffset> {
    chrono::DateTime::parse_from_rfc3339(fact["at"].as_str().expect("the fact carries its time"))
        .expect("the fact's time is RFC 3339")
}

/// The host sends an urgent notice; the member's turn shows it to the
/// member's model with its `Delivery ID` line; the model calls
/// `acknowledge_arrival` with the id that line shows, which is the input id
/// the host was answered; the call answers `arrival_acknowledged` inside
/// the turn; and `meta/input_facts` of that input reads waiting and not
/// acknowledged before the call, told and acknowledged once the call has
/// answered, the acknowledgement not before the telling, and the same facts
/// after the turn has ended. The model calls the tool once and nothing else
/// acknowledges for the member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_model_acknowledges_an_urgent_notice_with_its_tool_end_to_end() {
    let temp = tempfile::TempDir::new().unwrap();
    let model = AcknowledgingModel::default();
    let boot = Boot::start(&temp.path().join("state"), &model).await;

    let pair = boot
        .send_until_admitted(json!({
            "identity": IDENTITY,
            "content": NOTICE,
            "idempotency_key": "urgent-model-acknowledges-1",
            "notice": "urgent",
        }))
        .await;

    // Everything is read first and judged once both points are let go, so a
    // failed row holds no turn open.
    let shown = model.before_the_call.entered().await;
    let read_before_the_call = boot.input_facts(&pair).await;
    model.before_the_call.release();
    let answered = model.after_the_result.entered().await;
    let read_after_the_call = boot.input_facts(&pair).await;
    model.after_the_result.release();
    let seen = model.seen();

    assert!(
        shown,
        "the member's turn shows its model the notice with a Delivery ID line"
    );
    assert!(
        seen.offered.iter().any(|name| name == ACKNOWLEDGE),
        "the member's model is offered {ACKNOWLEDGE}: {:?}",
        seen.offered
    );
    assert_eq!(
        seen.called_with,
        vec![
            pair["input_id"]
                .as_str()
                .expect("the pair's input id")
                .to_string()
        ],
        "the model calls the tool once, with the id the notice shows, which is the input id the \
         host was answered"
    );
    assert!(
        answered,
        "the call's result comes back to the model inside the turn"
    );
    let result = seen
        .result
        .expect("the message that holds the call's result");
    assert!(
        result.contains("arrival_acknowledged"),
        "the member's call answers arrival_acknowledged: {result}"
    );
    assert_eq!(
        read_before_the_call,
        json!({
            "notice": {"state": "waiting"},
            "acknowledged": {"state": "not_acknowledged"},
        }),
        "before the model has answered, nobody was told and nothing is acknowledged"
    );
    assert_eq!(
        read_after_the_call,
        json!({
            "notice": {"state": "told", "at": read_after_the_call["notice"]["at"]},
            "acknowledged": {
                "state": "acknowledged",
                "at": read_after_the_call["acknowledged"]["at"],
            },
        }),
        "the model's call reads told and acknowledged, inside the turn"
    );
    assert!(
        fact_time(&read_after_the_call["acknowledged"])
            >= fact_time(&read_after_the_call["notice"]),
        "the acknowledgement is not before the telling: {read_after_the_call}"
    );

    boot.status_until_terminal(&pair).await;
    assert_eq!(
        boot.input_facts(&pair).await,
        read_after_the_call,
        "the facts stand once the turn has ended, the first times with them"
    );
    assert_eq!(
        model.seen().called_with.len(),
        1,
        "the model acknowledged once"
    );
    boot.shutdown().await;
}
