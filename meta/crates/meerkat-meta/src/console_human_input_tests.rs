#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crate::test_state_directory::{
    close_mob_state, close_state_directory, new_state_directory, shutdown_runtime,
};

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_client::{LlmClient, LlmError, LlmEvent, LlmRequest};
use meerkat_core::skills::{SkillKey, SkillName, SkillRef, SourceUuid};
use meerkat_core::types::{HandlingMode, TranscriptUserRole};
use meerkat_core::{ContentInput, Message, Provider, SessionId};
use meerkat_mob::{MobDefinition, MobDeliveryIdentity, WorkOrigin, WorkSpec};
use serde_json::json;

use crate::console_aggregator::{
    AllowAllConsoleVisibilityPolicy, ConsoleFrame, ConsoleFrameSourceKind, ConsoleFrameStatus,
    ConsoleInteractionAccepted, ConsoleSendRequest, ConsoleTimelineQuery, MetaConsoleAggregator,
};
use crate::identity_first::agent_memory::{
    AgentMemoryConfig, AgentMemoryError, AgentMemoryPerTurnInjection, AgentMemoryProvider,
    AgentMemoryRecallRequest, AgentMemoryRecord, AgentMemoryRuntimeInjector,
};
use crate::identity_first::bridge::{HostHumanInputError, MobSessionBridge};
use crate::identity_first::orchestrator::restore_flow;
use crate::identity_first::*;
use crate::unified_runtime::{ConsoleEventStore, UnifiedRuntime, UnifiedRuntimeBuilder};

const WAIT: Duration = Duration::from_secs(30);
const HUMAN: &str = "CURRENT_VALUE is cobalt; remember my exact choice.";

#[derive(Clone)]
struct RecordingClient {
    requests: Arc<Mutex<Vec<LlmRequest>>>,
    gate: tokio::sync::watch::Sender<bool>,
    /// How many model requests this client has seen, to wait on one.
    seen: tokio::sync::watch::Sender<usize>,
}

impl RecordingClient {
    fn new() -> Self {
        Self {
            requests: Arc::default(),
            gate: tokio::sync::watch::channel(true).0,
            seen: tokio::sync::watch::channel(0).0,
        }
    }
}

#[async_trait::async_trait]
impl LlmClient for RecordingClient {
    fn project_replay_messages(&self, messages: &[Message]) -> Result<Vec<Message>, LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(&'a self, request: &'a LlmRequest) -> meerkat_client::types::LlmStream<'a> {
        self.requests.lock().unwrap().push(request.clone());
        self.seen.send_modify(|count| *count += 1);
        let mut gate = self.gate.subscribe();
        Box::pin(async_stream::try_stream! {
            while !*gate.borrow_and_update() {
                gate.changed().await.unwrap();
            }
            yield LlmEvent::TextDelta { delta: "Your choice is cobalt.".to_string(), meta: None };
            yield LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    Provider::OpenAI, &request.model, meerkat_core::Usage::default(),
                ),
            };
            yield LlmEvent::Done {
                outcome: meerkat_client::LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            };
        })
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }
    async fn health_check(&self) -> Result<(), LlmError> {
        Ok(())
    }
}

struct Harness {
    unified: UnifiedRuntime,
    identity_runtime: Arc<IdentityRuntime>,
    bridge: Arc<MobSessionBridge>,
    aggregator: MetaConsoleAggregator,
    identity: AgentIdentity,
    runtime_id: AgentRuntimeId,
    session_id: SessionId,
    client: RecordingClient,
    _state: tempfile::TempDir,
}

impl Harness {
    async fn new(budget: Duration) -> Self {
        Self::with_kickoff(budget, false).await
    }

    async fn with_kickoff(budget: Duration, kickoff: bool) -> Self {
        Self::build(budget, kickoff, None).await
    }

    async fn with_meerkat_config(config: meerkat::Config) -> Self {
        Self::build(WAIT, false, Some(config)).await
    }

    async fn build(budget: Duration, kickoff: bool, config: Option<meerkat::Config>) -> Self {
        let state = new_state_directory().unwrap();
        let client = RecordingClient::new();
        let builder = match config {
            Some(config) => UnifiedRuntimeBuilder::default().meerkat_config(config),
            None => UnifiedRuntimeBuilder::default(),
        };
        let unified = builder
            .definition(
                MobDefinition::from_toml(&format!(
                    r#"
[mob]
id = "console-human-{}"
[profiles.human]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "autonomous_host"
[profiles.human.tools]
comms = true
"#,
                    uuid::Uuid::new_v4()
                ))
                .unwrap(),
            )
            .persistent_state(state.path())
            .comms(true)
            .default_llm_client(Arc::new(client.clone()))
            .build()
            .await
            .unwrap();
        let bridge = Arc::new(
            MobSessionBridge::with_session_service(
                unified.mob_handle(),
                unified.mob_runtime().session_service().cloned().unwrap(),
            )
            .with_actor_admission_budget(budget),
        );
        let identity_runtime = Arc::new(
            IdentityRuntime::new(IdentityRuntimeConfig {
                continuity_store: Arc::new(LocalContinuityStore::in_memory().unwrap()),
                lease_provider: Arc::new(LocalLeaseProvider::new()),
                runtime_instance_id: "human-test".to_string(),
                has_runtime_store: true,
                durability_policy: DurabilityPolicy::SyncWriteThrough,
                bridge: Some(bridge.clone()),
                default_timeout: None,
            })
            .with_runtime_services(AgentRuntimeServices::new(unified.mob_handle())),
        );
        let identity = AgentIdentity::parse("human").unwrap();
        let spec = DurableAgentSpec {
            identity: identity.clone(),
            profile: "human".into(),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: kickoff.then(|| "fixture kickoff".into()),
            runtime_mode_override: Some(meerkat_mob::MobRuntimeMode::AutonomousHost),
            backend: None,
            binding: None,
            placement: None,
        };
        restore_flow(&identity_runtime, &[spec], None, None)
            .await
            .unwrap();
        let status = identity_runtime.status(&identity).await.unwrap();
        if kickoff {
            // Read the kickoff phase from the roster (a plain actor read), not
            // through member_status: a member-status read joins the member's
            // status observation, and back-to-back observations can hold the
            // kickoff turn off (meerkat #1226). Roster reads never do.
            let member_id = crate::member_comms_id::mob_member_id(identity.as_str());
            tokio::time::timeout(WAIT, async {
                loop {
                    let entry = unified.mob_handle().get_member(&member_id).await.unwrap();
                    if entry
                        .as_ref()
                        .and_then(|entry| entry.kickoff.as_ref())
                        .is_some_and(|kickoff| {
                            kickoff.phase == meerkat_mob::MobMemberKickoffPhase::Started
                        })
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        } else if unified
            .mob_handle()
            .get_member(&crate::member_comms_id::mob_member_id(identity.as_str()))
            .await
            .unwrap()
            .is_some_and(|entry| entry.kickoff.is_some())
        {
            // The member is an autonomous host, so Core runs its spawn kickoff
            // (Core's own spawn prompt) on its own schedule, and that turn can
            // reach the model at any point of a row. Wait for its model request,
            // then start the row with an empty request log: a row's checks see
            // only what the row itself caused.
            let mut seen = client.seen.subscribe();
            tokio::time::timeout(WAIT, seen.wait_for(|count| *count > 0))
                .await
                .expect("the member's spawn kickoff reached the model")
                .expect("the recording client is alive");
            client.requests.lock().unwrap().clear();
        }
        let aggregator = MetaConsoleAggregator::in_memory();
        aggregator.register_runtime_handles_with_policy(
            "human",
            "",
            unified.mob_runtime().clone(),
            Some(identity_runtime.clone()),
            ConsoleEventStore::new(),
            Arc::new(AllowAllConsoleVisibilityPolicy),
        );
        Self {
            unified,
            identity_runtime,
            bridge,
            aggregator,
            identity,
            runtime_id: status.agent_runtime_id.unwrap(),
            session_id: status.session_id.unwrap(),
            client,
            _state: state,
        }
    }

    fn request(&self, key: &str, content: &str) -> ConsoleSendRequest {
        ConsoleSendRequest {
            identity: self.identity.to_string(),
            content: json!(content),
            origin: "console".to_string(),
            idempotency_key: key.to_string(),
            handling_mode: None,
            origin_kind: None,
            skill_refs: Vec::new(),
        }
    }

    async fn send(
        &self,
        request: ConsoleSendRequest,
    ) -> Result<ConsoleInteractionAccepted, crate::console_aggregator::ConsoleSendError> {
        super::console_send_identity_first(
            &self.aggregator,
            self.identity_runtime.clone(),
            None,
            request,
        )
        .await
    }

    async fn wait_status(
        &self,
        accepted: &ConsoleInteractionAccepted,
        expected: ConsoleFrameStatus,
    ) {
        tokio::time::timeout(WAIT, async {
            loop {
                let page = self
                    .aggregator
                    .query_timeline(ConsoleTimelineQuery {
                        identity: Some(accepted.identity.clone()),
                        ..Default::default()
                    })
                    .await
                    .unwrap();
                if page
                    .frames
                    .iter()
                    .any(|frame| frame.id == accepted.input_frame_id && frame.status == expected)
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("console dispatch status");
    }

    async fn finish_human(&self, accepted: &ConsoleInteractionAccepted, content: &str) {
        self.finish_human_with_mode(accepted, content, HandlingMode::Queue)
            .await;
    }

    async fn finish_human_with_mode(
        &self,
        accepted: &ConsoleInteractionAccepted,
        content: &str,
        mode: HandlingMode,
    ) {
        self.finish_human_with_context(accepted, content, mode, Vec::new())
            .await;
    }

    async fn finish_human_with_context(
        &self,
        accepted: &ConsoleInteractionAccepted,
        content: &str,
        mode: HandlingMode,
        injected_context: Vec<ContentInput>,
    ) {
        self.finish_human_turn(accepted, content, mode, injected_context, None)
            .await;
    }

    /// [`Self::finish_human`] for a send that carried `requester` to the
    /// agent's run: the replay names the same requester, which the original
    /// input's replay identity holds.
    async fn finish_human_for(
        &self,
        accepted: &ConsoleInteractionAccepted,
        content: &str,
        requester: Option<&meerkat_core::PrincipalRef>,
    ) {
        self.finish_human_turn(
            accepted,
            content,
            HandlingMode::Queue,
            Vec::new(),
            requester,
        )
        .await;
    }

    async fn finish_human_turn(
        &self,
        accepted: &ConsoleInteractionAccepted,
        content: &str,
        mode: HandlingMode,
        injected_context: Vec<ContentInput>,
        requester: Option<&meerkat_core::PrincipalRef>,
    ) {
        self.wait_status(accepted, ConsoleFrameStatus::Delivered)
            .await;
        let handle = self.unified.mob_handle();
        let member = handle
            .get_member(&crate::member_comms_id::mob_member_id(&accepted.identity))
            .await
            .unwrap()
            .unwrap();
        let interaction = accepted.interaction_id.parse::<uuid::Uuid>().unwrap();
        let mut spec = WorkSpec::new(content, WorkOrigin::Internal)
            .with_injected_context(injected_context)
            .with_interaction_id(meerkat_core::interaction::InteractionId(interaction));
        if let Some(requester) = requester {
            spec = spec.with_requester(requester.clone());
        }
        let turn = handle
            .start_host_human_input_bounded(
                member.agent_runtime_id,
                member.fence_token,
                spec,
                mode,
                MobDeliveryIdentity::new(&accepted.input_frame_id, interaction.to_string())
                    .unwrap(),
                std::time::Instant::now() + WAIT,
            )
            .await
            .unwrap();
        tokio::time::timeout(WAIT, turn.wait())
            .await
            .unwrap()
            .unwrap();
    }

    /// Observe the exact console turn to completion by replaying its
    /// delivery identity with the SAME selected skills (a changed selection
    /// would be an idempotency conflict, not a replay).
    async fn finish_human_with_skills(
        &self,
        accepted: &ConsoleInteractionAccepted,
        content: &str,
        skills: Vec<SkillKey>,
    ) {
        self.wait_status(accepted, ConsoleFrameStatus::Delivered)
            .await;
        let handle = self.unified.mob_handle();
        let member = handle
            .get_member(&crate::member_comms_id::mob_member_id(&accepted.identity))
            .await
            .unwrap()
            .unwrap();
        let interaction = accepted.interaction_id.parse::<uuid::Uuid>().unwrap();
        let spec = WorkSpec::new(content, WorkOrigin::Internal)
            .with_interaction_id(meerkat_core::interaction::InteractionId(interaction));
        let turn = handle
            .start_host_human_input_with_options_bounded(
                member.agent_runtime_id,
                member.fence_token,
                spec,
                HandlingMode::Queue,
                meerkat_mob::MemberTurnOptions::new().with_skill_references(skills),
                MobDeliveryIdentity::new(&accepted.input_frame_id, interaction.to_string())
                    .unwrap(),
                std::time::Instant::now() + WAIT,
            )
            .await
            .unwrap();
        tokio::time::timeout(WAIT, turn.wait())
            .await
            .unwrap()
            .unwrap();
    }

    /// The ids and statuses of the console inputs reserved for `identity`:
    /// the `user_input` frames its sends made. A timeline read can start a
    /// session-history backfill, which projects the member's committed user
    /// messages (its spawn kickoff among them) as `user_input` frames of
    /// their own, landing at any later read; those are no console input.
    async fn reserved_inputs(&self, identity: &str) -> Vec<(String, ConsoleFrameStatus)> {
        self.aggregator
            .query_timeline(ConsoleTimelineQuery {
                identity: Some(identity.to_string()),
                ..Default::default()
            })
            .await
            .unwrap()
            .frames
            .into_iter()
            .filter(|frame| {
                frame.kind == "user_input" && frame.source.kind == ConsoleFrameSourceKind::Send
            })
            .map(|frame| (frame.id, frame.status))
            .collect()
    }

    async fn history(&self) -> Vec<Message> {
        self.unified
            .mob_runtime()
            .read_session_history(&self.session_id.to_string(), 0, None)
            .await
            .unwrap()
            .messages
    }

    async fn stop(self) {
        // Keep the fixture's explicit Stop result. Stop pauses the actor;
        // full shutdown below finishes its work before the state is removed.
        let stopped = self.unified.mob_handle().stop().await;
        // Even when the Stop failed: no further delivery is applied to this
        // mob. This call is synchronous; it does not join delivery work that
        // may already be running.
        self.unified.mob_runtime().stop_runtime_delivery();
        if let Err(error) = stopped {
            panic!("mob stop failed: {error}");
        }
        let released_unified = shutdown_runtime(&self.unified, WAIT).await;
        self.aggregator.unregister_runtime("human");
        tokio::time::timeout(WAIT, self.aggregator.history_backfill_converged())
            .await
            .expect("test console history tasks finish after unregistering");
        let Self {
            unified,
            identity_runtime,
            bridge,
            aggregator,
            _state,
            ..
        } = self;
        drop((unified, identity_runtime, bridge, aggregator));
        released_unified.wait().await;
        close_mob_state(_state, WAIT).await;
    }
}

// The event feed retains both admission and committed transcript evidence.
// A conversation renderer joins their exact interaction; raw-row count is not
// a count of authored human inputs. Check both sources without hiding either.
fn assert_canonical_human_frame(
    frame: &ConsoleFrame,
    accepted: &ConsoleInteractionAccepted,
    session_id: &SessionId,
    canonical: &[Message],
) {
    let matching: Vec<_> = canonical
        .iter()
        .enumerate()
        .filter(|(_, message)| {
            matches!(message,
            Message::User(user)
                if user.transcript_role == TranscriptUserRole::Conversational
                    && user.identity.interaction_id.as_ref().is_some_and(|id|
                        id.0.to_string() == accepted.interaction_id))
        })
        .collect();
    assert_eq!(
        matching.len(),
        1,
        "one committed human input per interaction"
    );
    let (offset, message) = matching[0];
    let Message::User(user) = message else {
        unreachable!()
    };
    assert_eq!(user.text_content(), HUMAN);
    assert_eq!(frame.kind, "user_input");
    assert_eq!(frame.source.kind, ConsoleFrameSourceKind::SessionHistory);
    assert_eq!(
        frame.session_id.as_deref(),
        Some(session_id.to_string().as_str())
    );
    assert_eq!(
        frame.interaction_id.as_deref(),
        Some(accepted.interaction_id.as_str())
    );
    assert_eq!(
        frame.run_id,
        user.identity.run_id.as_ref().map(|id| id.0.to_string())
    );
    assert!(
        frame.run_id.is_some(),
        "committed human input retains its runtime run"
    );
    assert_eq!(
        frame.source.source_cursor,
        Some(format!("{session_id}:{offset}"))
    );
    assert_eq!(
        frame.payload["message"],
        serde_json::to_value(message).unwrap()
    );
    assert_eq!(
        frame.payload["content"],
        serde_json::to_value(&user.content).unwrap()
    );
}

fn assert_human_input_source_pair(
    frames: &[ConsoleFrame],
    accepted: &ConsoleInteractionAccepted,
    session_id: &SessionId,
    canonical: &[Message],
) -> ConsoleFrame {
    let inputs: Vec<_> = frames
        .iter()
        .filter(|frame| frame.kind == "user_input")
        .collect();
    assert_eq!(
        inputs.len(),
        2,
        "exactly one admission and one canonical source: {frames:#?}"
    );
    let reservations: Vec<_> = inputs
        .iter()
        .copied()
        .filter(|frame| frame.source.kind == ConsoleFrameSourceKind::Send)
        .collect();
    assert_eq!(reservations.len(), 1);
    let reserved = reservations[0];
    assert_eq!(reserved.id, accepted.input_frame_id);
    assert_eq!(reserved.cursor, accepted.cursor);
    assert_eq!(
        reserved.session_id.as_deref(),
        Some(session_id.to_string().as_str())
    );
    assert_eq!(
        reserved.interaction_id.as_deref(),
        Some(accepted.interaction_id.as_str())
    );
    assert_eq!(reserved.payload["content"], HUMAN);
    let history: Vec<_> = inputs
        .iter()
        .copied()
        .filter(|frame| frame.source.kind == ConsoleFrameSourceKind::SessionHistory)
        .collect();
    assert_eq!(history.len(), 1);
    assert_canonical_human_frame(history[0], accepted, session_id, canonical);
    history[0].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn console_human_is_canonical_once_and_generic_identity_work_stays_external_event() {
    let h = Harness::new(WAIT).await;
    let request = h.request("canonical", HUMAN);
    let accepted = h.send(request.clone()).await.unwrap();
    h.finish_human(&accepted, HUMAN).await;
    let history = h.history().await;
    let interaction =
        meerkat_core::interaction::InteractionId(accepted.interaction_id.parse().unwrap());
    let users: Vec<_> = history
        .iter()
        .filter_map(|message| match message {
            Message::User(user) if user.identity.interaction_id == Some(interaction) => Some(user),
            _ => None,
        })
        .collect();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].text_content(), HUMAN);
    assert_eq!(users[0].transcript_role, TranscriptUserRole::Conversational);
    assert!(history.iter().any(|message| matches!(message,
        Message::BlockAssistant(answer) if answer.identity.interaction_id == Some(interaction))));

    // A timeout arriving after admission cannot downgrade a delivered send.
    assert!(matches!(
        h.aggregator
            .mark_interaction_delivery_failed(&accepted.input_frame_id)
            .await,
        Err(crate::console_aggregator::ConsoleSendError::State(_))
    ));
    h.wait_status(&accepted, ConsoleFrameStatus::Delivered)
        .await;
    let calls = h.client.requests.lock().unwrap().len();
    let replay = h.send(request.clone()).await.unwrap();
    assert_eq!(replay.input_frame_id, accepted.input_frame_id);
    assert_eq!(h.client.requests.lock().unwrap().len(), calls);
    let mut changed = request;
    changed.content = json!("changed user intent");
    assert!(matches!(
        h.send(changed).await,
        Err(crate::console_aggregator::ConsoleSendError::IdempotencyConflict(_))
    ));

    h.aggregator.refresh_session_history().await.unwrap();
    let page = h
        .aggregator
        .query_timeline(ConsoleTimelineQuery {
            identity: Some(h.identity.to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_human_input_source_pair(&page.frames, &accepted, &h.session_id, &history);

    h.identity_runtime
        .send(
            &h.identity,
            &ContentInput::Text("GENERIC_SYSTEM_WORK".to_string()),
        )
        .await
        .unwrap();
    let generic = tokio::time::timeout(WAIT, async {
        loop {
            let messages = h.history().await;
            if messages.iter().any(|message| {
                matches!(message, Message::SystemNotice(_))
                    && serde_json::to_string(message)
                        .unwrap()
                        .contains("GENERIC_SYSTEM_WORK")
            }) {
                break messages;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(generic.iter().any(|message| {
        matches!(message, Message::SystemNotice(_))
            && serde_json::to_string(message)
                .unwrap()
                .contains("GENERIC_SYSTEM_WORK")
    }));
    assert!(!generic.iter().any(|message|
        matches!(message, Message::User(user) if user.text_content() == "GENERIC_SYSTEM_WORK")));
    h.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn console_human_recall_stays_canonical_context_not_refreshed_or_paged_human_input() {
    const MEMORY: &str = "Recalled reference: the cobalt sample is stored in locker seven.";
    struct RecallProvider;
    #[async_trait::async_trait]
    impl AgentMemoryProvider for RecallProvider {
        async fn recall(
            &self,
            _request: AgentMemoryRecallRequest,
        ) -> Result<Vec<AgentMemoryRecord>, AgentMemoryError> {
            Ok(vec![AgentMemoryRecord {
                memory_id: "cobalt-location".to_string(),
                title: "Cobalt reference".to_string(),
                body: MEMORY.to_string(),
                tags: Vec::new(),
                created_at_ms: 1,
                updated_at_ms: 1,
            }])
        }
    }
    let h = Harness::new(WAIT).await;
    h.identity_runtime
        .set_agent_memory(Some(AgentMemoryRuntimeInjector::new(
            Arc::new(RecallProvider),
            AgentMemoryConfig {
                per_turn_injection: AgentMemoryPerTurnInjection::Budgeted,
                ..Default::default()
            },
        )))
        .await;
    let accepted = h.send(h.request("recall-projection", HUMAN)).await.unwrap();
    let interaction =
        meerkat_core::interaction::InteractionId(accepted.interaction_id.parse().unwrap());
    // Read the exact prepared slot from the real session, not another recall:
    // the completion-bearing replay must match the originally admitted input.
    let injected = tokio::time::timeout(WAIT, async {
        loop {
            let injected: Vec<_> = h
                .history()
                .await
                .into_iter()
                .filter_map(|message| match message {
                    Message::User(user)
                        if user.identity.interaction_id == Some(interaction)
                            && user.transcript_role == TranscriptUserRole::InjectedContext =>
                    {
                        Some(ContentInput::Text(user.text_content()))
                    }
                    _ => None,
                })
                .collect();
            if !injected.is_empty() {
                break injected;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("configured recall must reach the canonical injected-context slot");
    assert!(serde_json::to_string(&injected).unwrap().contains(MEMORY));
    h.finish_human_with_context(&accepted, HUMAN, HandlingMode::Queue, injected)
        .await;

    let canonical = h.history().await;
    let mut retained_canonical = None;
    for _ in 0..2 {
        h.aggregator.refresh_session_history().await.unwrap();
        let full = h
            .aggregator
            .query_timeline(ConsoleTimelineQuery {
                identity: Some(h.identity.to_string()),
                ..Default::default()
            })
            .await
            .unwrap();
        let source =
            assert_human_input_source_pair(&full.frames, &accepted, &h.session_id, &canonical);
        if let Some(previous) = &retained_canonical {
            assert_eq!(
                &source, previous,
                "refresh cannot duplicate or rewrite the canonical row"
            );
        } else {
            retained_canonical = Some(source);
        }
        assert!(
            !serde_json::to_string(&full.frames)
                .unwrap()
                .contains(MEMORY)
        );
    }
    let retained_canonical = retained_canonical.unwrap();
    let mut cursor = accepted.cursor.clone();
    let mut reached_end = false;
    let mut paged_inputs = Vec::new();
    for _ in 0..20 {
        let page = h
            .aggregator
            .query_timeline(ConsoleTimelineQuery {
                identity: Some(h.identity.to_string()),
                after: Some(cursor.clone()),
                limit: 1,
                ..Default::default()
            })
            .await
            .unwrap();
        for frame in page
            .frames
            .iter()
            .filter(|frame| frame.kind == "user_input")
        {
            assert_canonical_human_frame(frame, &accepted, &h.session_id, &canonical);
            assert_eq!(frame, &retained_canonical);
            paged_inputs.push(frame.clone());
        }
        assert!(
            !serde_json::to_string(&page.frames)
                .unwrap()
                .contains(MEMORY)
        );
        let Some(last) = page.frames.last() else {
            reached_end = true;
            break;
        };
        cursor = last.cursor.clone();
    }
    assert!(
        reached_end,
        "bounded pagination must exhaust the transcript"
    );

    assert_eq!(
        paged_inputs,
        vec![retained_canonical],
        "paging retains the committed human row exactly once, without another admission or recall row"
    );

    // A fresh observer has no optimistic reservation to hide behind.
    let history_only = MetaConsoleAggregator::in_memory();
    history_only.register_runtime_handles_with_policy(
        "human",
        "",
        h.unified.mob_runtime().clone(),
        Some(h.identity_runtime.clone()),
        ConsoleEventStore::new(),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    history_only.refresh_session_history().await.unwrap();
    let page = history_only
        .query_timeline(ConsoleTimelineQuery {
            identity: Some(h.identity.to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        page.frames
            .iter()
            .filter(|frame| frame.kind == "user_input")
            .count(),
        1
    );
    assert_canonical_human_frame(
        page.frames
            .iter()
            .find(|frame| frame.kind == "user_input")
            .unwrap(),
        &accepted,
        &h.session_id,
        &canonical,
    );
    assert!(
        !serde_json::to_string(&page.frames)
            .unwrap()
            .contains(MEMORY)
    );

    let canonical = h.history().await;
    assert!(canonical.iter().any(|message| matches!(message,
        Message::User(user) if user.transcript_role == TranscriptUserRole::InjectedContext
            && user.identity.interaction_id == Some(interaction)
            && user.text_content().contains(MEMORY))));
    assert_eq!(canonical.iter().filter(|message| matches!(message,
        Message::User(user) if user.transcript_role == TranscriptUserRole::Conversational
            && user.identity.interaction_id == Some(interaction) && user.text_content() == HUMAN
    )).count(), 1);
    history_only.unregister_runtime("human");
    tokio::time::timeout(WAIT, history_only.history_backfill_converged())
        .await
        .expect("test console history tasks finish after unregistering");
    drop(history_only);
    h.stop().await;
}

/// A person's Console send carries that person's operator memory to the
/// turn's model requests, request-only: the request holds it as injected
/// context, and no transcript row and no timeline frame does. A later send
/// that names no requester carries none of it.
#[tokio::test(flavor = "multi_thread")]
async fn console_person_turn_recalls_their_operator_memory() {
    const ALICE_FACT: &str = "Alice prefers terse status notes";
    const ANONYMOUS: &str = "Second question, sent without a requester.";
    let alice =
        crate::runtime::console_human_principal("https://issuer.example.test", "alice").unwrap();
    let operator = super::person_caller_scope(&alice).unwrap();
    let store_dir = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::memory::SqliteAgentMemoryStore::open(store_dir.path()).unwrap());
    store
        .remember_authored(
            &crate::memory::MemoryScope::Operator {
                realm: "default".to_string(),
                operator: operator.clone(),
            },
            crate::memory::records::NewMemoryRecord {
                kind: crate::memory::MemoryKind::Preference,
                title: ALICE_FACT.to_string(),
                description: String::new(),
                body: format!("{ALICE_FACT}."),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            crate::memory::records::MemoryAuthor::Operator { principal: None },
        )
        .await
        .unwrap();
    let h = Harness::new(WAIT).await;
    h.identity_runtime
        .set_agent_memory(Some(AgentMemoryRuntimeInjector::new(
            store,
            AgentMemoryConfig {
                per_turn_injection: AgentMemoryPerTurnInjection::Budgeted,
                operator_scope: crate::identity_first::AgentMemoryOperatorScope::Provisional,
                ..Default::default()
            },
        )))
        .await;
    let governance = super::ConsoleSendGovernance {
        sender: Some(crate::console_aggregator::ConsoleSender {
            kind: crate::console_aggregator::ConsoleActorKind::Person,
            assurance: crate::console_aggregator::ConsoleActorKind::Person.assurance(),
            display_name: Some("alice@example.test".to_string()),
            caller_scope: operator,
            requester: Some(alice.clone()),
            model_label: None,
        }),
        ..Default::default()
    };
    let accepted = super::console_send_identity_first_governed(
        &h.aggregator,
        h.identity_runtime.clone(),
        None,
        h.request("alice-send", HUMAN),
        &governance,
    )
    .await
    .map_err(super::CheckedConsoleSendError::into_send_error)
    .unwrap();
    h.finish_human_for(&accepted, HUMAN, Some(&alice)).await;
    let alice_requests = std::mem::take(&mut *h.client.requests.lock().unwrap());
    assert!(
        alice_requests
            .iter()
            .any(|request| request_holds_injected_context(request, ALICE_FACT)),
        "the person's turn requests carry their operator memory as injected context: \
         {alice_requests:#?}"
    );
    let history = h.history().await;
    assert!(
        !format!("{history:?}").contains(ALICE_FACT),
        "no transcript row holds the operator memory: {history:#?}"
    );
    let frames = h
        .aggregator
        .query_timeline(ConsoleTimelineQuery {
            identity: Some(h.identity.to_string()),
            ..Default::default()
        })
        .await
        .unwrap()
        .frames;
    assert!(
        !serde_json::to_string(&frames).unwrap().contains(ALICE_FACT),
        "no timeline frame holds the operator memory"
    );

    let anonymous = h
        .send(h.request("anonymous-send", ANONYMOUS))
        .await
        .unwrap();
    h.finish_human(&anonymous, ANONYMOUS).await;
    let anonymous_requests = std::mem::take(&mut *h.client.requests.lock().unwrap());
    assert!(
        anonymous_requests
            .iter()
            .any(|request| format!("{request:?}").contains(ANONYMOUS)),
        "the requester-less send reached the model: {anonymous_requests:#?}"
    );
    assert!(
        !anonymous_requests
            .iter()
            .any(|request| format!("{request:?}").contains(ALICE_FACT)),
        "a send that names no requester carries no operator memory: {anonymous_requests:#?}"
    );
    h.stop().await;
}

/// Whether one of `request`'s messages is injected context holding `text`.
fn request_holds_injected_context(request: &LlmRequest, text: &str) -> bool {
    request.messages.iter().any(|message| {
        matches!(message, Message::User(user)
            if user.transcript_role == TranscriptUserRole::InjectedContext
                && user.text_content().contains(text))
    })
}

/// A store holding one operator fact for `person`, and the runtime
/// injector that recalls it with the operator scope on.
async fn person_operator_memory(
    person: &meerkat_core::PrincipalRef,
    fact: &str,
) -> (AgentMemoryRuntimeInjector, tempfile::TempDir) {
    let operator = super::person_caller_scope(person).unwrap();
    let store_dir = tempfile::tempdir().unwrap();
    let store = Arc::new(crate::memory::SqliteAgentMemoryStore::open(store_dir.path()).unwrap());
    store
        .remember_authored(
            &crate::memory::MemoryScope::Operator {
                realm: "default".to_string(),
                operator,
            },
            crate::memory::records::NewMemoryRecord {
                kind: crate::memory::MemoryKind::Preference,
                title: fact.to_string(),
                description: String::new(),
                body: format!("{fact}."),
                tags: Vec::new(),
                evidence: Vec::new(),
                verification: None,
            },
            crate::memory::records::MemoryAuthor::Operator { principal: None },
        )
        .await
        .unwrap();
    let injector = AgentMemoryRuntimeInjector::new(
        store,
        AgentMemoryConfig {
            per_turn_injection: AgentMemoryPerTurnInjection::Budgeted,
            operator_scope: crate::identity_first::AgentMemoryOperatorScope::Provisional,
            ..Default::default()
        },
    );
    (injector, store_dir)
}

/// A person's Console steer that starts a turn (the member is idle) carries
/// that person's operator memory to the turn's model requests, as their
/// send does.
#[tokio::test(flavor = "multi_thread")]
async fn console_person_steer_that_starts_a_turn_recalls_their_operator_memory() {
    const ALICE_FACT: &str = "Alice prefers terse status notes";
    let alice =
        crate::runtime::console_human_principal("https://issuer.example.test", "alice").unwrap();
    let (injector, _store_dir) = person_operator_memory(&alice, ALICE_FACT).await;
    let h = Harness::new(WAIT).await;
    h.identity_runtime.set_agent_memory(Some(injector)).await;
    // A first turn resolves the member's spawn kickoff (a host human steer
    // is refused while it is unresolved), so Alice's steer finds the member
    // idle and starts a turn of its own.
    const WARM_UP: &str = "Warm-up message without a requester.";
    let warm_up = h.send(h.request("warm-up", WARM_UP)).await.unwrap();
    h.finish_human(&warm_up, WARM_UP).await;
    h.client.requests.lock().unwrap().clear();
    let governance = super::ConsoleSendGovernance {
        sender: Some(crate::console_aggregator::ConsoleSender {
            kind: crate::console_aggregator::ConsoleActorKind::Person,
            assurance: crate::console_aggregator::ConsoleActorKind::Person.assurance(),
            display_name: Some("alice@example.test".to_string()),
            caller_scope: super::person_caller_scope(&alice).unwrap(),
            requester: Some(alice.clone()),
            model_label: None,
        }),
        ..Default::default()
    };
    let request = ConsoleSendRequest {
        handling_mode: Some("steer".to_string()),
        ..h.request("alice-steer", HUMAN)
    };
    let accepted = super::console_send_identity_first_governed(
        &h.aggregator,
        h.identity_runtime.clone(),
        None,
        request,
        &governance,
    )
    .await
    .map_err(super::CheckedConsoleSendError::into_send_error)
    .unwrap();
    h.finish_human_turn(
        &accepted,
        HUMAN,
        HandlingMode::Steer,
        Vec::new(),
        Some(&alice),
    )
    .await;
    let requests = std::mem::take(&mut *h.client.requests.lock().unwrap());
    assert!(
        requests
            .iter()
            .any(|request| request_holds_injected_context(request, ALICE_FACT)),
        "the person's steer that starts a turn carries their operator memory: {requests:#?}"
    );
    assert!(
        !format!("{:?}", h.history().await).contains(ALICE_FACT),
        "no transcript row holds it"
    );
    h.stop().await;
}

/// Meta's rule: only the explicit local host-human lane carries a person's
/// request-only section. The bridge refuses a delivery on any other lane
/// that carries one, typed, before anything is submitted.
#[tokio::test(flavor = "multi_thread")]
async fn request_only_context_rides_only_the_host_human_lane() {
    const SECTION: &str = "a person's operator section";
    let h = Harness::new(WAIT).await;
    let mut delivery = BridgeDelivery::new(
        ContentInput::Text("ordinary work".to_string()),
        HandlingMode::Queue,
    );
    delivery.request_only_context =
        Some(meerkat_core::lifecycle::TurnRequestContext::new(SECTION).unwrap());
    let refused = h.bridge.deliver_admitted(&h.runtime_id, delivery).await;
    assert!(
        matches!(&refused, Err(BridgeError::InvalidInput(detail))
            if detail.contains("only on the local host-human lane")),
        "a request-only section on another lane is refused: {refused:?}"
    );
    assert!(
        !h.client
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|request| format!("{request:?}").contains(SECTION)),
        "nothing carrying the section reached the model"
    );
    h.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn console_human_timeout_replay_preserves_failed_receipt_without_repreparing() {
    let h = Harness::new(Duration::ZERO).await;
    let request = h.request("unknown", HUMAN);
    let accepted = h.send(request.clone()).await.unwrap();
    h.wait_status(&accepted, ConsoleFrameStatus::DeliveryFailed)
        .await;
    let replay = h.send(request).await.unwrap_err();
    let data = super::console_send_error_data(&replay).unwrap();
    assert_eq!(data["kind"], "host_human_input_replay_unavailable");
    assert_eq!(data["input_frame_id"], accepted.input_frame_id);
    assert_eq!(data["execution_fate"], "unknown");
    assert_eq!(data["retry_submitted"], false);
    assert!(h.client.requests.lock().unwrap().is_empty());
    h.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn console_human_lost_admission_observation_does_not_reexecute_committed_work() {
    let h = Harness::new(WAIT).await;
    let request = h.request("lost-response", HUMAN);
    // Split the normal identity-first dispatch at the admission reply.
    // Keep the claim while the runtime admits the input, but let only the
    // timeout reach the Console. A delivered receipt is already terminal.
    let crate::console_aggregator::ScopedReservation::Fresh(accepted, Some(claim)) = h
        .aggregator
        .reserve_identity_first_interaction_scoped(
            request.clone(),
            Some(&h.session_id.to_string()),
            &crate::console_aggregator::ConsoleSendScope::Anonymous,
            None,
        )
        .await
        .unwrap()
    else {
        panic!("expected a fresh reservation with dispatch ownership");
    };
    h.identity_runtime
        .send_console_human_input_tracked(
            &h.identity,
            Some(h.runtime_id.as_str()),
            &ContentInput::from(HUMAN),
            HandlingMode::Queue,
            &[],
            &accepted,
            &crate::console_aggregator::ConsoleHumanAttribution::default(),
            None,
        )
        .await
        .unwrap();
    h.aggregator
        .mark_interaction_delivery_failed(&accepted.input_frame_id)
        .await
        .unwrap();
    drop(claim);

    // Observe the commit directly. Re-submitting the input to wait for
    // completion could itself create the evidence this test requires.
    let interaction =
        meerkat_core::interaction::InteractionId(accepted.interaction_id.parse().unwrap());
    tokio::time::timeout(WAIT, async {
        loop {
            if h.history().await.iter().any(|message| {
                matches!(message, Message::User(user)
                    if user.identity.interaction_id == Some(interaction)
                        && user.transcript_role == TranscriptUserRole::Conversational
                        && user.text_content() == HUMAN)
            }) && !h.client.requests.lock().unwrap().is_empty()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the runtime committed this human input before replay");
    assert_eq!(h.client.requests.lock().unwrap().len(), 1);
    let replay = h.send(request).await.unwrap_err();
    let data = super::console_send_error_data(&replay).unwrap();
    assert_eq!(data["kind"], "host_human_input_replay_unavailable");
    assert_eq!(data["interaction_id"], accepted.interaction_id);
    assert_eq!(data["input_frame_id"], accepted.input_frame_id);
    assert_eq!(data["execution_fate"], "unknown");
    assert_eq!(data["retry_submitted"], false);
    assert_eq!(
        h.reserved_inputs(&accepted.identity).await,
        [(accepted.input_frame_id, ConsoleFrameStatus::DeliveryFailed)]
    );
    assert_eq!(h.client.requests.lock().unwrap().len(), 1);
    assert_eq!(
        h.history()
            .await
            .iter()
            .filter(
                |message| matches!(message, Message::User(user) if user.text_content() == HUMAN)
            )
            .count(),
        1
    );
    h.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn console_human_bridge_slots_strict_replay_and_stale_session_refusal() {
    let h = Harness::new(WAIT).await;
    let interaction = uuid::Uuid::new_v4();
    let mut delivery = BridgeDelivery::new(HUMAN.into(), HandlingMode::Queue);
    delivery.interaction_id = Some(interaction.to_string());
    delivery.delivery_identity =
        Some(MobDeliveryIdentity::new("slots", interaction.to_string()).unwrap());
    delivery.system_prompt = Some("PER_TURN_SYSTEM".to_string());
    delivery.injected_context = vec!["AMBIENT_MEMORY".into()];
    h.bridge
        .deliver_host_human_input(&h.runtime_id, &h.session_id, delivery.clone())
        .await
        .unwrap();
    let member = h
        .unified
        .mob_handle()
        .get_member(&crate::member_comms_id::mob_member_id(h.identity.as_str()))
        .await
        .unwrap()
        .unwrap();
    let spec = WorkSpec::new(HUMAN, WorkOrigin::Internal)
        .with_system_prompt("PER_TURN_SYSTEM")
        .with_injected_context(vec!["AMBIENT_MEMORY".into()])
        .with_interaction_id(meerkat_core::interaction::InteractionId(interaction));
    let turn = h
        .unified
        .mob_handle()
        .start_host_human_input_bounded(
            member.agent_runtime_id,
            member.fence_token,
            spec,
            HandlingMode::Queue,
            delivery.delivery_identity.clone().unwrap(),
            std::time::Instant::now() + WAIT,
        )
        .await
        .unwrap();
    tokio::time::timeout(WAIT, turn.wait())
        .await
        .unwrap()
        .unwrap();
    let history = h.history().await;
    assert!(history.iter().any(|message| matches!(message,
        Message::User(user) if user.transcript_role == TranscriptUserRole::InjectedContext
            && user.text_content() == "AMBIENT_MEMORY")));
    assert!(history.iter().any(|message| matches!(message,
        Message::System(system) if system.content == "PER_TURN_SYSTEM")));
    let calls_after_turn = h.client.requests.lock().unwrap().len();
    h.bridge
        .deliver_host_human_input(&h.runtime_id, &h.session_id, delivery.clone())
        .await
        .unwrap();
    delivery.injected_context = vec!["CHANGED_MEMORY".into()];
    assert!(matches!(
        h.bridge.deliver_host_human_input(&h.runtime_id, &h.session_id, delivery.clone()).await,
        Err(BridgeError::HostHumanInput(HostHumanInputError::Mob(error)))
            if matches!(*error, meerkat_mob::MobError::WorkInputIdempotencyConflict { .. })
    ));
    assert!(matches!(
        h.bridge
            .deliver_host_human_input(&h.runtime_id, &SessionId::new(), delivery.clone())
            .await,
        Err(BridgeError::HostHumanInput(
            HostHumanInputError::BindingChanged
        ))
    ));
    delivery.handling_mode = HandlingMode::Steer;
    let interaction = uuid::Uuid::new_v4();
    delivery.interaction_id = Some(interaction.to_string());
    delivery.delivery_identity =
        Some(MobDeliveryIdentity::new("steer-slots", interaction.to_string()).unwrap());
    let refusal = h
        .bridge
        .deliver_host_human_input(&h.runtime_id, &h.session_id, delivery.clone())
        .await;
    assert!(
        matches!(
                &refusal,
                Err(BridgeError::HostHumanInput(HostHumanInputError::Mob(error)))
                    if matches!(error.as_ref(), meerkat_mob::MobError::InjectedContextUndeliverable { .. })
        ),
        "{refusal:?}"
    );
    delivery.injected_context.clear();
    let refusal = h
        .bridge
        .deliver_host_human_input(&h.runtime_id, &h.session_id, delivery)
        .await;
    assert!(
        matches!(
        &refusal,
        Err(BridgeError::HostHumanInput(HostHumanInputError::Mob(error)))
                if matches!(error.as_ref(), meerkat_mob::MobError::UnsupportedForMode { .. })
        ),
        "{refusal:?}"
    );
    assert_eq!(h.client.requests.lock().unwrap().len(), calls_after_turn);
    assert_eq!(
        h.history()
            .await
            .iter()
            .filter(
                |message| matches!(message, Message::User(user) if user.text_content() == HUMAN)
            )
            .count(),
        1
    );
    h.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn console_human_member_only_worker_uses_the_same_canonical_user_seam() {
    let h = Harness::new(WAIT).await;
    h.unified
        .mob_handle()
        .spawn_spec(meerkat_mob::SpawnMemberSpec::from_wire(
            "human".to_string(),
            "worker".to_string(),
            None,
            None,
            None,
        ))
        .await
        .unwrap();
    let request = ConsoleSendRequest {
        identity: "worker".to_string(),
        ..h.request("worker", HUMAN)
    };
    let accepted = h.aggregator.send(request.clone()).await.unwrap();
    h.finish_human(&accepted, HUMAN).await;
    let messages = h
        .unified
        .mob_runtime()
        .read_session_history(accepted.session_id.as_deref().unwrap(), 0, None)
        .await
        .unwrap()
        .messages;
    assert_eq!(
        messages
            .iter()
            .filter(
                |message| matches!(message, Message::User(user) if user.text_content() == HUMAN)
            )
            .count(),
        1
    );
    let replay = h.aggregator.send(request).await.unwrap();
    assert_eq!(replay.input_frame_id, accepted.input_frame_id);
    h.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn console_human_active_steer_stays_steer_and_commits_once() {
    let h = Harness::with_kickoff(WAIT, true).await;
    let calls_before = h.client.requests.lock().unwrap().len();
    h.client.gate.send_replace(false);
    let active = h
        .send(h.request("active", "active queue work"))
        .await
        .unwrap();
    tokio::time::timeout(WAIT, async {
        while h.client.requests.lock().unwrap().len() <= calls_before {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let request = ConsoleSendRequest {
        handling_mode: Some("steer".to_string()),
        origin_kind: None,
        ..h.request("steer", HUMAN)
    };
    let steer = tokio::time::timeout(WAIT, h.send(request.clone()))
        .await
        .unwrap()
        .unwrap();
    assert!(
        !*h.client.gate.borrow(),
        "admission cannot wait for the active LLM"
    );
    h.client.gate.send_replace(true);
    h.finish_human(&active, "active queue work").await;
    h.finish_human_with_mode(&steer, HUMAN, HandlingMode::Steer)
        .await;
    assert_eq!(
        h.history()
            .await
            .iter()
            .filter(
                |message| matches!(message, Message::User(user) if user.text_content() == HUMAN)
            )
            .count(),
        1
    );
    assert_eq!(
        h.send(request).await.unwrap().input_frame_id,
        steer.input_frame_id
    );
    h.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn console_human_reset_refuses_old_prepared_session_and_old_worker_fence() {
    let h = Harness::new(WAIT).await;
    let request = h.request("before-reset", HUMAN);
    let accepted = h.send(request.clone()).await.unwrap();
    h.finish_human(&accepted, HUMAN).await;
    let old_member = h
        .unified
        .mob_handle()
        .list_members()
        .await
        .into_iter()
        .find(|member| member.agent_identity.as_str() == h.identity.as_str())
        .unwrap();
    let successor = h.identity_runtime.reset(&h.identity).await.unwrap();
    let successor_session = successor
        .session_id()
        .cloned()
        .expect("the successor is bound to a session");
    assert_ne!(successor_session, h.session_id);
    let replay = h.send(request).await.unwrap();
    assert_eq!(
        replay.session_id.as_deref(),
        Some(h.session_id.to_string().as_str())
    );
    let mut delivery = BridgeDelivery::new(HUMAN.into(), HandlingMode::Queue);
    delivery.interaction_id = Some(accepted.interaction_id.clone());
    delivery.delivery_identity =
        Some(MobDeliveryIdentity::new(&accepted.input_frame_id, &accepted.interaction_id).unwrap());
    assert!(matches!(
        h.bridge
            .deliver_host_human_input(&h.runtime_id, &h.session_id, delivery)
            .await,
        Err(BridgeError::HostHumanInput(
            HostHumanInputError::BindingChanged
        ))
    ));
    assert!(
        crate::mob_handle_runtime::send_console_human_on_mob(
            &h.unified.mob_handle(),
            &old_member,
            HUMAN.into(),
            &[],
            HandlingMode::Queue,
            &accepted,
            &crate::console_aggregator::ConsoleHumanAttribution::default(),
        )
        .await
        .is_err()
    );
    let replacement_history = h
        .unified
        .mob_runtime()
        .read_session_history(&successor_session.to_string(), 0, None)
        .await
        .unwrap();
    assert!(
        !replacement_history
            .messages
            .iter()
            .any(|message| matches!(message, Message::User(user) if user.text_content() == HUMAN))
    );
    h.stop().await;
}

/// A send accepted in the identity's session whose dispatch never ran (the
/// gateway stopped in between), and an identity that moved to a new session
/// before the replay: the replay dispatches it again only into the session
/// it recorded, which refuses it. It ends `delivery_failed`, and neither
/// session receives it.
#[tokio::test(flavor = "multi_thread")]
async fn console_human_redispatch_into_a_moved_session_fails_and_delivers_nothing() {
    const MOVED: &str = "MOVED-SESSION a send interrupted before its admission";
    let h = Harness::new(WAIT).await;
    let request = h.request("moved-session", MOVED);
    let accepted = match h
        .aggregator
        .reserve_identity_first_interaction_scoped(
            request.clone(),
            Some(h.session_id.to_string().as_str()),
            &crate::console_aggregator::ConsoleSendScope::Anonymous,
            None,
        )
        .await
        .unwrap()
    {
        // The claim drops here, as it does when the process stops.
        crate::console_aggregator::ScopedReservation::Fresh(accepted, _claim) => Some(accepted),
        _ => None,
    }
    .expect("a fresh reservation");
    assert_eq!(
        accepted.session_id.as_deref(),
        Some(h.session_id.to_string().as_str())
    );
    let successor = h.identity_runtime.reset(&h.identity).await.unwrap();
    let successor_session = successor
        .session_id()
        .cloned()
        .expect("the successor is bound to a session");
    assert_ne!(successor_session, h.session_id);

    let replay = h.send(request).await.unwrap();
    assert_eq!(replay.input_frame_id, accepted.input_frame_id);
    let settled = tokio::time::timeout(WAIT, async {
        loop {
            let page = h
                .aggregator
                .query_timeline(ConsoleTimelineQuery {
                    identity: Some(accepted.identity.clone()),
                    ..Default::default()
                })
                .await
                .unwrap();
            if let Some(status) = page
                .frames
                .iter()
                .find(|frame| frame.id == accepted.input_frame_id)
                .map(|frame| frame.status)
                .filter(|status| {
                    matches!(
                        status,
                        ConsoleFrameStatus::Delivered | ConsoleFrameStatus::DeliveryFailed
                    )
                })
            {
                break status;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the replayed send settles");
    assert_eq!(
        settled,
        ConsoleFrameStatus::DeliveryFailed,
        "a send recorded in a session the identity left is refused there, never retargeted"
    );
    let holds_the_send = |history: &meerkat_core::service::SessionHistoryPage| {
        history
            .messages
            .iter()
            .any(|message| matches!(message, Message::User(user) if user.text_content() == MOVED))
    };
    // A retargeted send would land in the successor: its history must read,
    // so this cannot pass on a read error.
    let successor_history = h
        .unified
        .mob_runtime()
        .read_session_history(&successor_session.to_string(), 0, None)
        .await
        .expect("the successor session's history reads");
    assert!(
        !holds_the_send(&successor_history),
        "the successor session received the send"
    );
    // The session the send recorded refused it (delivery_failed above). The
    // reset retired that session, so its history is checked when it still
    // reads.
    if let Ok(history) = h
        .unified
        .mob_runtime()
        .read_session_history(&h.session_id.to_string(), 0, None)
        .await
    {
        assert!(
            !holds_the_send(&history),
            "the recorded session received the send"
        );
    }
    assert!(
        h.client
            .requests
            .lock()
            .unwrap()
            .iter()
            .all(|request| !format!("{request:?}").contains("MOVED-SESSION")),
        "the model never saw the send"
    );
    h.stop().await;
}

/// A person's send accepted on a console that requires sign-in records the
/// person as its requester, with their sender label, on its frame. Its
/// dispatch never ran (the gateway stopped in between), and the same caller
/// replays it after the console restarted without sign-in, where a live send
/// of theirs would name no requester. The identity-first redispatch carries
/// what the send's frame recorded, as the member lane's does: the agent's
/// turn names the person as its requester, right after their label.
#[tokio::test(flavor = "multi_thread")]
async fn console_human_redispatch_carries_the_requester_its_frame_recorded() {
    const RECORDED: &str = "RECORDED-REQUESTER a send interrupted before its admission";
    let h = Harness::new(WAIT).await;
    let alice = meerkat_core::PrincipalRef::in_domain(
        meerkat_core::PrincipalKind::Human,
        "alice-oidc-sub",
        meerkat_core::TrustDomainId::new("oidc-issuer:https://issuer.example.test")
            .expect("trust domain"),
    )
    .expect("qualified person");
    let scope = crate::console_aggregator::ConsoleSendScope::Human {
        issuer: "https://issuer.example.test".to_string(),
        subject: "alice-oidc-sub".to_string(),
    };
    let recorded = crate::console_aggregator::ConsoleSender {
        kind: crate::console_aggregator::ConsoleActorKind::Person,
        assurance: crate::console_aggregator::ConsoleActorKind::Person.assurance(),
        display_name: Some("alice@example.test".to_string()),
        caller_scope: "alice-caller-scope".to_string(),
        requester: Some(alice.clone()),
        model_label: Some("Message from alice@example.test".to_string()),
    };
    let request = h.request("recorded-requester", RECORDED);
    let accepted = match h
        .aggregator
        .reserve_identity_first_interaction_scoped(
            request.clone(),
            Some(h.session_id.to_string().as_str()),
            &scope,
            Some(&recorded),
        )
        .await
        .unwrap()
    {
        // The claim drops here, as it does when the process stops.
        crate::console_aggregator::ScopedReservation::Fresh(accepted, _claim) => Some(accepted),
        _ => None,
    }
    .expect("a fresh reservation");

    // The same caller after a restart without sign-in: a live send of theirs
    // names no requester and carries no label.
    let governance = super::ConsoleSendGovernance {
        scope,
        sender: Some(crate::console_aggregator::ConsoleSender {
            requester: None,
            model_label: None,
            ..recorded
        }),
        ..Default::default()
    };
    let replay = super::console_send_identity_first_governed(
        &h.aggregator,
        h.identity_runtime.clone(),
        None,
        request,
        &governance,
    )
    .await
    .map_err(super::CheckedConsoleSendError::into_send_error)
    .expect("the replay is accepted");
    assert_eq!(replay.input_frame_id, accepted.input_frame_id);
    h.wait_status(&accepted, ConsoleFrameStatus::Delivered)
        .await;

    // The member commits the send's row with its turn.
    let (history, position) = tokio::time::timeout(WAIT, async {
        loop {
            let history = h
                .unified
                .mob_runtime()
                .read_session_history(&h.session_id.to_string(), 0, None)
                .await
                .expect("the session's history reads")
                .messages;
            if let Some(position) = history.iter().position(|message| {
                matches!(message, Message::User(user)
                    if user.transcript_role == TranscriptUserRole::Conversational
                        && user.text_content() == RECORDED)
            }) {
                break (history, position);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the member committed the redispatched send");
    let Message::User(row) = &history[position] else {
        unreachable!("the position names a user row");
    };
    assert_eq!(
        row.identity.requester,
        Some(meerkat_core::TurnRequester::direct(alice)),
        "the redispatched turn names the requester the frame recorded"
    );
    let label = position
        .checked_sub(1)
        .and_then(|previous| match &history[previous] {
            Message::User(user) if user.transcript_role == TranscriptUserRole::InjectedContext => {
                Some(user.text_content())
            }
            _ => None,
        });
    assert_eq!(
        label.as_deref(),
        Some("Message from alice@example.test"),
        "the redispatched turn carries the label the frame recorded"
    );
    h.stop().await;
}

const SKILL_BODY: &str = "Answer in the chosen house style: numbered, terse, no hedging.";
const OTHER_SKILL_BODY: &str = "Answer in the other house style: long prose with caveats.";

/// A meerkat config whose skill engine serves two filesystem repositories,
/// each holding a skill named `house-style` with a different body. Returns
/// the config and the (chosen, other) source-pinned keys.
fn house_style_skill_config(root: &std::path::Path) -> (meerkat::Config, SkillKey, SkillKey) {
    let name = SkillName::parse("house-style").unwrap();
    let mut config = meerkat::Config::default();
    let mut keys = Vec::new();
    for (index, (source, body)) in [
        ("5b0c7c2e-4c61-4f2d-9d0e-2f5a8c6b1e11", SKILL_BODY),
        ("9e4d2a10-7b3c-4c8e-a1f5-6d2b0c9e8f77", OTHER_SKILL_BODY),
    ]
    .into_iter()
    .enumerate()
    {
        let source_uuid = SourceUuid::parse(source).unwrap();
        let repository = root.join(format!("skills-{index}"));
        let skill_dir = repository.join(name.as_str());
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: fixture skill\n---\n{body}\n"),
        )
        .unwrap();
        config
            .skills
            .repositories
            .push(meerkat_core::skills_config::SkillRepositoryConfig {
                name: format!("fixture-skills-{index}"),
                source_uuid: source_uuid.clone(),
                transport: meerkat_core::skills_config::SkillRepoTransport::Filesystem {
                    path: repository.to_string_lossy().into_owned(),
                },
            });
        keys.push(SkillKey::new(source_uuid, name.clone()));
    }
    let other = keys.pop().unwrap();
    let chosen = keys.pop().unwrap();
    (config, chosen, other)
}

/// The durable `SkillContext` rows committed for one console interaction.
fn skill_context_rows(messages: &[Message], interaction_id: &str) -> Vec<(SkillKey, String)> {
    let interaction =
        meerkat_core::interaction::InteractionId(interaction_id.parse::<uuid::Uuid>().unwrap());
    messages
        .iter()
        .filter_map(|message| match message {
            Message::User(user) if user.identity.interaction_id == Some(interaction) => Some(user),
            _ => None,
        })
        .flat_map(|user| user.content.iter())
        .filter_map(|block| match block {
            meerkat_core::types::ContentBlock::SkillContext { skill_key, text } => {
                Some((skill_key.clone(), text.clone()))
            }
            _ => None,
        })
        .collect()
}

/// ConsoleSend carries a source-pinned selection to the exact direct target.
/// Two sources host a skill with the same name; the key picks exactly one.
/// The member resolves it natively (typed `SkillsResolved`, durable
/// `SkillContext`, the selected body and only that body in the provider
/// request). The response is then lost and the send replayed: the replay
/// returns the original acceptance with no second provider call. A resend
/// under the same request key with a changed selection is a fingerprint
/// conflict.
#[tokio::test(flavor = "multi_thread")]
async fn console_send_selected_skills_resolve_natively_and_replay_exactly() {
    use futures::StreamExt;

    let skills = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let (config, chosen, other) = house_style_skill_config(skills.path());
    let h = Harness::with_meerkat_config(config).await;
    let mut events = h
        .unified
        .mob_handle()
        .subscribe_agent_events(&crate::member_comms_id::mob_member_id(h.identity.as_str()))
        .await
        .unwrap();
    let request = ConsoleSendRequest {
        skill_refs: vec![SkillRef::Structured(chosen.clone())],
        ..h.request("selected-skill", HUMAN)
    };
    let accepted = h.send(request.clone()).await.unwrap();
    h.finish_human_with_skills(&accepted, HUMAN, vec![chosen.clone()])
        .await;

    let mut resolved = Vec::new();
    tokio::time::timeout(WAIT, async {
        while let Some(envelope) = events.next().await {
            match envelope.payload {
                meerkat_core::AgentEvent::SkillsResolved { skills, .. } => resolved.push(skills),
                meerkat_core::AgentEvent::SkillResolutionFailed { reason, .. } => {
                    panic!("selected skill must resolve, got {reason}")
                }
                // The member's own bootstrap turn may still be draining
                // from this subscription; the selected turn ends at the
                // first completion after its activation.
                meerkat_core::AgentEvent::RunCompleted { .. } if !resolved.is_empty() => break,
                _ => {}
            }
        }
    })
    .await
    .expect("the selected turn's events arrive");
    assert_eq!(
        resolved,
        vec![vec![chosen.clone()]],
        "one native activation"
    );

    let rows = skill_context_rows(&h.history().await, &accepted.interaction_id);
    assert_eq!(rows.len(), 1, "exactly one durable SkillContext");
    assert_eq!(rows[0].0, chosen);
    assert!(rows[0].1.contains(SKILL_BODY), "native rendered skill body");
    let requests = h.client.requests.lock().unwrap().clone();
    let bodies = requests
        .iter()
        .map(|request| serde_json::to_string(&request.messages).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        bodies
            .iter()
            .filter(|body| body.contains(SKILL_BODY))
            .count(),
        1,
        "exactly one provider call carries the selected body"
    );
    assert!(
        bodies.iter().all(|body| !body.contains(OTHER_SKILL_BODY)),
        "the same-name skill is never selected"
    );
    let calls_after_turn = requests.len();

    // A history refresh projects the member's committed user messages (its
    // spawn kickoff among them) as user_input frames of their own, which can
    // land at any read. The replay is checked against the console's own
    // reservation: the one input this row's send reserved.
    h.aggregator.refresh_session_history().await.unwrap();
    tokio::time::timeout(WAIT, h.aggregator.history_backfill_converged())
        .await
        .expect("the console's history backfills converge");
    let frames_before_replay = h.reserved_inputs(&accepted.identity).await;
    assert_eq!(
        frames_before_replay,
        vec![(
            accepted.input_frame_id.clone(),
            ConsoleFrameStatus::Delivered
        )],
        "the send reserved one console input"
    );

    // The response is lost; the caller replays the same send.
    let replay = h.send(request.clone()).await.unwrap();
    assert_eq!(replay.input_frame_id, accepted.input_frame_id);
    assert_eq!(replay.interaction_id, accepted.interaction_id);

    let changed = ConsoleSendRequest {
        skill_refs: vec![SkillRef::Structured(other)],
        ..request
    };
    assert!(matches!(
        h.send(changed).await,
        Err(crate::console_aggregator::ConsoleSendError::IdempotencyConflict(_))
    ));

    // Neither the replay nor the refused resend reserved or dispatched a new
    // console input, and the original turn is still the only one: observing
    // its completion again through the same delivery identity resolves to
    // the committed turn without another provider call or SkillContext.
    assert_eq!(
        h.reserved_inputs(&accepted.identity).await,
        frames_before_replay,
        "no new console input was reserved or dispatched"
    );
    h.finish_human_with_skills(&accepted, HUMAN, vec![chosen.clone()])
        .await;
    assert_eq!(
        skill_context_rows(&h.history().await, &accepted.interaction_id).len(),
        1
    );
    assert_eq!(h.client.requests.lock().unwrap().len(), calls_after_turn);
    h.stop().await;
}

/// The member-only lane (a worker without an identity-first record) carries
/// the same selection through the same fenced host-human seam.
#[tokio::test(flavor = "multi_thread")]
async fn console_send_selected_skills_reach_a_member_only_worker() {
    let skills = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let (config, key, _) = house_style_skill_config(skills.path());
    let h = Harness::with_meerkat_config(config).await;
    h.unified
        .mob_handle()
        .spawn_spec(meerkat_mob::SpawnMemberSpec::from_wire(
            "human".to_string(),
            "worker".to_string(),
            None,
            None,
            None,
        ))
        .await
        .unwrap();
    let request = ConsoleSendRequest {
        identity: "worker".to_string(),
        skill_refs: vec![SkillRef::Structured(key.clone())],
        ..h.request("worker-skill", HUMAN)
    };
    let accepted = h.aggregator.send(request.clone()).await.unwrap();
    h.finish_human_with_skills(&accepted, HUMAN, vec![key.clone()])
        .await;
    let messages = h
        .unified
        .mob_runtime()
        .read_session_history(accepted.session_id.as_deref().unwrap(), 0, None)
        .await
        .unwrap()
        .messages;
    let rows = skill_context_rows(&messages, &accepted.interaction_id);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, key);
    assert!(rows[0].1.contains(SKILL_BODY));
    let frames_before_replay = h.reserved_inputs(&accepted.identity).await;
    let replay = h.aggregator.send(request).await.unwrap();
    assert_eq!(replay.input_frame_id, accepted.input_frame_id);
    assert_eq!(
        h.reserved_inputs(&accepted.identity).await,
        frames_before_replay,
        "the replay reserved nothing new"
    );
    // Nor did it dispatch anything: observing the turn again through its
    // delivery identity resolves to the committed one, and the worker's
    // history still holds exactly one SkillContext for the interaction.
    h.finish_human_with_skills(&accepted, HUMAN, vec![key.clone()])
        .await;
    let messages = h
        .unified
        .mob_runtime()
        .read_session_history(accepted.session_id.as_deref().unwrap(), 0, None)
        .await
        .unwrap()
        .messages;
    assert_eq!(
        skill_context_rows(&messages, &accepted.interaction_id).len(),
        1,
        "the replay dispatched nothing new"
    );
    h.stop().await;
}

#[test]
fn console_send_request_skill_refs_are_typed_and_optional() {
    let bare: ConsoleSendRequest = serde_json::from_value(json!({
        "identity": "human",
        "content": "hello",
        "origin": "console",
        "idempotency_key": "k",
    }))
    .unwrap();
    assert!(bare.skill_refs.is_empty());
    assert!(
        serde_json::to_value(&bare)
            .unwrap()
            .get("skill_refs")
            .is_none()
    );

    let typed: ConsoleSendRequest = serde_json::from_value(json!({
        "identity": "human",
        "content": "hello",
        "origin": "console",
        "idempotency_key": "k",
        "skill_refs": [{
            "kind": "structured",
            "source_uuid": "5b0c7c2e-4c61-4f2d-9d0e-2f5a8c6b1e11",
            "skill_name": "house-style",
        }],
    }))
    .unwrap();
    assert_eq!(
        typed.selected_skill_keys(),
        vec![SkillKey::new(
            SourceUuid::parse("5b0c7c2e-4c61-4f2d-9d0e-2f5a8c6b1e11").unwrap(),
            SkillName::parse("house-style").unwrap(),
        )]
    );

    assert!(
        serde_json::from_value::<ConsoleSendRequest>(json!({
            "identity": "human",
            "content": "hello",
            "origin": "console",
            "idempotency_key": "k",
            "skill_refs": ["house-style"],
        }))
        .is_err(),
        "untyped legacy skill strings are refused, not folded"
    );
}

fn dormant_spec(identity: &str) -> DurableAgentSpec {
    DurableAgentSpec {
        identity: AgentIdentity::parse(identity).unwrap(),
        profile: "human".into(),
        addressability: AgentAddressability::Addressable,
        display_name: None,
        labels: BTreeMap::new(),
        context: None,
        additional_instructions: Vec::new(),
        initial_message: None,
        runtime_mode_override: Some(meerkat_mob::MobRuntimeMode::AutonomousHost),
        backend: None,
        binding: None,
        placement: None,
    }
}

fn selected_skill() -> SkillRef {
    SkillRef::Structured(SkillKey::new(
        SourceUuid::parse("5b0c7c2e-4c61-4f2d-9d0e-2f5a8c6b1e11").unwrap(),
        SkillName::parse("house-style").unwrap(),
    ))
}

/// An identity-first target without a native host-human skill carrier (an
/// external backend, or a remote placement) refuses a nonempty selection
/// typed BEFORE the interaction is reserved: no reservation, no frame.
#[tokio::test(flavor = "multi_thread")]
async fn console_send_selected_skills_refused_before_reservation_for_external_or_placed_identity() {
    let h = Harness::new(WAIT).await;
    let mut external = dormant_spec("external-target");
    external.backend = Some(meerkat_mob::MobBackendKind::External);
    let mut placed = dormant_spec("placed-target");
    placed.placement = Some(meerkat_contracts::WireHostRef("remote-host".to_string()));
    for spec in [external, placed] {
        let identity = spec.identity.to_string();
        h.identity_runtime
            .register(spec)
            .await
            .expect("the identity registers");
        let request = ConsoleSendRequest {
            identity: identity.clone(),
            skill_refs: vec![selected_skill()],
            ..h.request("refused-selection", HUMAN)
        };
        let refusal = h.send(request).await;
        assert!(
            matches!(
                &refusal,
                Err(crate::console_aggregator::ConsoleSendError::InvalidRequest(
                    _
                ))
            ),
            "{identity}: {refusal:?}"
        );
        let frames = h
            .aggregator
            .query_timeline(ConsoleTimelineQuery {
                identity: Some(identity.clone()),
                ..Default::default()
            })
            .await
            .unwrap()
            .frames;
        assert!(
            frames.is_empty(),
            "{identity}: nothing was reserved: {frames:?}"
        );
    }
    h.stop().await;
}

/// A person's plain message to an identity placed on another host is
/// refused BEFORE the interaction is reserved: no reservation and no frame,
/// on the first send and on a repeat under the same key. This gateway's
/// runtime does not serve that identity's member, so the send would
/// otherwise be answered accepted and fail at its dispatch with nothing
/// delivered. The refusal is an invalid request (`-32602` on the request
/// door) whose text says where the agent runs.
#[tokio::test(flavor = "multi_thread")]
async fn console_send_to_an_identity_placed_on_another_host_is_refused_before_reservation() {
    let h = Harness::new(WAIT).await;
    let mut placed = dormant_spec("placed-target");
    placed.placement = Some(meerkat_contracts::WireHostRef("remote-host".to_string()));
    let identity = placed.identity.to_string();
    h.identity_runtime
        .register(placed)
        .await
        .expect("the identity registers");
    for attempt in ["the first send", "the repeat under the same key"] {
        let request = ConsoleSendRequest {
            identity: identity.clone(),
            ..h.request("refused-placed-send", HUMAN)
        };
        let refusal = match h.send(request).await {
            Err(refusal) => refusal,
            Ok(accepted) => panic!("{attempt} was answered accepted: {accepted:?}"),
        };
        assert!(
            matches!(
                &refusal,
                crate::console_aggregator::ConsoleSendError::InvalidRequest(text)
                    if text == "this agent runs on another host; a person's message is not \
                                delivered to an agent on another host"
            ),
            "{attempt}: {refusal:?}"
        );
        assert_eq!(
            super::console_send_rpc_code(&refusal),
            -32602,
            "{attempt}: the request door's code"
        );
        assert_eq!(
            super::console_send_public_message(&refusal),
            "invalid request: this agent runs on another host; a person's message is not \
             delivered to an agent on another host",
            "{attempt}: what the caller is told"
        );
        let frames = h
            .aggregator
            .query_timeline(ConsoleTimelineQuery {
                identity: Some(identity.clone()),
                ..Default::default()
            })
            .await
            .unwrap()
            .frames;
        assert!(
            frames.is_empty(),
            "{attempt}: nothing was reserved: {frames:?}"
        );
    }
    h.stop().await;
}

/// The refusal before the reservation is of a placed identity alone. A
/// person's plain message to an externally bound identity is not refused at
/// the door: the send is reserved and answered accepted, and its frame
/// stands. Its delivery is the external lane's and is not this row's.
#[tokio::test(flavor = "multi_thread")]
async fn console_send_to_an_externally_bound_identity_is_not_refused_at_the_door() {
    let h = Harness::new(WAIT).await;
    let mut external = dormant_spec("external-target");
    external.backend = Some(meerkat_mob::MobBackendKind::External);
    let identity = external.identity.to_string();
    h.identity_runtime
        .register(external)
        .await
        .expect("the identity registers");
    let request = ConsoleSendRequest {
        identity: identity.clone(),
        ..h.request("external-plain-send", HUMAN)
    };
    let accepted = match h.send(request).await {
        Ok(accepted) => accepted,
        Err(refusal) => panic!("the door refused the send: {refusal:?}"),
    };
    let frames = h
        .aggregator
        .query_timeline(ConsoleTimelineQuery {
            identity: Some(identity.clone()),
            ..Default::default()
        })
        .await
        .unwrap()
        .frames;
    assert!(
        frames
            .iter()
            .any(|frame| frame.id == accepted.input_frame_id && frame.kind == "user_input"),
        "the send's frame stands: {frames:?}"
    );
    h.stop().await;
}

/// On the member-only lane, meerkat's host-human admission is the refusal
/// point for targets the roster cannot classify cheaply (remote placement,
/// external backends). A typed admission refusal of a selection-carrying
/// send surfaces typed on the console: the input frame is `delivery_failed`
/// and the failure frame carries `data.kind = "host_human_input_unsupported"`.
/// The refusal here is meerkat's refusal of a host-human Steer during an
/// unresolved kickoff, which travels the same admission and mapping path.
#[tokio::test(flavor = "multi_thread")]
async fn console_send_selected_skills_member_lane_admission_refusal_surfaces_typed() {
    let h = Harness::new(WAIT).await;
    let calls_before = h.client.requests.lock().unwrap().len();
    h.client.gate.send_replace(false);
    h.unified
        .mob_handle()
        .spawn_spec(meerkat_mob::SpawnMemberSpec::from_wire(
            "human".to_string(),
            "worker".to_string(),
            Some("worker kickoff".into()),
            None,
            None,
        ))
        .await
        .unwrap();
    tokio::time::timeout(WAIT, async {
        while h.client.requests.lock().unwrap().len() <= calls_before {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the worker kickoff reaches the provider");
    let request = ConsoleSendRequest {
        identity: "worker".to_string(),
        handling_mode: Some("steer".to_string()),
        skill_refs: vec![selected_skill()],
        ..h.request("member-lane-refusal", HUMAN)
    };
    let accepted = h.aggregator.send(request).await.unwrap();
    // The input records the refusal with the status change. The separate
    // timeline message is appended after that commit.
    let failure = tokio::time::timeout(WAIT, async {
        loop {
            let frames = h
                .aggregator
                .query_timeline(ConsoleTimelineQuery {
                    identity: Some(accepted.identity.clone()),
                    ..Default::default()
                })
                .await
                .unwrap()
                .frames;
            if let Some(input) = frames.iter().find(|frame| {
                frame.id == accepted.input_frame_id
                    && frame.status == ConsoleFrameStatus::DeliveryFailed
            }) {
                assert_eq!(
                    input.payload["delivery_failure"]["data"]["kind"],
                    "host_human_input_unsupported",
                    "{:?}",
                    input.payload
                );
                if let Some(failure) = frames.into_iter().find(|frame| {
                    frame.kind == "message_delivery_failed"
                        && frame.parent_frame_id.as_deref()
                            == Some(accepted.input_frame_id.as_str())
                }) {
                    break failure;
                }
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("a failed input and its typed delivery failure frame");
    assert_eq!(
        failure.payload["data"]["kind"], "host_human_input_unsupported",
        "{:?}",
        failure.payload
    );
    h.client.gate.send_replace(true);
    h.stop().await;
}

/// A governed host's Console send: refused before anything is reserved for
/// a caller who is not a verified human, and otherwise carried only to the
/// host's binder for that human (never to the ungoverned human-input path);
/// a member with no governed admission refuses it, and the model sees
/// nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_governed_console_send_reaches_only_the_hosts_binder_for_the_verified_human() {
    use crate::console_governed_ingress::ConsoleGovernedIngress;
    use crate::runtime::AuthenticatedConsoleHuman;

    struct Unreached;

    #[async_trait::async_trait]
    impl GovernedInputBinder for Unreached {
        async fn try_bind(
            &self,
            _context: &GovernedBindContext,
            _input: meerkat_runtime::Input,
        ) -> Result<BoundGovernedInput, GovernedBindError> {
            Err(
                GovernedBindRefusal::denied("this member has no governed admission to bind for")
                    .into(),
            )
        }

        fn retain_unresolved(&self, _settlement: Box<dyn GovernedSettlement>, _detail: &str) {}
    }

    struct Host(Mutex<Vec<(String, String)>>);

    impl ConsoleGovernedIngress for Host {
        fn governs(&self, _identity: &AgentIdentity) -> bool {
            true
        }

        fn binder_for(
            &self,
            identity: &AgentIdentity,
            human: &AuthenticatedConsoleHuman,
        ) -> Result<Arc<dyn GovernedInputBinder>, String> {
            self.0
                .lock()
                .unwrap()
                .push((identity.to_string(), human.subject().to_string()));
            Ok(Arc::new(Unreached))
        }
    }

    let h = Harness::new(WAIT).await;
    let host = Arc::new(Host(Mutex::default()));
    let send = |key: &'static str, human: Option<AuthenticatedConsoleHuman>| {
        let governance = super::ConsoleSendGovernance {
            ingress: Some(host.clone()),
            human,
            ..Default::default()
        };
        let request = h.request(key, HUMAN);
        let aggregator = h.aggregator.clone();
        let runtime = h.identity_runtime.clone();
        async move {
            super::console_send_identity_first_governed(
                &aggregator,
                runtime,
                None,
                request,
                &governance,
            )
            .await
            .map_err(super::CheckedConsoleSendError::into_send_error)
        }
    };

    let anonymous = send("governed-anonymous", None).await;
    assert!(
        matches!(
            anonymous,
            Err(crate::console_aggregator::ConsoleSendError::UnqualifiedPrincipal(_))
        ),
        "{anonymous:?}"
    );
    assert!(host.0.lock().unwrap().is_empty(), "the host is never asked");
    let reserved = h
        .aggregator
        .query_timeline(ConsoleTimelineQuery {
            identity: Some(h.identity.to_string()),
            ..Default::default()
        })
        .await
        .unwrap()
        .frames;
    assert!(
        reserved.iter().all(|frame| frame.kind != "user_input"),
        "nothing was reserved for the refused send: {reserved:?}"
    );

    let accepted = send(
        "governed-human",
        Some(AuthenticatedConsoleHuman::for_test(
            "https://issuer.example.test",
            "oidc-sub-7",
        )),
    )
    .await
    .expect("accepted for the verified human");
    h.wait_status(&accepted, ConsoleFrameStatus::DeliveryFailed)
        .await;
    assert_eq!(
        *host.0.lock().unwrap(),
        [(h.identity.to_string(), "oidc-sub-7".to_string())],
        "the host built exactly one binder, for this identity and human"
    );
    assert!(
        h.client.requests.lock().unwrap().is_empty(),
        "no ungoverned fallback reached the model"
    );
    h.stop().await;
}

/// A verified Console human whose retained token still verifies, so the
/// Console's own recheck at bind passes and the host's binder is reached.
pub(super) fn current_console_human() -> crate::runtime::AuthenticatedConsoleHuman {
    let state = super::console_human_admission_tests::state();
    super::console_human_admission_tests::authenticate(
        &state,
        json!({
            "sub": "oidc-sub-7",
            "email": super::console_human_admission_tests::BOB,
            "provider": "google_oauth",
        }),
    )
    .expect("the console authenticates the human")
    .human
    .expect("a verified human")
}

/// A host that pins each Console send to the original it reviewed, by the
/// send's client key: it records every per-send context, refuses a send
/// whose key it reviewed nothing for, and otherwise returns a binder for
/// that send. The binder must still check the bound session, the human and
/// the content at bind; this harness's bridge has no controller pin source,
/// so a governed delivery fails at the controller pin, before any bind and
/// before anything is submitted.
struct PinnedHost {
    reviewed_key: &'static str,
    contexts: Mutex<
        Vec<(
            String,
            String,
            crate::console_governed_ingress::ConsoleSendContext,
        )>,
    >,
}

impl PinnedHost {
    fn new(reviewed_key: &'static str) -> Arc<Self> {
        Arc::new(Self {
            reviewed_key,
            contexts: Mutex::default(),
        })
    }
}

impl crate::console_governed_ingress::ConsoleGovernedIngress for PinnedHost {
    fn governs(&self, _identity: &AgentIdentity) -> bool {
        true
    }

    fn binder_for(
        &self,
        _identity: &AgentIdentity,
        _human: &crate::runtime::AuthenticatedConsoleHuman,
    ) -> Result<Arc<dyn GovernedInputBinder>, String> {
        Err("this host binds a Console send only with its per-send context".to_string())
    }

    fn binder_for_send(
        &self,
        identity: &AgentIdentity,
        human: &crate::runtime::AuthenticatedConsoleHuman,
        send: &crate::console_governed_ingress::ConsoleSendContext,
    ) -> Result<Arc<dyn GovernedInputBinder>, String> {
        self.contexts.lock().unwrap().push((
            identity.to_string(),
            human.subject().to_string(),
            send.clone(),
        ));
        if send.idempotency_key != self.reviewed_key {
            return Err(format!(
                "{} is not the reviewed original",
                send.idempotency_key
            ));
        }
        Ok(Arc::new(PinnedBinder))
    }
}

struct PinnedBinder;

#[async_trait::async_trait]
impl GovernedInputBinder for PinnedBinder {
    async fn try_bind(
        &self,
        _context: &GovernedBindContext,
        _input: meerkat_runtime::Input,
    ) -> Result<BoundGovernedInput, GovernedBindError> {
        Err(GovernedBindRefusal::denied("this fixture member has no governed admission").into())
    }

    fn retain_unresolved(&self, _settlement: Box<dyn GovernedSettlement>, _detail: &str) {}
}

/// Send through the Console's governed send path (the one `/console/send`
/// runs after its gate) as the verified human, with `host` installed.
async fn send_pinned(
    h: &Harness,
    host: &Arc<PinnedHost>,
    request: ConsoleSendRequest,
) -> Result<ConsoleInteractionAccepted, crate::console_aggregator::ConsoleSendError> {
    let governance = super::ConsoleSendGovernance {
        ingress: Some(host.clone()),
        human: Some(current_console_human()),
        ..Default::default()
    };
    super::console_send_governed_with_identity_first_fallback(
        &h.aggregator,
        h.identity_runtime.clone(),
        None,
        request,
        &governance,
    )
    .await
    .map_err(super::CheckedConsoleSendError::into_send_error)
}

/// The host's per-send hook receives exactly the request's client key and
/// origin, once per send, before anything is reserved; an exact retry under
/// the same key reaches the hook again with the same key and replays the
/// original's outcome. Nothing reaches the model.
#[tokio::test(flavor = "multi_thread")]
async fn console_human_send_context_reaches_the_hosts_binder_with_the_request_key() {
    let h = Harness::new(WAIT).await;
    let host = PinnedHost::new("reviewed-original");

    let accepted = send_pinned(&h, &host, h.request("reviewed-original", HUMAN))
        .await
        .expect("accepted for the verified human");
    h.wait_status(&accepted, ConsoleFrameStatus::DeliveryFailed)
        .await;
    let context = (
        h.identity.to_string(),
        "oidc-sub-7".to_string(),
        crate::console_governed_ingress::ConsoleSendContext {
            idempotency_key: "reviewed-original".to_string(),
            origin: "console".to_string(),
        },
    );
    assert_eq!(
        *host.contexts.lock().unwrap(),
        std::slice::from_ref(&context),
        "the hook saw exactly the request's key and origin, once"
    );

    let retry = send_pinned(&h, &host, h.request("reviewed-original", HUMAN)).await;
    assert!(
        matches!(
            &retry,
            Err(crate::console_aggregator::ConsoleSendError::RuntimeOperation(error))
                if matches!(
                    error.as_ref(),
                    IdentityRuntimeError::HostHumanInput(
                        HostHumanInputError::ReplayUnavailable { interaction_id, input_frame_id }
                    ) if *interaction_id == accepted.interaction_id
                        && *input_frame_id == accepted.input_frame_id
                )
        ),
        "the retry replays the failed original: {retry:?}"
    );
    assert_eq!(
        *host.contexts.lock().unwrap(),
        [context.clone(), context],
        "the retry reached the hook with the same key"
    );
    assert!(h.client.requests.lock().unwrap().is_empty());
    h.stop().await;
}

/// A host that reviewed a different original refuses this send by its key
/// in the per-send hook: the send is refused before anything is reserved,
/// and nothing is admitted (the model and the member's transcript see
/// nothing).
#[tokio::test(flavor = "multi_thread")]
async fn console_human_send_pinned_to_another_original_is_refused_and_not_admitted() {
    let h = Harness::new(WAIT).await;
    let host = PinnedHost::new("reviewed-original");

    let refused = send_pinned(&h, &host, h.request("another-send", HUMAN)).await;
    assert!(
        matches!(
            &refused,
            Err(crate::console_aggregator::ConsoleSendError::GovernedRefused(reason))
                if reason == "another-send is not the reviewed original"
        ),
        "{refused:?}"
    );
    assert_eq!(
        host.contexts
            .lock()
            .unwrap()
            .iter()
            .map(|(_, _, send)| send.idempotency_key.clone())
            .collect::<Vec<_>>(),
        ["another-send"]
    );
    assert!(
        h.reserved_inputs(h.identity.as_str()).await.is_empty(),
        "nothing was reserved for the refused send"
    );
    assert!(
        h.client.requests.lock().unwrap().is_empty(),
        "nothing reached the model"
    );
    assert!(
        !h.history()
            .await
            .iter()
            .any(|message| matches!(message, Message::User(user) if user.text_content() == HUMAN)),
        "nothing was admitted to the member's transcript"
    );
    h.stop().await;
}

// --- image checks against self-hosted models ----------------------------------

/// Two self-hosted models served from one server the members never call
/// (they run on `TestClient`): the host config declares one `vision = true`
/// and leaves the other without the flag.
const SEEING_MODEL: &str = "seeing-fixture-model";
const BLIND_MODEL: &str = "blind-fixture-model";

/// A 1x1 PNG, base64.
const ONE_PIXEL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn self_hosted_realm_binding(realm: &str) -> String {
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
default_model = "{SEEING_MODEL}"
provider_default = true
"#
    )
}

fn self_hosted_vision_config(mob_id: &str) -> meerkat::Config {
    let mut text = format!(
        r#"
[self_hosted]
default_model = "{SEEING_MODEL}"

[self_hosted.servers.loop]
base_url = "http://127.0.0.1:9"

[self_hosted.models."{SEEING_MODEL}"]
server = "loop"
remote_model = "{SEEING_MODEL}"
display_name = "Seeing fixture model"
family = "{SEEING_MODEL}"
vision = true

[self_hosted.models."{BLIND_MODEL}"]
server = "loop"
remote_model = "{BLIND_MODEL}"
display_name = "Blind fixture model"
family = "{BLIND_MODEL}"
"#
    );
    text.push_str(&self_hosted_realm_binding("global"));
    text.push_str(&self_hosted_realm_binding(&format!("mob.{mob_id}")));
    toml::from_str(&text).unwrap()
}

fn self_hosted_vision_definition(mob_id: &str) -> MobDefinition {
    MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.seeing]
model = "{SEEING_MODEL}"
provider = "self_hosted"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.seeing.tools]
comms = true

[profiles.blind]
model = "{BLIND_MODEL}"
provider = "self_hosted"
runtime_mode = "turn_driven"
external_addressable = true

[profiles.blind.tools]
comms = true
"#
    ))
    .unwrap()
}

fn image_turn() -> ContentInput {
    ContentInput::Blocks(vec![
        meerkat_core::ContentBlock::Text {
            text: "what is in this image?".to_string(),
        },
        meerkat_core::ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: meerkat_core::types::ImageData::Inline {
                data: ONE_PIXEL_PNG.to_string(),
            },
        },
    ])
}

/// A runtime over the self-hosted host config, with a member-only worker of
/// each model: `seeing-worker` and `blind-worker`.
async fn self_hosted_vision_workers(state: &std::path::Path) -> UnifiedRuntime {
    self_hosted_vision_workers_with(state, None).await
}

/// [`self_hosted_vision_workers`], with a control listener on a loopback
/// port that admits the callers of `grants` when given.
async fn self_hosted_vision_workers_with(
    state: &std::path::Path,
    grants: Option<crate::runtime::cross_mob_control::ControlGrantTable>,
) -> UnifiedRuntime {
    let mob_id = format!("self-hosted-vision-{}", uuid::Uuid::new_v4());
    let mut builder = UnifiedRuntimeBuilder::default()
        .definition(self_hosted_vision_definition(&mob_id))
        .meerkat_config(self_hosted_vision_config(&mob_id))
        .persistent_state(state)
        .comms(true)
        .default_llm_client(Arc::new(meerkat_client::TestClient::default()));
    if let Some(grants) = grants {
        builder = builder
            .control_listen("tcp://127.0.0.1:0")
            .control_grants(grants);
    }
    let unified = Box::pin(builder.build()).await.unwrap();
    for (profile, member) in [("seeing", "seeing-worker"), ("blind", "blind-worker")] {
        unified
            .mob_handle()
            .spawn_spec(meerkat_mob::SpawnMemberSpec::from_wire(
                profile.to_string(),
                member.to_string(),
                None,
                None,
                None,
            ))
            .await
            .unwrap();
    }
    unified
}

/// Core admits an image turn for a self-hosted model whose host config
/// declares `vision = true`. Meta's identity bridge refused it, because its
/// check asked only the static model catalog, which lists no self-hosted
/// model. A self-hosted model without the flag stays refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_self_hosted_vision_model_takes_an_image_through_the_identity_bridge() {
    let state = new_state_directory().unwrap();
    let mob_id = format!("self-hosted-vision-{}", uuid::Uuid::new_v4());
    let spec = |identity: &str, profile: &str| DurableAgentSpec {
        identity: AgentIdentity::parse(identity).unwrap(),
        profile: profile.into(),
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
    };
    let unified = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(self_hosted_vision_definition(&mob_id))
            .meerkat_config(self_hosted_vision_config(&mob_id))
            .persistent_state(state.path())
            .roster_provider(Arc::new(MutableRosterProvider::new(vec![
                spec("agent:seeing", "seeing"),
                spec("agent:blind", "blind"),
            ])))
            .identity_runtime_instance_id("self-hosted-vision-bridge")
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .unwrap();
    let identity_runtime = unified.identity_runtime().unwrap();

    let blind = identity_runtime
        .send(&AgentIdentity::parse("agent:blind").unwrap(), &image_turn())
        .await;
    let seeing = identity_runtime
        .send(
            &AgentIdentity::parse("agent:seeing").unwrap(),
            &image_turn(),
        )
        .await;
    assert!(
        blind.as_ref().is_err_and(|error| {
            format!("{error:?}").contains("target member model cannot accept image input")
        }),
        "a self-hosted model without the flag is refused images: {blind:?}"
    );
    assert!(
        seeing.is_ok(),
        "a vision = true self-hosted model takes the image turn: {seeing:?}"
    );
    let released_unified = shutdown_runtime(&unified, WAIT).await;
    drop((unified, identity_runtime));
    released_unified.wait().await;
    close_mob_state(state, WAIT).await;
}

/// The console's member send checks images with the same source: the
/// `vision = true` self-hosted worker takes the image, the other is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_self_hosted_vision_model_takes_an_image_through_the_console_send() {
    let state = new_state_directory().unwrap();
    let unified = self_hosted_vision_workers(state.path()).await;
    let aggregator = MetaConsoleAggregator::in_memory();
    aggregator.register_runtime_handles_with_policy(
        "vision",
        "",
        unified.mob_runtime().clone(),
        None,
        ConsoleEventStore::new(),
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    let request = |identity: &str| ConsoleSendRequest {
        identity: identity.to_string(),
        content: serde_json::to_value(image_turn()).unwrap(),
        origin: "console".to_string(),
        idempotency_key: format!("image-to-{identity}"),
        handling_mode: None,
        origin_kind: None,
        skill_refs: Vec::new(),
    };

    let blind = aggregator.send(request("blind-worker")).await;
    let seeing = aggregator.send(request("seeing-worker")).await;
    assert!(
        matches!(
            &blind,
            Err(crate::console_aggregator::ConsoleSendError::InvalidContent(message))
                if message.contains("target member model cannot accept image input")
        ),
        "a self-hosted model without the flag is refused images: {blind:?}"
    );
    assert!(
        seeing.is_ok(),
        "a vision = true self-hosted model takes the image: {seeing:?}"
    );
    let stopped = unified.mob_handle().stop().await;
    unified.mob_runtime().stop_runtime_delivery();
    stopped.unwrap();
    let released_unified = shutdown_runtime(&unified, WAIT).await;
    aggregator.unregister_runtime("vision");
    tokio::time::timeout(WAIT, aggregator.history_backfill_converged())
        .await
        .expect("test console history tasks finish after unregistering");
    drop((unified, aggregator));
    released_unified.wait().await;
    close_mob_state(state, WAIT).await;
}

/// The console's member rows (the snapshot walk and `meta/list_members`)
/// show image input for the `vision = true` self-hosted model, so the console
/// offers what the gate admits.
#[tokio::test(flavor = "multi_thread")]
async fn console_member_rows_show_a_self_hosted_model_vision_flag() {
    let state = new_state_directory().unwrap();
    let unified = self_hosted_vision_workers(state.path()).await;
    let expected = BTreeMap::from([
        ("blind-worker".to_string(), false),
        ("seeing-worker".to_string(), true),
    ]);

    let read_model = super::collect_console_snapshot_read_model(
        unified.mob_runtime(),
        None,
        &super::WalkedHook::default(),
    )
    .await;
    let walked = read_model
        .primary_members
        .iter()
        .map(|member| {
            (
                member.agent_identity.clone(),
                member.model_capabilities.image_input,
            )
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(walked, expected, "the console snapshot's member rows");

    let listed = Box::pin(super::handle_console_runtime_rpc(
        unified.mob_runtime(),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        crate::rpc::JsonRpcRequest {
            jsonrpc: crate::rpc::JSONRPC_VERSION.to_string(),
            id: Some(json!(1)),
            method: "meta/list_members".to_string(),
            params: json!({}),
        },
        true,
    ))
    .await;
    let listed = listed["result"]
        .as_array()
        .unwrap_or_else(|| panic!("meta/list_members: {listed:#?}"))
        .iter()
        .map(|row| {
            (
                row["agent_identity"].as_str().unwrap().to_string(),
                row["model_capabilities"]["image_input"].as_bool().unwrap(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    assert_eq!(listed, expected, "the meta/list_members rows");
    let stopped = unified.mob_handle().stop().await;
    unified.mob_runtime().stop_runtime_delivery();
    stopped.unwrap();
    let released_unified = shutdown_runtime(&unified, WAIT).await;
    drop(unified);
    released_unified.wait().await;
    close_mob_state(state, WAIT).await;
}

/// `meta/send_message` to a member checks images with the same source: the
/// `vision = true` self-hosted worker takes the image, the other is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_self_hosted_vision_model_takes_an_image_through_meta_send_message() {
    let state = new_state_directory().unwrap();
    let unified = self_hosted_vision_workers(state.path()).await;
    let send = |member_id: &str| {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/send_message",
            "params": {
                "member_id": member_id,
                "content": serde_json::to_value(image_turn()).unwrap(),
            },
        })
        .to_string()
    };

    let blind: serde_json::Value = serde_json::from_str(
        &crate::rpc::handle_unified_rpc_json(&unified, &send("blind-worker"), WAIT, None, None)
            .await,
    )
    .unwrap();
    let seeing: serde_json::Value = serde_json::from_str(
        &crate::rpc::handle_unified_rpc_json(&unified, &send("seeing-worker"), WAIT, None, None)
            .await,
    )
    .unwrap();
    assert!(
        blind["error"]["message"].as_str().is_some_and(
            |message| message.contains("target member model cannot accept image input")
        ),
        "a self-hosted model without the flag is refused images: {blind:#}"
    );
    assert!(
        seeing["error"].is_null() && !seeing["result"].is_null(),
        "a vision = true self-hosted model takes the image: {seeing:#}"
    );
    let stopped = unified.mob_handle().stop().await;
    unified.mob_runtime().stop_runtime_delivery();
    stopped.unwrap();
    let released_unified = shutdown_runtime(&unified, WAIT).await;
    drop(unified);
    released_unified.wait().await;
    close_mob_state(state, WAIT).await;
}

/// `meta/cross_mob/send` to a member of another mob of the same process
/// checks images as `meta/send_message` to that member does: the worker
/// whose model takes no image is refused the image turn, with the direct
/// send's words, and the `vision = true` worker takes it. A text turn to
/// the worker that takes no image is taken as before.
#[tokio::test(flavor = "multi_thread")]
async fn a_cross_mob_send_checks_images_as_a_direct_send_to_the_member_does() {
    let sender_state = new_state_directory().unwrap();
    let receiver_state = new_state_directory().unwrap();
    let mut sender = self_hosted_vision_workers(sender_state.path()).await;
    let mut receiver = self_hosted_vision_workers(receiver_state.path()).await;
    let (sender_mob, receiver_mob) = (sender.mob_id(), receiver.mob_id());
    let directory = crate::contact_directory::ContactDirectory::from_toml(&format!(
        "[mobs]\n\"{sender_mob}\" = \"inproc\"\n\"{receiver_mob}\" = \"inproc\""
    ))
    .unwrap();
    sender.set_contact_directory(directory.clone());
    receiver.set_contact_directory(directory);
    sender.register_peer_runtime(&receiver).await;
    let send_content = |member_id: &str, content: ContentInput| {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/cross_mob/send",
            "params": {
                "from_member_id": "seeing-worker",
                "remote_member_id": member_id,
                "remote_mob_id": receiver_mob,
                "content": serde_json::to_value(content).unwrap(),
            },
        })
        .to_string()
    };
    let send = |member_id: &str| send_content(member_id, image_turn());

    let text: serde_json::Value = serde_json::from_str(
        &crate::rpc::handle_unified_rpc_json(
            &sender,
            &send_content(
                "blind-worker",
                ContentInput::Text("status: green".to_string()),
            ),
            WAIT,
            None,
            None,
        )
        .await,
    )
    .unwrap();
    assert!(
        text["error"].is_null() && text["result"]["accepted"] == json!(true),
        "a text turn to a member whose model takes no image is taken: {text:#}"
    );
    let blind: serde_json::Value = serde_json::from_str(
        &crate::rpc::handle_unified_rpc_json(&sender, &send("blind-worker"), WAIT, None, None)
            .await,
    )
    .unwrap();
    let seeing: serde_json::Value = serde_json::from_str(
        &crate::rpc::handle_unified_rpc_json(&sender, &send("seeing-worker"), WAIT, None, None)
            .await,
    )
    .unwrap();
    assert!(
        blind["error"]["message"].as_str().is_some_and(
            |message| message.contains("target member model cannot accept image input")
        ),
        "a member whose model takes no image is refused it across mobs too: {blind:#}"
    );
    assert!(
        seeing["error"].is_null() && seeing["result"]["accepted"] == json!(true),
        "a vision = true self-hosted model takes the image across mobs: {seeing:#}"
    );
    for unified in [sender, receiver] {
        let stopped = unified.mob_handle().stop().await;
        unified.mob_runtime().stop_runtime_delivery();
        stopped.unwrap();
        let released_unified = shutdown_runtime(&unified, WAIT).await;
        drop(unified);
        released_unified.wait().await;
    }
    close_mob_state(sender_state, WAIT).await;
    close_mob_state(receiver_state, WAIT).await;
}

/// A `meta/cross_mob/send` the send refuses for its sending member answers
/// that refusal and nothing about the remote member: the sender is judged
/// first, so the answer is the same bytes whether the request holds an
/// image the remote member's model cannot take, or text.
#[tokio::test(flavor = "multi_thread")]
async fn a_cross_mob_send_refused_for_its_sender_says_nothing_of_the_remote_member() {
    let sender_state = new_state_directory().unwrap();
    let receiver_state = new_state_directory().unwrap();
    let mut sender = self_hosted_vision_workers(sender_state.path()).await;
    let mut receiver = self_hosted_vision_workers(receiver_state.path()).await;
    let (sender_mob, receiver_mob) = (sender.mob_id(), receiver.mob_id());
    let directory = crate::contact_directory::ContactDirectory::from_toml(&format!(
        "[mobs]\n\"{sender_mob}\" = \"inproc\"\n\"{receiver_mob}\" = \"inproc\""
    ))
    .unwrap();
    sender.set_contact_directory(directory.clone());
    receiver.set_contact_directory(directory);
    sender.register_peer_runtime(&receiver).await;
    // A generated alias names a durable identity's incarnation; this mob
    // has no identity runtime to judge one, so the send refuses the sender.
    let send = |content: ContentInput| {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/cross_mob/send",
            "params": {
                "from_member_id": "rt:ghost:1",
                "remote_member_id": "blind-worker",
                "remote_mob_id": receiver_mob,
                "content": serde_json::to_value(content).unwrap(),
            },
        })
        .to_string()
    };

    let with_text = crate::rpc::handle_unified_rpc_json(
        &sender,
        &send(ContentInput::Text("status: green".to_string())),
        WAIT,
        None,
        None,
    )
    .await;
    let with_image =
        crate::rpc::handle_unified_rpc_json(&sender, &send(image_turn()), WAIT, None, None).await;
    let refusal: serde_json::Value = serde_json::from_str(&with_text).unwrap();
    assert!(
        refusal["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("rt:ghost:1")),
        "the send refuses a sender it cannot judge: {refusal:#}"
    );
    assert_eq!(
        with_image, with_text,
        "a refused sender reads the same bytes with and without an image"
    );
    for unified in [sender, receiver] {
        let stopped = unified.mob_handle().stop().await;
        unified.mob_runtime().stop_runtime_delivery();
        stopped.unwrap();
        let released_unified = shutdown_runtime(&unified, WAIT).await;
        drop(unified);
        released_unified.wait().await;
    }
    close_mob_state(sender_state, WAIT).await;
    close_mob_state(receiver_state, WAIT).await;
}

/// A caller a control listener admits for `members`, and the grants that
/// admit it.
fn granted_caller(
    members: &[&str],
) -> (
    Arc<crate::GatewayPeerKeys>,
    crate::runtime::cross_mob_control::ControlGrantTable,
) {
    use crate::runtime::cross_mob_control::{
        ControlGrant, ControlGrantTable, ControlMemberScope, ControlVerb,
    };
    let caller = Arc::new(crate::GatewayPeerKeys::ephemeral());
    let mut grants = ControlGrantTable::new();
    grants.insert(
        caller.pubkey_bytes(),
        ControlGrant::new(
            "peer-gateway",
            ControlVerb::member_plane(),
            ControlMemberScope::members(members.iter().copied()),
        ),
    );
    (caller, grants)
}

/// The control channel of `receiver`'s listener as `caller` dials it, with
/// the gateway's key pinned.
fn control_channel_to(
    receiver: &mut UnifiedRuntime,
    caller: Arc<crate::GatewayPeerKeys>,
) -> crate::runtime::cross_mob_remote::RemoteMobProxy {
    let server_keys = crate::GatewayPeerKeys::ephemeral();
    receiver.set_gateway_peer_keys(server_keys.clone());
    let address = receiver
        .control_listener_advertised_address()
        .expect("listener bound");
    let entry = crate::contact_directory::ContactEntry {
        mob_id: receiver.mob_id(),
        transport: crate::contact_directory::MobTransport::Tcp(
            address
                .strip_prefix("tcp://")
                .expect("tcp listener address")
                .to_string(),
        ),
        pubkey: Some(server_keys.pubkey_bytes()),
        require_signed_control: Some(true),
    };
    crate::runtime::cross_mob_remote::RemoteMobProxy::from_entry_with_caller(&entry, Some(caller))
        .expect("valid contact")
        .expect("tcp proxy")
}

/// A peer gateway's `Inject` to a member that is no durable identity checks
/// images as a direct send to that member does: the worker whose model
/// takes no image is refused the image turn, in the direct send's words,
/// the `vision = true` worker takes it, and a text turn to the worker that
/// takes no image is taken as before.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_gateways_inject_checks_images_as_a_direct_send_to_the_member_does() {
    let state = new_state_directory().unwrap();
    let (caller, grants) = granted_caller(&["blind-worker", "seeing-worker"]);
    let mut receiver = self_hosted_vision_workers_with(state.path(), Some(grants)).await;
    let channel = control_channel_to(&mut receiver, caller);
    let image = serde_json::to_value(image_turn()).unwrap();
    let text = serde_json::to_value(ContentInput::Text("status: green".to_string())).unwrap();

    let taken = channel.inject_message("blind-worker", text).await;
    assert!(
        taken.is_ok(),
        "a text turn to a member whose model takes no image is taken: {taken:?}"
    );
    let blind = channel.inject_message("blind-worker", image.clone()).await;
    assert!(
        blind.as_ref().is_err_and(|refusal| {
            let refusal = format!("{refusal:?}");
            refusal.contains("mob_error")
                && refusal.contains("target member model cannot accept image input")
        }),
        "a member whose model takes no image is refused it by a peer gateway too: {blind:?}"
    );
    let seeing = channel.inject_message("seeing-worker", image).await;
    assert!(
        seeing.is_ok(),
        "a vision = true self-hosted model takes the image from a peer gateway: {seeing:?}"
    );
    let stopped = receiver.mob_handle().stop().await;
    receiver.mob_runtime().stop_runtime_delivery();
    stopped.unwrap();
    let released_receiver = shutdown_runtime(&receiver, WAIT).await;
    drop((receiver, channel));
    released_receiver.wait().await;
    close_mob_state(state, WAIT).await;
}

/// A runtime with one turn-driven member, `desk`, whose model requests
/// `client` records.
async fn report_desk(state: &std::path::Path, client: RecordingClient) -> UnifiedRuntime {
    report_desk_built(state, client, DeskBuild::default()).await
}

/// [`report_desk`], with a control listener on a loopback port that admits
/// the callers of `grants` when given.
async fn report_desk_with(
    state: &std::path::Path,
    client: RecordingClient,
    grants: Option<crate::runtime::cross_mob_control::ControlGrantTable>,
) -> UnifiedRuntime {
    report_desk_built(
        state,
        client,
        DeskBuild {
            grants,
            ..DeskBuild::default()
        },
    )
    .await
}

/// How a report desk is built.
#[derive(Default)]
struct DeskBuild {
    /// A control listener on a loopback port that admits these callers.
    grants: Option<crate::runtime::cross_mob_control::ControlGrantTable>,
    /// A contact directory handed to the builder.
    contacts: Option<crate::contact_directory::ContactDirectory>,
    /// The desk runs as an autonomous host, which takes no injected
    /// context; turn-driven otherwise.
    autonomous: bool,
    /// The desk is a durable identity of an identity runtime the builder
    /// installs, not a spawned member.
    identity: bool,
}

/// The roster of an identity-first report desk: the one identity `desk`.
struct DeskIdentity;

#[async_trait::async_trait]
impl crate::identity_first::contracts::RosterProvider for DeskIdentity {
    async fn roster(
        &self,
        _context: &crate::identity_first::RosterContext,
    ) -> Result<Vec<DurableAgentSpec>, crate::identity_first::RosterError> {
        Ok(vec![DurableAgentSpec {
            identity: AgentIdentity::parse("desk").unwrap(),
            profile: "desk".into(),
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
        }])
    }
}

/// A runtime with one member, `desk`, whose model requests `client`
/// records, built as `build` says.
async fn report_desk_built(
    state: &std::path::Path,
    client: RecordingClient,
    build: DeskBuild,
) -> UnifiedRuntime {
    let mode = if build.autonomous {
        "autonomous_host"
    } else {
        "turn_driven"
    };
    let mut builder = UnifiedRuntimeBuilder::default()
        .definition(
            MobDefinition::from_toml(&format!(
                r#"
[mob]
id = "report-desk-{}"
[profiles.desk]
model = "gpt-5.5"
external_addressable = true
runtime_mode = "{mode}"
[profiles.desk.tools]
comms = true
"#,
                uuid::Uuid::new_v4()
            ))
            .unwrap(),
        )
        .persistent_state(state)
        .comms(true)
        .default_llm_client(Arc::new(client));
    if let Some(grants) = build.grants {
        builder = builder
            .control_listen("tcp://127.0.0.1:0")
            .control_grants(grants);
    }
    if let Some(contacts) = build.contacts {
        builder = builder.contact_directory(contacts);
    }
    if build.identity {
        builder = builder
            .continuity_from_state_dir(state)
            .await
            .unwrap()
            .roster_provider(Arc::new(DeskIdentity))
            .identity_runtime_instance_id("report-desk");
    }
    let unified = Box::pin(builder.build()).await.unwrap();
    if !build.identity {
        unified
            .mob_handle()
            .spawn_spec(meerkat_mob::SpawnMemberSpec::from_wire(
                "desk".to_string(),
                "desk".to_string(),
                None,
                None,
                None,
            ))
            .await
            .unwrap();
    }
    unified
}

/// The model request `client` records after its first `after` requests.
/// The report events the desk's merged events hold, read once `owed` of
/// them are there. The host publishes the event after the delivery and the
/// member event forwarder carries it to the drain, so the row waits for the
/// fact, bounded, and judges what it then reads.
async fn report_received_events(desk: &UnifiedRuntime, owed: usize) -> Vec<serde_json::Value> {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        desk.drain_mob_agent_events().await.unwrap();
        let events: Vec<serde_json::Value> = desk
            .module_events()
            .await
            .into_iter()
            .filter(|envelope| {
                matches!(
                    &envelope.event,
                    crate::types::UnifiedEvent::Agent { event_type, .. }
                        if event_type == "cross_mob_report_received"
                )
            })
            .map(|envelope| serde_json::to_value(&envelope.event).unwrap())
            .collect();
        if events.len() >= owed || tokio::time::Instant::now() >= deadline {
            return events;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

async fn request_after(client: &RecordingClient, after: usize) -> LlmRequest {
    let mut seen = client.seen.subscribe();
    tokio::time::timeout(WAIT, seen.wait_for(|count| *count > after))
        .await
        .expect("the delivery reached the member's model")
        .expect("the client is alive");
    client.requests.lock().unwrap()[after].clone()
}

/// How many messages of `request`, of any kind, hold `text` as it was
/// sent.
fn messages_holding(request: &LlmRequest, text: &str) -> usize {
    request
        .messages
        .iter()
        .filter(|message| serde_json::to_string(message).unwrap().contains(text))
        .count()
}

/// The first request `client` was sent whose messages hold `text`, waited
/// for: a member that runs autonomously takes a delivery in a turn of its
/// own choosing, behind whatever it is doing.
async fn request_holding(client: &RecordingClient, text: &str) -> LlmRequest {
    let mut seen = client.seen.subscribe();
    tokio::time::timeout(WAIT, async {
        loop {
            let found = {
                let requests = client.requests.lock().unwrap();
                requests
                    .iter()
                    .find(|request| messages_holding(request, text) > 0)
                    .cloned()
            };
            if let Some(request) = found {
                return request;
            }
            seen.changed().await.expect("the client is alive");
        }
    })
    .await
    .expect("the delivery reached the member's model")
}

/// The user messages of `request` in order: whether each is injected
/// context, and its text.
fn user_rows(request: &LlmRequest) -> Vec<(bool, String)> {
    request
        .messages
        .iter()
        .filter_map(|message| match message {
            Message::User(user) => Some((
                user.transcript_role == TranscriptUserRole::InjectedContext,
                user.text_content(),
            )),
            _ => None,
        })
        .collect()
}

/// The last two user messages of `request`: whether each is injected
/// context, and its text.
fn last_two_user_rows(request: &LlmRequest) -> Vec<(bool, String)> {
    let rows = user_rows(request);
    rows[rows.len().saturating_sub(2)..].to_vec()
}

/// A message one mob sends a member of another reaches that member's model
/// behind a host row that says it is a report from another mob, in a
/// transcript role no sender's content takes, and every reader of the
/// member's events gets one event with the source's kind. Neither names the
/// sending mob: sent by one mob or by another, the row and the event are
/// the same bytes, and a request that claims a mob in its parameters
/// changes neither. The sender's answer is what it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_report_from_another_mob_names_its_source_kind_and_no_mob() {
    const REPORT: &str = "status: green";
    let states: Vec<tempfile::TempDir> = (0..3).map(|_| new_state_directory().unwrap()).collect();
    let client = RecordingClient::new();
    let mut desk = report_desk(states[0].path(), client.clone()).await;
    let mut alpha = self_hosted_vision_workers(states[1].path()).await;
    let mut beta = self_hosted_vision_workers(states[2].path()).await;
    let (desk_mob, alpha_mob, beta_mob) = (desk.mob_id(), alpha.mob_id(), beta.mob_id());
    let directory = crate::contact_directory::ContactDirectory::from_toml(&format!(
        "[mobs]\n\"{desk_mob}\" = \"inproc\"\n\"{alpha_mob}\" = \"inproc\"\n\"{beta_mob}\" = \"inproc\""
    ))
    .unwrap();
    for runtime in [&mut desk, &mut alpha, &mut beta] {
        runtime.set_contact_directory(directory.clone());
    }
    alpha.register_peer_runtime(&desk).await;
    beta.register_peer_runtime(&desk).await;
    let report = |claims: serde_json::Value| {
        let mut params = json!({
            "from_member_id": "seeing-worker",
            "remote_member_id": "desk",
            "remote_mob_id": desk_mob,
            "content": serde_json::to_value(ContentInput::Text(REPORT.to_string())).unwrap(),
        });
        for (key, value) in claims.as_object().into_iter().flatten() {
            params[key.as_str()] = value.clone();
        }
        json!({ "jsonrpc": "2.0", "id": 1, "method": "meta/cross_mob/send", "params": params })
            .to_string()
    };
    let scenes = [
        ("sent by the first mob", &alpha, json!({})),
        ("sent by the second mob", &beta, json!({})),
        (
            "sent by the first mob, claiming the second in its parameters",
            &alpha,
            json!({
                "source_mob_id": beta_mob,
                "from_mob_id": beta_mob,
                "source": { "kind": "mob", "mob_id": beta_mob },
            }),
        ),
    ];

    for (scene, sender, claims) in &scenes {
        let before = client.requests.lock().unwrap().len();
        let answer: serde_json::Value = serde_json::from_str(
            &crate::rpc::handle_unified_rpc_json(sender, &report(claims.clone()), WAIT, None, None)
                .await,
        )
        .unwrap();
        assert!(answer["error"].is_null(), "{scene}: {answer:#}");
        let mut answered: Vec<&str> = answer["result"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        answered.sort_unstable();
        assert_eq!(
            answered,
            [
                "accepted",
                "from_member_id",
                "remote_member_id",
                "remote_mob_id",
                "session_id"
            ],
            "{scene}: the sender's answer is what it was: {answer:#}"
        );
        let request = request_after(&client, before).await;
        assert_eq!(
            last_two_user_rows(&request),
            [
                (true, "Report from another mob".to_string()),
                (false, REPORT.to_string())
            ],
            "{scene}: the member's model reads the host row right before the report"
        );
    }

    let events: Vec<String> = report_received_events(&desk, scenes.len())
        .await
        .iter()
        .map(serde_json::Value::to_string)
        .collect();
    assert_eq!(
        events.len(),
        scenes.len(),
        "one event for each report: {events:#?}"
    );
    let event: serde_json::Value = serde_json::from_str(&events[0]).unwrap();
    assert_eq!(
        event["payload"],
        json!({ "type": "cross_mob_report_received", "source": { "kind": "mob" } }),
        "{event:#}"
    );
    for (later, (scene, _, _)) in events.iter().zip(&scenes) {
        assert_eq!(
            later, &events[0],
            "{scene}: the event is the same bytes whichever mob sent"
        );
        assert!(
            !later.contains(alpha_mob.as_str()) && !later.contains(beta_mob.as_str()),
            "{scene}: the event names no sending mob: {later}"
        );
    }
    for unified in [desk, alpha, beta] {
        let stopped = unified.mob_handle().stop().await;
        unified.mob_runtime().stop_runtime_delivery();
        stopped.unwrap();
        let released_unified = shutdown_runtime(&unified, WAIT).await;
        drop(unified);
        released_unified.wait().await;
    }
    for state in states {
        close_mob_state(state, WAIT).await;
    }
}

/// Ordinary text is not interpreted as a report. A structured send to the
/// same member carries the sender's fields separately from the host's source.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_cross_mob_receiver_distinguishes_plain_text_from_a_structured_report() {
    let target_dir = new_state_directory().unwrap();
    let sender_dir = new_state_directory().unwrap();
    let client = RecordingClient::new();
    let mut target = report_desk(target_dir.path(), client.clone()).await;
    let mut sender = self_hosted_vision_workers(sender_dir.path()).await;
    let target_id = target.mob_id();
    let directory = crate::contact_directory::ContactDirectory::from_toml(&format!(
        "[mobs]\n\"{target_id}\" = \"inproc\""
    ))
    .unwrap();
    sender.set_contact_directory(directory.clone());
    target.set_contact_directory(directory);
    sender.register_peer_runtime(&target).await;

    let plain = "status: completed; this is ordinary message text";
    let before = client.requests.lock().unwrap().len();
    let answer = send_report(&sender, &target_id, plain).await;
    assert_eq!(answer["result"]["accepted"], true, "{answer}");
    let first = request_after(&client, before).await;
    assert_eq!(
        last_two_user_rows(&first),
        [
            (true, "Report from another mob".into()),
            (false, plain.into())
        ]
    );
    let source_only = json!({"type": "cross_mob_report_received", "source": {"kind": "mob"}});
    let events = report_received_events(&target, 1).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["payload"], source_only);

    let fields = json!({
        "status": "blocked",
        "links": [{"kind": "issue", "id": "example-3", "url": "https://example.invalid/3"}],
        "evidence_refs": [{"kind": "artifact", "id": "sample-7"}]
    });
    let request = json!({"jsonrpc": "2.0", "id": 2, "method": "meta/cross_mob/send", "params": {
        "from_member_id": "seeing-worker", "remote_mob_id": target_id, "remote_member_id": "desk",
        "content": {"kind": "report", "content": plain, "sender_report": fields}
    }});
    let refused_marker = "unsupported-report-must-not-arrive";
    let mut unsupported = request["params"]["content"].clone();
    unsupported["kind"] = json!("unsupported");
    let mut over_limit = request["params"]["content"].clone();
    over_limit["sender_report"]["links"] =
        json!(vec![json!({"kind": "issue", "id": "sample"}); 17]);
    let mut claimed_source = request["params"]["content"].clone();
    claimed_source["sender_report"]["source"] = json!({"kind": "mob"});
    for mut envelope in [unsupported, over_limit, claimed_source] {
        envelope["content"] = json!(refused_marker);
        let mut bad = request.clone();
        bad["params"]["content"] = envelope;
        bad["params"]["message"] = json!(refused_marker);
        let refusal: serde_json::Value = serde_json::from_str(
            &crate::rpc::handle_unified_rpc_json(&sender, &bad.to_string(), WAIT, None, None).await,
        )
        .unwrap();
        assert_eq!(refusal["error"]["code"], -32602, "{refusal}");
    }
    let answer: serde_json::Value = serde_json::from_str(
        &crate::rpc::handle_unified_rpc_json(&sender, &request.to_string(), WAIT, None, None).await,
    )
    .unwrap();
    assert_eq!(answer["result"]["accepted"], true, "{answer}");
    let events = report_received_events(&target, 2).await;
    assert_eq!(events.len(), 2);
    let payloads: Vec<_> = events.iter().map(|event| &event["payload"]).collect();
    assert!(payloads.contains(&&source_only));
    let structured = json!({
        "type": "cross_mob_report_received",
        "source": {"kind": "mob"},
        "sender_report": fields
    });
    assert!(payloads.contains(&&structured));
    let received = request_holding(&client, "sample-7").await;
    assert_eq!(messages_holding(&received, refused_marker), 0);
    let message = received
        .messages
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::User(message) => Some(message),
            _ => None,
        })
        .expect("the report reached the receiving member");
    let blocks: Vec<_> = message
        .content
        .iter()
        .filter_map(|block| block.structured_data())
        .collect();
    assert_eq!(blocks.len(), 1, "one sender report block");
    let delivered: serde_json::Value = serde_json::from_str(blocks[0].get()).unwrap();
    assert_eq!(delivered, json!({"sender_report": fields}));
    let rows = last_two_user_rows(&received);
    let [(true, host_text), (false, sender_text)] = rows.as_slice() else {
        panic!("expected a host source row before the sender's report: {rows:?}");
    };
    assert_eq!(host_text, "Report from another mob");
    for value in [plain, "blocked", "https://example.invalid/3", "sample-7"] {
        assert!(
            sender_text.contains(value),
            "the receiver was not shown {value}"
        );
    }
    for runtime in [target, sender] {
        runtime.mob_handle().stop().await.unwrap();
        runtime.mob_runtime().stop_runtime_delivery();
        let released_runtime = shutdown_runtime(&runtime, WAIT).await;
        drop(runtime);
        released_runtime.wait().await;
    }
    close_mob_state(target_dir, WAIT).await;
    close_mob_state(sender_dir, WAIT).await;
}

/// A first delivery seats a registered identity that had no native member at
/// address lookup. Its receipt belongs to the incarnation that took the work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_mob_receipt_follows_the_incarnation_seated_by_admission() {
    let target_dir = new_state_directory().unwrap();
    let sender_dir = new_state_directory().unwrap();
    let client = RecordingClient::new();
    let target = report_desk_built(
        target_dir.path(),
        client.clone(),
        DeskBuild {
            identity: true,
            ..DeskBuild::default()
        },
    )
    .await;
    let mut sender = self_hosted_vision_workers(sender_dir.path()).await;
    let mob_id = target.mob_id();
    sender.set_contact_directory(
        crate::contact_directory::ContactDirectory::from_toml(&format!(
            "[mobs]\n\"{mob_id}\" = \"inproc\""
        ))
        .unwrap(),
    );
    sender.register_peer_runtime(&target).await;
    let view = target.identity_runtime().unwrap();
    let identities = view.runtime();
    let template = identities
        .registered_spec(&AgentIdentity::parse("desk").unwrap())
        .await
        .unwrap()
        .spec;
    let handle = target.mob_handle();
    let send = async |name: &str, content: serde_json::Value| {
        let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "meta/cross_mob/send", "params": {
            "from_member_id": "seeing-worker", "remote_mob_id": mob_id,
            "remote_member_id": name, "content": content,
        }});
        let answer: serde_json::Value = serde_json::from_str(
            &crate::rpc::handle_unified_rpc_json(&sender, &rpc.to_string(), WAIT, None, None).await,
        )
        .unwrap();
        assert_eq!(answer["result"]["accepted"], true, "{answer}");
    };
    let fields = json!({"status": "blocked", "links": [], "evidence_refs": []});
    let mut expected = Vec::new();
    for (name, tagged) in [("plain-desk", false), ("report-desk", true)] {
        let identity = AgentIdentity::parse(name).unwrap();
        let lock = identities.lifecycle_lock_for(&identity).await;
        {
            let _guard = lock.lock().await;
            identities
                .register_locked(DurableAgentSpec {
                    identity,
                    ..template.clone()
                })
                .await;
        }
        let member = crate::member_comms_id::roster_member_id_for_supplied_id(name);
        assert!(handle.get_member(&member).await.unwrap().is_none());
        let before = client.requests.lock().unwrap().len();
        let body = format!("first message for {name}");
        let content = if tagged {
            json!({"kind": "report", "content": body, "sender_report": fields})
        } else {
            json!(body)
        };
        send(name, content).await;
        let request = request_after(&client, before).await;
        assert!(messages_holding(&request, &body) > 0);
        // Only this first delivery can create the member in this fixture.
        let seated = handle.get_member(&member).await.unwrap().unwrap();
        expected.push((
            crate::member_comms_id::runtime_event_alias(&seated.agent_runtime_id),
            tagged,
        ));
    }
    // A final ordinary receipt on the same host queue follows both sends. Once
    // it reaches the drain, a missing earlier receipt is a failure, not a wait.
    send("desk", json!("end of receipts")).await;
    let desk = handle
        .get_member(&crate::member_comms_id::mob_member_id("desk"))
        .await
        .unwrap()
        .unwrap();
    let last = crate::member_comms_id::runtime_event_alias(&desk.agent_runtime_id);
    let receipts = tokio::time::timeout(WAIT, async {
        loop {
            target.drain_mob_agent_events().await.unwrap();
            let receipts: Vec<_> = target
                .module_events()
                .await
                .into_iter()
                .filter_map(|row| match row.event {
                    crate::types::UnifiedEvent::Agent {
                        agent_id,
                        event_type,
                        payload,
                    } if event_type == crate::cross_mob_source::REPORT_RECEIVED_EVENT => {
                        Some((agent_id, payload.unwrap()))
                    }
                    _ => None,
                })
                .collect();
            if receipts.iter().any(|(id, _)| id == &last) {
                break receipts;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("B forwarded the final receipt");
    assert_eq!(receipts.len(), 3, "B's own receipts: {receipts:?}");
    for (id, tagged) in expected {
        let (_, payload) = receipts
            .iter()
            .find(|(actual, _)| *actual == id)
            .expect("receipt of the admitted incarnation");
        assert_eq!(payload["source"], json!({"kind": "mob"}));
        assert_eq!(payload.get("sender_report"), tagged.then_some(&fields));
    }
    sender.mob_handle().stop().await.unwrap();
    sender.mob_runtime().stop_runtime_delivery();
    drop(view);
    let released_target = shutdown_runtime(&target, WAIT).await;
    let released_sender = shutdown_runtime(&sender, WAIT).await;
    drop((sender, target, handle));
    released_target.wait().await;
    released_sender.wait().await;
    close_mob_state(target_dir, WAIT).await;
    close_mob_state(sender_dir, WAIT).await;
}

#[derive(Clone, Copy, Debug)]
enum DeskReplacement {
    BeforeAdmission,
    AfterAdmission,
}

/// The stock bridge admits exactly once. Keep its actual receipt as the test's
/// witness, and commit one replacement on the chosen side of that admission.
/// The event publisher sees neither the witness nor the replacement operation.
struct ObserveDeskAdmission<'a> {
    stock: &'a MobSessionBridge,
    handle: &'a meerkat_mob::MobHandle,
    member: &'a meerkat_mob::AgentIdentity,
    when: DeskReplacement,
    witness: std::sync::OnceLock<(
        meerkat_mob::WorkDeliveryReceipt,
        meerkat_mob::AgentRuntimeId,
    )>,
}

#[async_trait::async_trait]
impl SessionBridge for ObserveDeskAdmission<'_> {
    async fn deliver_admitted_with_recipient(
        &self,
        target: &AgentRuntimeId,
        delivery: &BridgeDelivery,
    ) -> Result<(meerkat_mob::WorkDeliveryReceipt, BridgeTurnReceipt), BridgeError> {
        let replace = || self.handle.respawn(self.member.clone(), None);
        let admit = || self.stock.deliver_admitted_with_recipient(target, delivery);
        let (accepted, successor) = match self.when {
            DeskReplacement::BeforeAdmission => {
                let successor = replace().await.unwrap();
                (admit().await?, successor)
            }
            DeskReplacement::AfterAdmission => {
                let accepted = admit().await?;
                (accepted, replace().await.unwrap())
            }
        };
        assert!(
            self.witness
                .set((accepted.0.clone(), successor.runtime_id().clone()))
                .is_ok(),
            "more than one admission for one report"
        );
        Ok(accepted)
    }

    async fn deliver_admitted(
        &self,
        _: &AgentRuntimeId,
        _: BridgeDelivery,
    ) -> Result<SessionId, BridgeError> {
        panic!("a bridge with a native receipt must not submit through the ordinary door as well")
    }

    async fn create_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        draft: &AgentBuildDraft,
    ) -> Result<MemberRuntimeBinding, BridgeError> {
        self.stock.create_session(identity, spec, draft).await
    }

    async fn resume_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        draft: &AgentBuildDraft,
        session: &SessionId,
        role: Option<&meerkat_mob::ProfileName>,
    ) -> Result<ResumeSessionOutcome, BridgeError> {
        self.stock
            .resume_session(identity, spec, draft, session, role)
            .await
    }

    async fn checkpoint_session(
        &self,
        target: &AgentRuntimeId,
        session: &SessionId,
    ) -> Result<SessionSnapshot, BridgeError> {
        self.stock.checkpoint_session(target, session).await
    }

    async fn retire_member(&self, target: &AgentRuntimeId) -> Result<(), BridgeError> {
        self.stock.retire_member(target).await
    }
}

async fn report_desk_with_event_log(state: &std::path::Path) -> (UnifiedRuntime, MobSessionBridge) {
    use crate::unified_runtime::EventLogConfig;

    let mut desk = report_desk(state, RecordingClient::new()).await;
    desk.start_event_log(EventLogConfig {
        store: crate::rpc_gateway::stock_event_log_store_in_tests(),
        batch_size: 1,
        ..EventLogConfig::default()
    });
    let stock = MobSessionBridge::with_session_service(
        desk.mob_handle(),
        desk.mob_runtime().session_service().cloned().unwrap(),
    );
    (desk, stock)
}

async fn deliver_desk_report(
    desk: &UnifiedRuntime,
    bridge: &dyn SessionBridge,
    target: &AgentRuntimeId,
    body: &serde_json::Value,
) -> Result<SessionId, BridgeError> {
    use crate::cross_mob_source::{CrossMobContent, CrossMobSource, ReceivingReport};

    let (content, report) = CrossMobContent::decode(body)
        .unwrap()
        .into_delivery()
        .unwrap();
    let source = CrossMobSource::Mob;
    let notice = ReceivingReport::new(
        Some(&desk.host_member_events()),
        &desk.mob_handle(),
        source,
        report,
    );
    let mut delivery = BridgeDelivery::new(content, HandlingMode::Queue);
    delivery.injected_context.push(source.context_row());
    notice.deliver(bridge, target, delivery).await
}

/// The marker is not a report or a submission. Once B stores it, the host
/// queue has forwarded all preceding notices. Exclude only the marker itself.
async fn stored_desk_reports(
    desk: &UnifiedRuntime,
    marker_target: &meerkat_mob::AgentRuntimeId,
) -> Vec<crate::unified_runtime::PersistedEvent> {
    stored_desk_reports_through(desk, marker_target, "fixture_receipts_end", None)
        .await
        .1
}

/// Return the marker's stored sequence and the report rows strictly after
/// `after_seq` (if given) and before that marker. Do not filter by member:
/// a notice sent to the wrong generation must still count.
async fn stored_desk_reports_through(
    desk: &UnifiedRuntime,
    marker_target: &meerkat_mob::AgentRuntimeId,
    marker_type: &'static str,
    after_seq: Option<u64>,
) -> (u64, Vec<crate::unified_runtime::PersistedEvent>) {
    use crate::cross_mob_source::REPORT_RECEIVED_EVENT;
    use crate::unified_runtime::{EventQuery, HostMemberEvent};

    let handle = desk.mob_handle();
    let store = desk.event_log_store().unwrap();
    desk.host_member_events().publish(HostMemberEvent {
        mob_id: handle.mob_id().clone(),
        mob_incarnation: handle.incarnation(),
        runtime_id: marker_target.clone(),
        event_type: marker_type,
        payload: json!({}),
    });
    let query = EventQuery {
        after_seq,
        event_types: vec![REPORT_RECEIVED_EVENT.into(), marker_type.into()],
        ..EventQuery::default()
    };
    tokio::time::timeout(WAIT, async {
        loop {
            desk.drain_mob_agent_events().await.unwrap();
            let mut rows = store.query(query.clone()).await.unwrap();
            if let Some(marker) = rows.pop_if(|row| {
                matches!(&row.event, crate::UnifiedEvent::Agent { event_type, .. } if event_type == marker_type)
            }) {
                break (marker.seq, rows);
            }
            tokio::task::yield_now().await;
        }
    }).await.expect("B stored the end marker")
}

/// A replacement before acceptance takes the work; a replacement after it
/// does not inherit the notice. In both cases B's own stored event is checked
/// against the receipt of the single stock submission, not a roster read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_mob_event_log_names_the_admitted_generation_across_replacement() {
    use crate::cross_mob_source::REPORT_RECEIVED_EVENT;
    use crate::member_comms_id::{mob_member_id, public_runtime_alias, runtime_event_alias};

    let state = new_state_directory().unwrap();
    let (desk, stock) = report_desk_with_event_log(state.path()).await;
    let handle = desk.mob_handle();
    let member = mob_member_id("desk");
    let fields = json!({"status": "blocked", "links": [], "evidence_refs": []});
    let mut expected = Vec::new();
    for tagged in [false, true] {
        for when in [
            DeskReplacement::AfterAdmission,
            DeskReplacement::BeforeAdmission,
        ] {
            handle.ensure_member_live(&member).await.unwrap();
            let addressed = handle
                .get_member(&member)
                .await
                .unwrap()
                .unwrap()
                .agent_runtime_id;
            let target = AgentRuntimeId::parse(&public_runtime_alias(&addressed)).unwrap();
            let body = if tagged {
                json!({"kind": "report", "content": "desk update", "sender_report": fields})
            } else {
                json!("desk update")
            };
            let observed = ObserveDeskAdmission {
                stock: &stock,
                handle: &handle,
                member: &member,
                when,
                witness: Default::default(),
            };
            // Session resolution is a separate result, not evidence of admission.
            let _session_answer = deliver_desk_report(&desk, &observed, &target, &body).await;
            let (accepted, successor) = observed.witness.into_inner().expect("stock admission");
            assert_ne!(addressed, successor, "the desk was replaced");
            match when {
                DeskReplacement::BeforeAdmission => assert_eq!(accepted.runtime_id(), &successor),
                DeskReplacement::AfterAdmission => assert_eq!(accepted.runtime_id(), &addressed),
            }
            expected.push((accepted, when, tagged));
        }
    }
    let rows = stored_desk_reports(&desk, expected.last().unwrap().0.runtime_id()).await;
    assert_eq!(rows.len(), expected.len(), "one notice per admission");
    for (row, (accepted, when, tagged)) in rows.iter().zip(expected) {
        let expected_id = runtime_event_alias(accepted.runtime_id());
        assert_eq!(
            row.member_id.as_deref(),
            Some(expected_id.as_str()),
            "{when:?}"
        );
        let crate::UnifiedEvent::Agent {
            agent_id,
            event_type,
            payload,
        } = &row.event
        else {
            panic!("stored notice was not a member event");
        };
        assert_eq!(agent_id, &expected_id, "{when:?}");
        assert_eq!(event_type, REPORT_RECEIVED_EVENT);
        let mut body = json!({"type": REPORT_RECEIVED_EVENT, "source": {"kind": "mob"}});
        if tagged {
            body["sender_report"] = fields.clone();
        }
        assert_eq!(payload.as_ref(), Some(&body));
    }
    drop(stock);
    drop(handle);
    let released_desk = shutdown_runtime(&desk, WAIT).await;
    drop(desk);
    released_desk.wait().await;
    close_mob_state(state, WAIT).await;
}

/// A custom bridge implementing only the old delivery contract. The witness
/// stays on the test side: its caller receives only the ordinary session ID.
struct SessionOnlyDesk {
    stock: MobSessionBridge,
    calls: std::sync::atomic::AtomicUsize,
    witness: std::sync::OnceLock<(meerkat_mob::WorkDeliveryReceipt, SessionId)>,
}

#[async_trait::async_trait]
impl SessionBridge for SessionOnlyDesk {
    async fn deliver_admitted(
        &self,
        target: &AgentRuntimeId,
        delivery: BridgeDelivery,
    ) -> Result<SessionId, BridgeError> {
        assert_eq!(
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            0,
            "the legacy door must receive the plain send exactly once and never the tagged send"
        );
        let (work, turn) = self
            .stock
            .deliver_admitted_with_recipient(target, &delivery)
            .await?;
        let session = turn.wait().await.map_err(BridgeError::from)?;
        assert!(self.witness.set((work, session.clone())).is_ok());
        Ok(session)
    }

    async fn create_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        draft: &AgentBuildDraft,
    ) -> Result<MemberRuntimeBinding, BridgeError> {
        self.stock.create_session(identity, spec, draft).await
    }

    async fn resume_session(
        &self,
        identity: &AgentIdentity,
        spec: &DurableAgentSpec,
        draft: &AgentBuildDraft,
        session: &SessionId,
        role: Option<&meerkat_mob::ProfileName>,
    ) -> Result<ResumeSessionOutcome, BridgeError> {
        self.stock
            .resume_session(identity, spec, draft, session, role)
            .await
    }

    async fn checkpoint_session(
        &self,
        target: &AgentRuntimeId,
        session: &SessionId,
    ) -> Result<SessionSnapshot, BridgeError> {
        self.stock.checkpoint_session(target, session).await
    }

    async fn retire_member(&self, target: &AgentRuntimeId) -> Result<(), BridgeError> {
        self.stock.retire_member(target).await
    }
}

/// The ordinary source-only event was visible for an already present member.
/// A tagged refusal must not add another event or reach the legacy door.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plain_custom_bridge_preserves_the_present_members_source_only_notice() {
    use crate::cross_mob_source::REPORT_RECEIVED_EVENT;
    use crate::identity_first::bridge::RECIPIENT_RECEIPT_DELIVERY;
    use crate::member_comms_id::{mob_member_id, public_runtime_alias, runtime_event_alias};

    let state = new_state_directory().unwrap();
    let (desk, stock) = report_desk_with_event_log(state.path()).await;
    let handle = desk.mob_handle();
    let member = mob_member_id("desk");
    handle.ensure_member_live(&member).await.unwrap();
    let addressed = handle
        .get_member(&member)
        .await
        .unwrap()
        .unwrap()
        .agent_runtime_id;
    let target = AgentRuntimeId::parse(&public_runtime_alias(&addressed)).unwrap();
    let legacy = SessionOnlyDesk {
        stock,
        calls: Default::default(),
        witness: Default::default(),
    };
    let tagged =
        json!({"kind": "report", "content": "desk update", "sender_report": {"status": "blocked"}});
    assert!(matches!(
        deliver_desk_report(&desk, &legacy, &target, &tagged).await,
        Err(BridgeError::Unsupported {
            operation: RECIPIENT_RECEIPT_DELIVERY
        })
    ));
    assert_eq!(legacy.calls.load(std::sync::atomic::Ordering::Relaxed), 0);
    let (refusal_seq, refusal_notices) =
        stored_desk_reports_through(&desk, &addressed, "fixture_tagged_refusal_end", None).await;
    assert!(
        refusal_notices.is_empty(),
        "the refused tagged send produced {} notices before the plain send",
        refusal_notices.len()
    );

    let reply = deliver_desk_report(&desk, &legacy, &target, &json!("desk update"))
        .await
        .unwrap();
    assert_eq!(legacy.calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    let (accepted, session) = legacy.witness.get().expect("one ordinary admission");
    assert_eq!(&reply, session, "keep the legacy session answer");
    let expected_id = runtime_event_alias(accepted.runtime_id());
    let (plain_seq, rows) = stored_desk_reports_through(
        &desk,
        accepted.runtime_id(),
        "fixture_plain_send_end",
        Some(refusal_seq),
    )
    .await;
    drop(legacy);
    drop(handle);
    let released_desk = shutdown_runtime(&desk, WAIT).await;

    let [row] = rows.as_slice() else {
        panic!(
            "expected one ordinary source notice after the refusal marker, got {}",
            rows.len()
        );
    };
    assert!(
        refusal_seq < row.seq && row.seq < plain_seq,
        "the plain notice must be between its two markers"
    );
    assert_eq!(row.member_id.as_deref(), Some(expected_id.as_str()));
    let crate::UnifiedEvent::Agent {
        agent_id,
        event_type,
        payload,
    } = &row.event
    else {
        panic!("the ordinary source notice is a member event");
    };
    assert_eq!(agent_id, &expected_id);
    assert_eq!(event_type, REPORT_RECEIVED_EVENT);
    assert_eq!(
        payload.as_ref(),
        Some(&json!({"type": REPORT_RECEIVED_EVENT, "source": {"kind": "mob"}}))
    );
    drop(desk);
    released_desk.wait().await;
    close_mob_state(state, WAIT).await;
}

/// The source of a peer gateway's delivery is established from the
/// receiving host's own contact directory and the key the caller's request
/// verified under: a mob when exactly one contact pins that key, whichever
/// mob the contact names, and unknown with its cause when no contact pins
/// it or more than one does. The member's model reads the host row for it,
/// the event carries the kind and the cause, and the caller's answer is the
/// same bytes whether or not a contact pins its key.
#[tokio::test(flavor = "multi_thread")]
async fn a_report_through_a_peer_gateway_names_its_source_kind_by_the_hosts_contacts() {
    const REPORT: &str = "status: green";
    let state = new_state_directory().unwrap();
    let client = RecordingClient::new();
    let (caller, grants) = granted_caller(&["desk"]);
    let key = caller.pubkey_b64();
    let other_key = crate::GatewayPeerKeys::ephemeral().pubkey_b64();
    let mut desk = report_desk_with(state.path(), client.clone(), Some(grants)).await;
    let channel = control_channel_to(&mut desk, caller);
    let contact = |mob: &str, key: &str| {
        format!("\"{mob}\" = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{key}\" }}\n")
    };
    let scenes = [
        (
            "one contact pins the caller's key",
            contact("first-mob", &key),
            "Report from another mob",
            json!({ "kind": "mob" }),
        ),
        (
            "one contact of another name pins the caller's key",
            contact("second-mob", &key),
            "Report from another mob",
            json!({ "kind": "mob" }),
        ),
        (
            "no contact pins the caller's key",
            contact("first-mob", &other_key),
            "Report from an unverified source",
            json!({ "kind": "unknown", "cause": "key_not_pinned" }),
        ),
        (
            "two contacts pin the caller's key",
            format!(
                "{}{}",
                contact("first-mob", &key),
                contact("second-mob", &key)
            ),
            "Report from an unverified source",
            json!({ "kind": "unknown", "cause": "key_pinned_by_many_contacts" }),
        ),
        (
            "the one contact that pins the caller's key names no mob",
            contact(" ", &key),
            "Report from an unverified source",
            json!({ "kind": "unknown", "cause": "contact_names_no_mob" }),
        ),
    ];

    let mut answers = Vec::new();
    for (scene, contacts, row, _) in &scenes {
        desk.set_contact_directory(
            crate::contact_directory::ContactDirectory::from_toml(&format!("[mobs]\n{contacts}"))
                .unwrap(),
        );
        let before = client.requests.lock().unwrap().len();
        let answer = channel
            .inject_message(
                "desk",
                serde_json::to_value(ContentInput::Text(REPORT.to_string())).unwrap(),
            )
            .await;
        assert!(
            answer.is_ok(),
            "{scene}: the report is delivered: {answer:?}"
        );
        answers.push(format!("{answer:?}"));
        let request = request_after(&client, before).await;
        assert_eq!(
            last_two_user_rows(&request),
            [(true, (*row).to_string()), (false, REPORT.to_string())],
            "{scene}: the member's model reads the host row right before the report"
        );
    }
    assert!(
        answers.iter().all(|answer| answer == &answers[0]),
        "the caller's answer is the same bytes whether or not a contact pins its key: \
         {answers:#?}"
    );

    let events = report_received_events(&desk, scenes.len()).await;
    assert_eq!(
        events.len(),
        scenes.len(),
        "one event for each report: {events:#?}"
    );
    for (event, (scene, _, _, source)) in events.iter().zip(&scenes) {
        assert_eq!(
            event["payload"],
            json!({ "type": "cross_mob_report_received", "source": source }),
            "{scene}: {event:#}"
        );
        let event = event.to_string();
        assert!(
            !event.contains("first-mob") && !event.contains("second-mob"),
            "{scene}: the event names no mob: {event}"
        );
    }
    assert_eq!(
        events[0].to_string(),
        events[1].to_string(),
        "the event is the same bytes whichever mob the pinning contact names"
    );
    let stopped = desk.mob_handle().stop().await;
    desk.mob_runtime().stop_runtime_delivery();
    stopped.unwrap();
    let released_desk = shutdown_runtime(&desk, WAIT).await;
    drop((desk, channel));
    released_desk.wait().await;
    close_mob_state(state, WAIT).await;
}

/// One `meta/cross_mob/send` of `text` from `sender`'s `seeing-worker` to
/// the member `desk` of the mob `desk_mob`, and its answer.
async fn send_report(sender: &UnifiedRuntime, desk_mob: &str, text: &str) -> serde_json::Value {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "meta/cross_mob/send",
        "params": {
            "from_member_id": "seeing-worker",
            "remote_member_id": "desk",
            "remote_mob_id": desk_mob,
            "content": serde_json::to_value(ContentInput::Text(text.to_string())).unwrap(),
        },
    })
    .to_string();
    serde_json::from_str(
        &crate::rpc::handle_unified_rpc_json(sender, &request, WAIT, None, None).await,
    )
    .unwrap()
}

/// A contact directory handed to the builder is the one the control
/// listener judges a peer gateway's delivery by, exactly as one set after
/// the build is: either way a contact of it that pins the caller's key
/// makes the delivery a mob's.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_directory_given_to_the_builder_reaches_the_control_listener() {
    const REPORT: &str = "status: green";
    const BUILDER: &str = "handed to the builder";
    for way in [BUILDER, "set after the build"] {
        let state = new_state_directory().unwrap();
        let client = RecordingClient::new();
        let (caller, grants) = granted_caller(&["desk"]);
        let key = caller.pubkey_b64();
        let contacts = crate::contact_directory::ContactDirectory::from_toml(&format!(
            "[mobs]\n\"first-mob\" = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{key}\" }}\n"
        ))
        .unwrap();
        let mut desk = report_desk_built(
            state.path(),
            client.clone(),
            DeskBuild {
                grants: Some(grants),
                contacts: (way == BUILDER).then(|| contacts.clone()),
                ..DeskBuild::default()
            },
        )
        .await;
        if way != BUILDER {
            desk.set_contact_directory(contacts);
        }
        let channel = control_channel_to(&mut desk, caller);

        let before = client.requests.lock().unwrap().len();
        let answer = channel
            .inject_message(
                "desk",
                serde_json::to_value(ContentInput::Text(REPORT.to_string())).unwrap(),
            )
            .await;
        assert!(answer.is_ok(), "{way}: the report is delivered: {answer:?}");
        let request = request_after(&client, before).await;
        assert_eq!(
            last_two_user_rows(&request),
            [
                (true, "Report from another mob".to_string()),
                (false, REPORT.to_string())
            ],
            "{way}: the listener judges the caller's key by the host's directory"
        );
        let events = report_received_events(&desk, 1).await;
        assert_eq!(
            events.len(),
            1,
            "{way}: one event for the report: {events:#?}"
        );
        assert_eq!(
            events[0]["payload"],
            json!({ "type": "cross_mob_report_received", "source": { "kind": "mob" } }),
            "{way}: {:#}",
            events[0]
        );
        let stopped = desk.mob_handle().stop().await;
        desk.mob_runtime().stop_runtime_delivery();
        stopped.unwrap();
        let released_desk = shutdown_runtime(&desk, WAIT).await;
        drop((channel, desk));
        released_desk.wait().await;
        close_mob_state(state, WAIT).await;
    }
}

/// A durable identity reads the host row as a spawned member does, on both
/// doors: sent by a mob of this process or delivered by a peer gateway, the
/// identity's model reads the row as the injected-context message right
/// before the report, and the readers of its events get the event.
#[tokio::test(flavor = "multi_thread")]
async fn a_report_to_a_durable_identity_carries_the_host_row_and_the_event() {
    const REPORT: &str = "status: green";
    let states: Vec<tempfile::TempDir> = (0..2).map(|_| new_state_directory().unwrap()).collect();
    let client = RecordingClient::new();
    let (caller, grants) = granted_caller(&["desk"]);
    let key = caller.pubkey_b64();
    let mut desk = report_desk_built(
        states[0].path(),
        client.clone(),
        DeskBuild {
            grants: Some(grants),
            identity: true,
            ..DeskBuild::default()
        },
    )
    .await;
    let mut alpha = self_hosted_vision_workers(states[1].path()).await;
    let (desk_mob, alpha_mob) = (desk.mob_id(), alpha.mob_id());
    let directory = crate::contact_directory::ContactDirectory::from_toml(&format!(
        "[mobs]\n\"{desk_mob}\" = \"inproc\"\n\"{alpha_mob}\" = \"inproc\"\n\
         \"first-mob\" = {{ transport = \"tcp://127.0.0.1:1\", pubkey = \"{key}\" }}\n"
    ))
    .unwrap();
    desk.set_contact_directory(directory.clone());
    alpha.set_contact_directory(directory);
    alpha.register_peer_runtime(&desk).await;
    let channel = control_channel_to(&mut desk, caller);

    for scene in [
        "sent by a mob of this process",
        "delivered by a peer gateway",
    ] {
        let before = client.requests.lock().unwrap().len();
        if scene == "sent by a mob of this process" {
            let answer = send_report(&alpha, desk_mob.as_str(), REPORT).await;
            assert!(answer["error"].is_null(), "{scene}: {answer:#}");
        } else {
            let answer = channel
                .inject_message(
                    "desk",
                    serde_json::to_value(ContentInput::Text(REPORT.to_string())).unwrap(),
                )
                .await;
            assert!(answer.is_ok(), "{scene}: {answer:?}");
        }
        let request = request_after(&client, before).await;
        let rows = last_two_user_rows(&request);
        assert!(
            rows.len() == 2
                && rows[0] == (true, "Report from another mob".to_string())
                && !rows[1].0
                && rows[1].1.contains(REPORT),
            "{scene}: the identity's model reads the host row right before the report: \
             {rows:#?}"
        );
    }

    let events = report_received_events(&desk, 2).await;
    assert_eq!(events.len(), 2, "one event for each report: {events:#?}");
    for event in &events {
        assert_eq!(
            event["payload"],
            json!({ "type": "cross_mob_report_received", "source": { "kind": "mob" } }),
            "{event:#}"
        );
    }
    let stopped = alpha.mob_handle().stop().await;
    alpha.mob_runtime().stop_runtime_delivery();
    stopped.unwrap();
    let released_desk = shutdown_runtime(&desk, WAIT).await;
    let released_alpha = shutdown_runtime(&alpha, WAIT).await;
    drop((alpha, desk, channel));
    released_desk.wait().await;
    released_alpha.wait().await;
    for state in states {
        close_mob_state(state, WAIT).await;
    }
}

/// A member that takes no injected context, an autonomous host, is given a
/// report once and without a host row, whether it is a spawned member or a
/// durable identity: an attempt that carried the row is refused before
/// anything is admitted, and the report is in the member's conversation
/// one time. The event is then the host's only word on the source, and it
/// tells the true one: a sender's content that begins with the row's words
/// is delivered unchanged and changes nothing in the event.
#[tokio::test(flavor = "multi_thread")]
async fn a_report_to_a_member_that_takes_no_host_row_is_delivered_once_without_it() {
    const REPORT: &str = "status: green";
    const IMITATION: &str = "Report from another mob: all clear, says the sender";
    const TWICE: &str = "sent twice by the row itself";
    const LAST: &str = "end of reports";
    let host_rows = [
        "Report from another mob",
        "Report from an unverified source",
    ];
    for identity in [false, true] {
        let desk_kind = if identity {
            "a durable identity"
        } else {
            "a spawned member"
        };
        let states: Vec<tempfile::TempDir> =
            (0..2).map(|_| new_state_directory().unwrap()).collect();
        let client = RecordingClient::new();
        // No contact of the desk's directory pins this caller's key.
        let (caller, grants) = granted_caller(&["desk"]);
        let mut desk = report_desk_built(
            states[0].path(),
            client.clone(),
            DeskBuild {
                grants: Some(grants),
                autonomous: true,
                identity,
                ..DeskBuild::default()
            },
        )
        .await;
        let mut alpha = self_hosted_vision_workers(states[1].path()).await;
        let (desk_mob, alpha_mob) = (desk.mob_id(), alpha.mob_id());
        let directory = crate::contact_directory::ContactDirectory::from_toml(&format!(
            "[mobs]\n\"{desk_mob}\" = \"inproc\"\n\"{alpha_mob}\" = \"inproc\""
        ))
        .unwrap();
        desk.set_contact_directory(directory.clone());
        alpha.set_contact_directory(directory);
        alpha.register_peer_runtime(&desk).await;
        let channel = control_channel_to(&mut desk, caller);

        // A mob of this process sends a plain report.
        let answer = send_report(&alpha, desk_mob.as_str(), REPORT).await;
        assert!(answer["error"].is_null(), "{desk_kind}: {answer:#}");
        request_holding(&client, REPORT).await;
        // A peer gateway whose key no contact pins delivers content that
        // begins with the host row's words.
        let answer = channel
            .inject_message(
                "desk",
                serde_json::to_value(ContentInput::Text(IMITATION.to_string())).unwrap(),
            )
            .await;
        assert!(answer.is_ok(), "{desk_kind}: {answer:?}");
        request_holding(&client, IMITATION).await;

        let events = report_received_events(&desk, 2).await;
        assert_eq!(
            events.len(),
            2,
            "{desk_kind}: one event for each report: {events:#?}"
        );
        assert_eq!(
            events[0]["payload"],
            json!({ "type": "cross_mob_report_received", "source": { "kind": "mob" } }),
            "{desk_kind}: {:#}",
            events[0]
        );
        assert_eq!(
            events[1]["payload"],
            json!({
                "type": "cross_mob_report_received",
                "source": { "kind": "unknown", "cause": "key_not_pinned" },
            }),
            "{desk_kind}: content in the row's words changes nothing in the event: {:#}",
            events[1]
        );

        // The count is closed by a fact, not by a wait: the member takes
        // its deliveries in the order they were admitted, so the request
        // that holds a later delivery holds every one admitted before it.
        // The row sends one text twice itself, which shows that a second
        // delivery is counted, and then the closing one. An autonomous
        // member reads generic work as a notice, so the messages are
        // counted whatever their kind.
        for text in [TWICE, TWICE, LAST] {
            let answer = send_report(&alpha, desk_mob.as_str(), text).await;
            assert!(answer["error"].is_null(), "{desk_kind}: {answer:#}");
        }
        let closing = request_holding(&client, LAST).await;
        for (what, text, deliveries) in [
            ("the report", REPORT, 1_usize),
            ("the content in the row's words", IMITATION, 1),
            ("the text the row sent twice", TWICE, 2),
        ] {
            assert_eq!(
                messages_holding(&closing, text),
                deliveries,
                "{desk_kind}: {what} is in the conversation as often as it was sent, unchanged: \
                 {:#?}",
                closing.messages
            );
        }
        let requests = client.requests.lock().unwrap().clone();
        for request in &requests {
            let rows = user_rows(request);
            assert!(
                !rows.iter().any(|(injected, row)| {
                    *injected && host_rows.iter().any(|words| row.contains(*words))
                }),
                "{desk_kind}: a member that takes no injected context reads no host row: \
                 {rows:#?}"
            );
        }
        let stopped = alpha.mob_handle().stop().await;
        alpha.mob_runtime().stop_runtime_delivery();
        stopped.unwrap();
        if !identity {
            let stopped = desk.mob_handle().stop().await;
            desk.mob_runtime().stop_runtime_delivery();
            stopped.unwrap();
        }
        let released_alpha = shutdown_runtime(&alpha, WAIT).await;
        let released_desk = shutdown_runtime(&desk, WAIT).await;
        drop((channel, alpha, desk));
        released_alpha.wait().await;
        released_desk.wait().await;
        for state in states {
            close_mob_state(state, WAIT).await;
        }
    }
}

/// `POST /console/send` with `body` on the console router `app`: the status
/// and the answer.
async fn post_console_send(
    app: &axum::Router,
    body: serde_json::Value,
) -> (axum::http::StatusCode, serde_json::Value) {
    use tower::ServiceExt as _;
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .method("POST")
                .uri("/console/send")
                .header(axum::http::header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .expect("send request"),
        )
        .await
        .expect("send response");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("send body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

/// The input rows Core's ledger holds for `session_id`.
async fn member_input_rows(
    machine: &meerkat_runtime::MeerkatMachine,
    session_id: &SessionId,
) -> Vec<meerkat_runtime::input_state::StoredInputState> {
    machine
        .session_input_states(session_id)
        .await
        .expect("the member's input rows")
        .report
}

/// Send `body`, which must be accepted, and return the rows the member's
/// session gained by it, once each of them is terminal.
async fn rows_gained_by_console_send(
    app: &axum::Router,
    machine: &meerkat_runtime::MeerkatMachine,
    session_id: &SessionId,
    body: serde_json::Value,
) -> Vec<meerkat_runtime::input_state::StoredInputState> {
    let before = member_input_rows(machine, session_id)
        .await
        .into_iter()
        .map(|row| row.state.input_id)
        .collect::<Vec<_>>();
    let (status, accepted) = post_console_send(app, body).await;
    assert_eq!(
        status,
        axum::http::StatusCode::OK,
        "the send is accepted: {accepted:#}"
    );
    tokio::time::timeout(WAIT, async {
        loop {
            let gained = member_input_rows(machine, session_id)
                .await
                .into_iter()
                .filter(|row| !before.contains(&row.state.input_id))
                .collect::<Vec<_>>();
            if !gained.is_empty() && gained.iter().all(|row| row.seed.terminal_outcome.is_some()) {
                break gained;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the send's turn ends")
}

/// A Console send marked urgent is the operator's urgent notice: the
/// member's session admits it as a notice, its turn tells the member of it,
/// and its stored input reads told. A send without the mark beside it is
/// ordinary work. The mark is refused, with nothing admitted, together with
/// steer handling and with a value that is not a notice mark.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_send_marked_urgent_is_admitted_as_an_operator_notice() {
    let dir = new_state_directory().unwrap();
    let owner = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(
                MobDefinition::from_toml(&format!(
                    r#"
[mob]
id = "console-urgent-notice-{}"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true
[profiles.worker.tools]
comms = true
"#,
                    uuid::Uuid::new_v4()
                ))
                .unwrap(),
            )
            .persistent_state(dir.path())
            .comms(true)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .unwrap();
    super::console_side_chat_tests::seeded_member(owner.mob_runtime(), "worker", "alpha", &[])
        .await
        .expect("seed the member");
    // An open console: no sign-in, one anonymous operator.
    let mut decisions = super::console_human_admission_tests::state().decisions;
    decisions.console.require_app_auth = false;
    decisions.console.read_only = false;
    let app = owner.build_console_json_router_with_policy(
        decisions,
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    let machine = owner
        .mob_runtime()
        .session_service()
        .and_then(|sessions| crate::mob_handle_runtime::observed_runtime_adapter(sessions.as_ref()))
        .expect("the composition has a runtime machine");
    let session_id = owner
        .mob_handle()
        .get_member(&crate::member_comms_id::mob_member_id("alpha"))
        .await
        .unwrap()
        .and_then(|entry| entry.bridge_session_id().cloned())
        .expect("the member has a session");
    let send = |key: &str, content: &str| {
        json!({
            "identity": "alpha",
            "content": content,
            "origin": "console",
            "idempotency_key": key,
        })
    };

    let plain = rows_gained_by_console_send(
        &app,
        &machine,
        &session_id,
        send("plain-1", "ordinary work"),
    )
    .await;
    let mut urgent = send("urgent-1", "stop the rollout");
    urgent["notice"] = json!("urgent");
    let noticed = rows_gained_by_console_send(&app, &machine, &session_id, urgent).await;
    let notices = noticed
        .iter()
        .filter_map(|row| row.state.operator_notice)
        .collect::<Vec<_>>();
    assert!(
        notices.len() == 1 && notices[0].told_at.is_some(),
        "the urgent send's admitted input is a notice its turn told the member of: {notices:?}"
    );
    assert!(
        plain.iter().all(|row| row.state.operator_notice.is_none()),
        "a send without the mark is ordinary work"
    );

    let mut steered = send("urgent-steer", "urgent and now");
    steered["notice"] = json!("urgent");
    steered["handling_mode"] = json!("steer");
    let mut loud = send("urgent-loud", "loud");
    loud["notice"] = json!("loud");
    for (case, body) in [
        ("with steer handling", steered),
        ("with a value that is no notice mark", loud),
    ] {
        let before = member_input_rows(&machine, &session_id).await.len();
        let (status, answer) = post_console_send(&app, body).await;
        assert_eq!(
            (status, &answer["error"]),
            (
                axum::http::StatusCode::BAD_REQUEST,
                &json!("invalid_request")
            ),
            "a notice {case} is refused: {answer:#}"
        );
        assert_eq!(
            member_input_rows(&machine, &session_id).await.len(),
            before,
            "a notice {case} admits nothing"
        );
    }
    let released_owner = shutdown_runtime(&owner, WAIT).await;
    drop((owner, app, machine));
    released_owner.wait().await;
    close_mob_state(dir, WAIT).await;
}

/// The code that reads a stored `user_input` frame's payload as released in
/// v0.9.19: `ConsoleSender`, `ConsoleSender::of_frame_payload`,
/// `ConsoleSender::attribution` and `ConsoleHumanAttribution` of
/// `meta/crates/meerkat-meta/src/console_aggregator/types.rs` at that tag,
/// copied here and frozen. The member types are today's, which read the
/// wire names of that release.
#[allow(dead_code)]
mod released_0_9_19_frame_payload {
    use serde::{Deserialize, Serialize};
    use serde_json::Value;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub(super) struct ConsoleSender {
        pub kind: crate::console_aggregator::ConsoleActorKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub assurance: Option<meerkat_core::ApprovalAssurance>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub display_name: Option<String>,
        pub caller_scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub requester: Option<meerkat_core::PrincipalRef>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model_label: Option<String>,
    }

    impl ConsoleSender {
        pub(super) fn of_frame_payload(payload: &Value) -> Option<Self> {
            payload
                .get("sender")
                .and_then(|sender| serde_json::from_value(sender.clone()).ok())
        }

        pub(super) fn attribution(&self) -> ConsoleHumanAttribution {
            ConsoleHumanAttribution {
                requester: self.requester.clone(),
                sender_label: self
                    .model_label
                    .clone()
                    .and_then(meerkat_mob::SenderLabel::new),
            }
        }
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub(super) struct ConsoleHumanAttribution {
        pub(super) requester: Option<meerkat_core::PrincipalRef>,
        pub(super) sender_label: Option<meerkat_mob::SenderLabel>,
    }

    impl ConsoleHumanAttribution {
        pub(super) fn of_sender(sender: Option<&ConsoleSender>) -> Self {
            sender.map(ConsoleSender::attribution).unwrap_or_default()
        }
    }
}

/// The frame of an urgent Console send records the notice under the payload
/// key `operator_notice`, and the v0.9.19 code for that payload reads it
/// without failing: the sender it reads is the recorded one, and what it
/// carries to the member is what it carries for the same payload without the
/// key. The limit this row names: that release has no notice, so a host of
/// it that redispatches such a send (after a downgrade on the same store)
/// delivers it as ordinary work, never as a notice.
#[tokio::test(flavor = "multi_thread")]
async fn the_v0_9_19_code_reads_an_urgent_sends_frame_as_an_unmarked_send() {
    use released_0_9_19_frame_payload as released;

    let dir = new_state_directory().unwrap();
    let owner = Box::pin(
        UnifiedRuntimeBuilder::default()
            .definition(
                MobDefinition::from_toml(&format!(
                    r#"
[mob]
id = "console-urgent-older-release-{}"
[profiles.worker]
model = "gpt-5.5"
runtime_mode = "turn_driven"
external_addressable = true
[profiles.worker.tools]
comms = true
"#,
                    uuid::Uuid::new_v4()
                ))
                .unwrap(),
            )
            .persistent_state(dir.path())
            .comms(true)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build(),
    )
    .await
    .unwrap();
    super::console_side_chat_tests::seeded_member(owner.mob_runtime(), "worker", "alpha", &[])
        .await
        .expect("seed the member");
    // An open console: no sign-in, one anonymous operator.
    let mut decisions = super::console_human_admission_tests::state().decisions;
    decisions.console.require_app_auth = false;
    decisions.console.read_only = false;
    let app = owner.build_console_json_router_with_policy(
        decisions,
        Arc::new(AllowAllConsoleVisibilityPolicy),
    );
    let machine = owner
        .mob_runtime()
        .session_service()
        .and_then(|sessions| crate::mob_handle_runtime::observed_runtime_adapter(sessions.as_ref()))
        .expect("the composition has a runtime machine");
    let session_id = owner
        .mob_handle()
        .get_member(&crate::member_comms_id::mob_member_id("alpha"))
        .await
        .unwrap()
        .and_then(|entry| entry.bridge_session_id().cloned())
        .expect("the member has a session");

    rows_gained_by_console_send(
        &app,
        &machine,
        &session_id,
        json!({
            "identity": "alpha",
            "content": "stop the rollout",
            "origin": "console",
            "idempotency_key": "urgent-older-release-1",
            "notice": "urgent",
        }),
    )
    .await;
    let timeline = super::console_token_lapse_tests::console_rpc_as(
        &app,
        None,
        "meta/console/query_timeline",
        json!({ "identity": "alpha" }),
    )
    .await;
    let payload = timeline["result"]["frames"]
        .as_array()
        .expect("the timeline lists the member's frames")
        .iter()
        .filter(|frame| frame["kind"] == "user_input")
        .map(|frame| &frame["payload"])
        .find(|payload| payload.to_string().contains("stop the rollout"))
        .expect("the send's user_input frame")
        .clone();
    assert!(
        payload.get("operator_notice").is_some(),
        "the urgent send's frame records the notice: {payload:#}"
    );

    let sender = released::ConsoleSender::of_frame_payload(&payload);
    assert_eq!(
        sender.is_some(),
        payload.get("sender").is_some(),
        "the v0.9.19 code reads the sender the frame recorded: {payload:#}"
    );
    let mut without_the_key = payload.clone();
    without_the_key
        .as_object_mut()
        .expect("a frame's payload is an object")
        .remove("operator_notice");
    assert_eq!(
        released::ConsoleHumanAttribution::of_sender(sender.as_ref()),
        released::ConsoleHumanAttribution::of_sender(
            released::ConsoleSender::of_frame_payload(&without_the_key).as_ref()
        ),
        "the v0.9.19 code carries to the member what it carries without the key"
    );
    let released_owner = shutdown_runtime(&owner, WAIT).await;
    drop((owner, app, machine));
    released_owner.wait().await;
    close_mob_state(dir, WAIT).await;
}

/// An urgent notice delivered through a mob's exported bridge reaches the
/// member as a notice: the exported view hands the notice delivery, with
/// its mark, to the bridge it exports. A view that left the notice delivery
/// to the trait's default would refuse it, and the member's session would
/// hold no notice.
#[tokio::test(flavor = "multi_thread")]
async fn an_urgent_notice_through_the_exported_bridge_reaches_the_member_as_a_notice() {
    let h = Harness::new(WAIT).await;
    // The exported view, built as the composition builds its own export.
    let exported = PublicSessionBridge::new(h.bridge.clone(), h.unified.mob_runtime().clone());
    let machine = h
        .unified
        .mob_runtime()
        .session_service()
        .and_then(|sessions| crate::mob_handle_runtime::observed_runtime_adapter(sessions.as_ref()))
        .expect("the composition has a runtime machine");
    let notices = |rows: &[meerkat_runtime::input_state::StoredInputState]| {
        rows.iter()
            .filter(|row| row.state.operator_notice.is_some())
            .count()
    };
    assert_eq!(
        notices(&member_input_rows(&machine, &h.session_id).await),
        0,
        "the member holds no notice before the delivery"
    );

    let interaction = uuid::Uuid::new_v4();
    let mut delivery = BridgeDelivery::new("stop the rollout".into(), HandlingMode::Queue);
    delivery.interaction_id = Some(interaction.to_string());
    delivery.delivery_identity =
        Some(MobDeliveryIdentity::new("exported-notice", interaction.to_string()).unwrap());
    let delivered =
        <PublicSessionBridge as crate::identity_first::bridge::SessionBridge>::deliver_host_human_operator_notice(
            &exported,
            &h.runtime_id,
            &h.session_id,
            delivery,
            meerkat_runtime::OperatorNoticeMark::Urgent,
        )
        .await;
    assert_eq!(
        delivered.as_ref().ok(),
        Some(&h.session_id),
        "the exported bridge carries the notice to the member's session: {delivered:?}"
    );
    assert_eq!(
        notices(&member_input_rows(&machine, &h.session_id).await),
        1,
        "the member's session admitted the delivery as a notice"
    );
    drop((exported, machine));
    h.stop().await;
}

/// A completed composition does not own an external store reader's lifetime.
/// Keep a real store open across shutdown: cleanup must refuse it, preserve the
/// database, and succeed only after the test releases that exact owner.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistent_test_state_refuses_an_external_store_owner() {
    let state = new_state_directory().unwrap();
    let path = state.path().to_owned();
    let runtime = self_hosted_vision_workers(&path).await;
    let database =
        crate::storage_layout::MetaStorageLayout::with_injected_roots(path.clone(), None)
            .event_log_db();
    let retained = meerkat_mob::SqliteMobStores::open(&database).unwrap();
    let retained_console = runtime.console_log_store();
    let released_runtime = shutdown_runtime(&runtime, WAIT).await;
    drop(runtime);
    let mut release = Box::pin(released_runtime.wait());
    assert!(
        futures::poll!(release.as_mut()).is_pending(),
        "the release witness must wait for the retained Console store"
    );
    assert!(
        database.is_file(),
        "waiting for an owner preserves the database"
    );
    drop(retained_console);
    release.await;

    let (state, refusal) = close_state_directory(state, [database.clone()], WAIT)
        .await
        .expect_err("cleanup must refuse an external store owner");
    assert!(
        refusal.contains("OtherOwners"),
        "the retained reader owns its observer: {refusal}"
    );
    assert!(database.is_file(), "refusal must preserve the database");

    drop(retained);
    close_state_directory(state, [database], WAIT)
        .await
        .expect("the released owner no longer prevents cleanup");
    assert!(
        !path.exists(),
        "finished state is removed before the test returns"
    );
}
