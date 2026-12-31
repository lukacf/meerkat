//! A read-only mob member and the WorkGraph ledger, end to end.
//!
//! A member is read-only by its profile (`tools.read_only`) or by the tool
//! access policy of its spawn. Read-only intent admits a call only for a
//! positive read-only declaration of the tools that own it, so what such a
//! member may do with the WorkGraph tools is what those tools declare. The
//! rows build the member through a real factory in a real mob, have its
//! model make WorkGraph calls in a turn, and read each call's result from
//! the turn's events: a call that only reads is answered, a call that
//! writes comes back as an ordinary `access_denied` result and nothing is
//! written. A member with neither restriction makes the same calls and its
//! write is taken.
//!
//! What these rows leave out. The responsibility register's tools: a mob
//! gives them to its members only where its host asks for them
//! (`MobBuilder::with_member_work_register_tools`), and this mob's host does
//! not, so the two register reads are held by the WorkGraph crate's own rows
//! alone. An agent placed on another host: its work order tools are
//! forwarded to the controlling host by a dispatcher of its own, which these
//! rows do not build.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use meerkat::{AgentFactory, Config, FactoryAgentBuilder, PersistentSessionService};
use meerkat_client::{LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
use meerkat_core::ops::ToolAccessPolicy;
use meerkat_core::types::HandlingMode;
use meerkat_core::{AgentEvent, Message};
use meerkat_mob::{
    AgentIdentity, MemberTurnOptions, MobBuilder, MobDefinition, MobId, MobRuntimeMode, MobStorage,
    Profile, ProfileBinding, ProfileName, SpawnMemberSpec, ToolConfig,
};
use serde_json::{Value, json};

const STEP: Duration = Duration::from_secs(30);

/// The WorkGraph calls that only read which a member's model makes: one of
/// the item tools, the hosted status read, and one of the work order tools.
const READS: [&str; 3] = [
    "workgraph_list",
    "workgraph_wait_status",
    "workgraph_order_pending",
];

/// The WorkGraph calls that write which a member's model makes: one of the
/// item tools and one of the work order tools.
const WRITES: [&str; 2] = ["workgraph_create", "workgraph_order_offer"];

/// The arguments the model gives `name`.
fn arguments_of(name: &str) -> Value {
    match name {
        "workgraph_create" => json!({ "title": "an item a member asks for" }),
        "workgraph_order_offer" => json!({
            "kind": "assign",
            "acceptor": { "kind": "local", "key": { "kind": "principal", "id": "nobody" } },
            "subject": { "proposed": { "title": "work a member offers" } },
            "input_key": "offer-1",
        }),
        _ => json!({}),
    }
}

/// A model that makes the three reads and the two writes in its first
/// request, and ends the turn in the request that carries their results.
struct LedgerCallsClient;

#[async_trait::async_trait]
impl LlmClient for LedgerCallsClient {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> std::pin::Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>>
    {
        let has_tool_result = request
            .messages
            .iter()
            .any(|message| matches!(message, Message::ToolResults { .. }));
        let (mut events, stop) = if has_tool_result {
            (
                vec![LlmEvent::TextDelta {
                    delta: "done".to_string(),
                    meta: None,
                }],
                meerkat_core::StopReason::EndTurn,
            )
        } else {
            (
                READS
                    .iter()
                    .chain(WRITES.iter())
                    .map(|name| LlmEvent::ToolCallComplete {
                        id: format!("call-{name}"),
                        name: (*name).to_string(),
                        args: arguments_of(name),
                        meta: None,
                    })
                    .collect(),
                meerkat_core::StopReason::ToolUse,
            )
        };
        events.push(LlmEvent::UsageUpdate {
            usage: meerkat_core::TurnUsage::host_declared(
                meerkat_core::Provider::OpenAI,
                &request.model,
                meerkat_core::Usage::default(),
            ),
        });
        events.push(LlmEvent::Done {
            outcome: LlmDoneOutcome::success(stop),
        });
        Box::pin(futures::stream::iter(events.into_iter().map(Ok)))
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

async fn build_service(
    root: &Path,
    client: Arc<LedgerCallsClient>,
) -> (
    Arc<PersistentSessionService<FactoryAgentBuilder>>,
    Arc<meerkat_runtime::MeerkatMachine>,
) {
    let (_manifest, persistence) = meerkat::open_realm_persistence_in(
        root,
        "read-only-ledger-realm",
        Some(meerkat_store::RealmBackend::Sqlite),
        Some(meerkat_store::RealmOrigin::Explicit),
    )
    .await
    .expect("open realm persistence");
    let project = root.join("project");
    std::fs::create_dir_all(&project).expect("project dir");
    let factory = AgentFactory::new(root.join("sessions"))
        .runtime_root(root.join("realm"))
        .project_root(&project)
        .builtins(false)
        .comms(true);
    let mut builder = FactoryAgentBuilder::new(factory, Config::default());
    builder.default_llm_client = Some(client);
    meerkat::surface::build_runtime_backed_service_with_default_reconfigure_host(
        builder,
        8,
        persistence,
        root.join("config-state.json"),
    )
    .expect("compose the runtime-backed service")
}

/// A profile whose members have the WorkGraph tools, read-only or not.
fn profile(read_only: bool) -> ProfileBinding {
    ProfileBinding::Inline(Box::new(Profile {
        model_fallback: None,
        model: "gpt-5.5".to_string(),
        provider: None,
        self_hosted_server_id: None,
        auth_binding: None,
        image_generation_provider: None,
        auto_compact_threshold: None,
        resume_overrides: Vec::new(),
        skills: vec![],
        tools: ToolConfig {
            comms: true,
            workgraph: true,
            read_only,
            ..Default::default()
        },
        peer_description: "ledger desk".to_string(),
        external_addressable: true,
        backend: None,
        runtime_mode: MobRuntimeMode::TurnDriven,
        max_inline_peer_notifications: None,
        output_schema: None,
        provider_params: None,
        durable: false,
    }))
}

/// A mob with a `reader` profile, which is read-only, and a `writer`
/// profile, which is not.
fn mob_definition() -> MobDefinition {
    let mut profiles = BTreeMap::new();
    profiles.insert(ProfileName::from("reader"), profile(true));
    profiles.insert(ProfileName::from("writer"), profile(false));
    let mut definition = MobDefinition::explicit(MobId::from(format!(
        "read-only-ledger-{}",
        uuid::Uuid::new_v4().simple()
    )));
    definition.profiles = profiles;
    definition
}

/// What one member's turn showed: each call's result by tool name (whether
/// it is an error result, and its text), and how many items the mob's
/// ledger holds after the turn.
struct Turn {
    results: BTreeMap<String, (bool, String)>,
    items: Option<usize>,
}

impl Turn {
    fn result(&self, name: &str) -> &(bool, String) {
        self.results
            .get(name)
            .unwrap_or_else(|| panic!("the {name} call completed; seen {:?}", self.results.keys()))
    }

    fn assert_answered(&self, name: &str) {
        let (is_error, text) = self.result(name);
        assert!(!is_error, "{name} is answered without a tool error: {text}");
    }

    fn assert_refused_by_the_policy(&self, name: &str) {
        let (is_error, text) = self.result(name);
        assert!(
            *is_error && text.contains("\"error\":\"access_denied\""),
            "{name} comes back as the canonical access_denied result: {text}"
        );
    }
}

/// One member of `profile`, spawned under `policy`, built by the real
/// factory in a real mob whose host serves WorkGraph and the work order
/// tools, takes one turn in which its model makes the five calls.
async fn turn_of(profile: &str, policy: Option<ToolAccessPolicy>) -> Turn {
    let temp = tempfile::tempdir().expect("temp dir");
    let client = Arc::new(LedgerCallsClient);
    let (service, adapter) = build_service(temp.path(), Arc::clone(&client)).await;
    let storage = MobStorage::persistent(temp.path().join("mob.db")).expect("mob storage");
    let definition = mob_definition();
    let host = meerkat::WorkGraphService::new(Arc::new(meerkat::MemoryWorkGraphStore::new()));
    let ledger = meerkat_mob::mob_scoped_workgraph_service(&host, &definition.id)
        .expect("the mob's realm")
        .expect("the mob's WorkGraph service");
    let handle = MobBuilder::new(definition, storage)
        .with_session_service(service.clone())
        .with_runtime_adapter(adapter.clone())
        .with_default_llm_client(client.clone())
        .with_workgraph_service(Some(host))
        .with_member_work_order_tools()
        .create()
        .await
        .expect("create mob");
    let desk = AgentIdentity::from("desk");
    let mut spec = SpawnMemberSpec::new(profile, desk.clone());
    if let Some(policy) = policy {
        spec = spec.with_tool_access_policy(policy);
    }
    handle
        .spawn_spec(spec)
        .await
        .expect("a member with the WorkGraph tools spawns");
    let member = handle.member(&desk).await.expect("member handle");

    let (events_tx, mut events_rx) = tokio::sync::mpsc::channel(256);
    let turn = member
        .start_turn(
            "look at the ledger",
            HandlingMode::Queue,
            MemberTurnOptions::default(),
            Some(events_tx),
        )
        .await
        .expect("start the turn");
    tokio::time::timeout(STEP, turn.wait())
        .await
        .expect("the turn completes")
        .expect("a refused call does not fail the turn");

    // Each call's result is an event of the turn. The mob streams a turn's
    // events as they happen and ends them with the run's terminal event; it
    // does not say that every event is in the channel when the turn's
    // completion is answered. So the row reads up to the terminal event, or
    // to the channel's close, and stands on nothing the channel holds at one
    // moment.
    let mut results = BTreeMap::new();
    loop {
        let event = tokio::time::timeout(STEP, events_rx.recv())
            .await
            .expect("the turn's events end with the run's terminal event");
        let Some(envelope) = event else {
            break;
        };
        match envelope.payload {
            AgentEvent::ToolResultReceived {
                name,
                is_error,
                content,
                ..
            } => {
                results.insert(
                    name,
                    (is_error, meerkat_core::types::text_content(&content)),
                );
            }
            AgentEvent::RunCompleted { .. } | AgentEvent::RunFailed { .. } => break,
            _ => {}
        }
    }
    let items =
        meerkat::handle_unscoped_workgraph_tools_call(&ledger, "workgraph_list", &json!({}))
            .await
            .expect("the host lists the mob's items")["items"]
            .as_array()
            .map(Vec::len);
    Turn { results, items }
}

/// What a read-only member's turn must show, by its profile or by its
/// spawn's policy.
fn assert_reads_answered_and_writes_refused(turn: &Turn) {
    for name in READS {
        turn.assert_answered(name);
    }
    for name in WRITES {
        turn.assert_refused_by_the_policy(name);
    }
    assert_eq!(turn.items, Some(0), "no refused write wrote an item");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_of_a_read_only_profile_reads_the_ledger_and_is_refused_a_write() {
    let turn = turn_of("reader", None).await;
    assert_reads_answered_and_writes_refused(&turn);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_spawned_under_a_read_only_policy_reads_the_ledger_and_is_refused_a_write() {
    let turn = turn_of("writer", Some(ToolAccessPolicy::ReadOnly)).await;
    assert_reads_answered_and_writes_refused(&turn);
}

/// The control: a member with neither restriction makes the same calls. Its
/// reads are answered as the read-only member's are, its item write is
/// taken and listed, and the policy answers none of its calls.
#[tokio::test(flavor = "multi_thread")]
async fn a_member_with_no_restriction_makes_the_same_calls_and_its_write_is_taken() {
    let turn = turn_of("writer", None).await;
    for name in READS {
        turn.assert_answered(name);
    }
    turn.assert_answered("workgraph_create");
    assert_eq!(turn.items, Some(1), "the item write is listed");
    for name in WRITES {
        let (_, text) = turn.result(name);
        assert!(
            !text.contains("access_denied"),
            "no policy answers {name}: {text}"
        );
    }
}
