//! A stored WorkGraph attention continuation on the runtime-backed executor,
//! through the real agent build and the runtime: a continuation whose
//! projection the store no longer holds as current is refused when it is
//! applied, calls the model zero times and ends abandoned.

use super::*;
use async_trait::async_trait;
use futures::stream;
use meerkat_client::{LlmDoneOutcome, LlmEvent, LlmRequest};
use meerkat_core::service::{DeferredPromptPolicy, InitialTurnPolicy};
use meerkat_core::{AgentError, Provider, SessionId};
use meerkat_runtime::completion::CompletionOutcome;
use meerkat_runtime::{InMemoryRuntimeStore, Input, MeerkatMachine};
use meerkat_session::PersistentSessionService;
use meerkat_store::{MemoryBlobStore, MemoryStore};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tempfile::TempDir;

const DEADLINE: Duration = Duration::from_secs(20);

/// A model that counts its calls and answers each with one word.
#[derive(Default)]
struct CountingModel {
    calls: AtomicUsize,
}

#[async_trait]
impl LlmClient for CountingModel {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a LlmRequest,
    ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, meerkat_client::LlmError>> + Send + 'a>>
    {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let usage = meerkat_core::TurnUsage::host_declared(
            Provider::Anthropic,
            &request.model,
            Default::default(),
        );
        Box::pin(stream::iter(vec![
            Ok(LlmEvent::TextDelta {
                delta: "noted".into(),
                meta: None,
            }),
            Ok(LlmEvent::UsageUpdate { usage }),
            Ok(LlmEvent::Done {
                outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            }),
        ]))
    }

    fn provider(&self) -> Provider {
        Provider::Anthropic
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// The ordinary factory build with only the model client overridden.
struct CountingModelBuilder {
    factory: AgentFactory,
    client: Arc<CountingModel>,
}

#[async_trait]
impl SessionAgentBuilder for CountingModelBuilder {
    type Agent = FactoryAgent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        self.factory.session_comms_identity_root()
    }

    async fn build_agent(
        &self,
        request: &CreateSessionRequest,
        event_tx: mpsc::Sender<AgentEvent>,
    ) -> Result<FactoryAgent, SessionError> {
        let mut config = AgentBuildConfig::from_create_session_request(request, event_tx);
        config.llm_client_override = Some(self.client.clone());
        let session_context = match request
            .build
            .as_ref()
            .map(|build| &build.runtime_build_mode)
        {
            Some(meerkat_core::RuntimeBuildMode::SessionOwned(bindings)) => {
                Some(Arc::clone(bindings.session_context()))
            }
            _ => None,
        };
        let factory = self.factory.clone();
        let agent = meerkat_runtime::stack_relief::relieve_caller_stack(move || async move {
            factory.build_agent(config, &Config::default()).await
        })
        .await
        .map_err(|error| SessionError::Agent(AgentError::InternalError(error.to_string())))?;
        Ok(FactoryAgent {
            agent,
            session_context,
            pending_head_canonical_boundary: None,
            acknowledged_head_canonical_boundary: None,
        })
    }
}

/// A persistent session service on a machine, a WorkGraph, and one session
/// served by the runtime-backed executor that is given that WorkGraph.
struct Fixture {
    _temp: TempDir,
    service: Arc<PersistentSessionService<CountingModelBuilder>>,
    machine: Arc<MeerkatMachine>,
    client: Arc<CountingModel>,
    workgraph_service: crate::WorkGraphService,
    session_id: SessionId,
}

impl Fixture {
    async fn new() -> Self {
        let temp = TempDir::new().expect("temp");
        let store = Arc::new(MemoryStore::new());
        let runtime_store = Arc::new(InMemoryRuntimeStore::new());
        let blob_store = Arc::new(MemoryBlobStore::new());
        let machine = Arc::new(
            MeerkatMachine::persistent(runtime_store.clone(), blob_store.clone())
                .expect("canonical machine"),
        );
        let client = Arc::new(CountingModel::default());
        let builder = CountingModelBuilder {
            factory: AgentFactory::new(temp.path().join("sessions")).session_store(store.clone()),
            client: client.clone(),
        };
        let service = Arc::new(
            PersistentSessionService::new(builder, 4, store, runtime_store, blob_store)
                .with_canonical_runtime_adapter(machine.clone()),
        );
        let workgraph_service =
            crate::WorkGraphService::new(Arc::new(crate::MemoryWorkGraphStore::new()));
        let request = CreateSessionRequest {
            model: "claude-sonnet-4-5".into(),
            prompt: "a session a goal is bound to".into(),
            injected_context: Vec::new(),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::default(),
            build: None,
            labels: None,
        };
        let created = Box::pin(crate::surface::materialize_session(
            &service,
            &machine,
            meerkat_core::Session::new(),
            request,
            {
                let service = service.clone();
                let machine = machine.clone();
                let workgraph_service = workgraph_service.clone();
                move |id| {
                    crate::surface::default_persistent_executor_with_workgraph_service(
                        service,
                        machine,
                        id,
                        workgraph_service,
                    )
                }
            },
        ))
        .await
        .expect("materialize the session and its executor");
        Self {
            _temp: temp,
            service,
            machine,
            client,
            workgraph_service,
            session_id: created.session_id,
        }
    }

    /// A goal whose attention is bound to the fixture's session.
    async fn bound_goal(&self) -> crate::GoalCreateResult {
        self.workgraph_service
            .create_goal(crate::GoalCreateRequest {
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                realm_id: None,
                namespace: None,
                title: "A goal the session is bound to".to_string(),
                description: None,
                target: crate::GoalAttentionTarget::Session {
                    session_id: self.session_id.clone(),
                },
                mode: crate::WorkAttentionMode::Pursue,
                completion_policy: crate::WorkCompletionPolicy::SelfAttest,
                delegated_authority: Default::default(),
                projection_policy: Default::default(),
            })
            .await
            .expect("create the session-bound goal")
    }

    /// Hand the session `input` and wait for its end.
    async fn handed(&self, input: Input) -> CompletionOutcome {
        let (outcome, completion) = self
            .machine
            .accept_input_with_completion(&self.session_id, input)
            .await
            .expect("the runtime answers the hand-over");
        assert!(
            outcome.is_accepted(),
            "the continuation is admitted: {outcome:?}"
        );
        tokio::time::timeout(DEADLINE, completion.expect("a completion").wait())
            .await
            .expect("the input settles")
            .expect("the completion resolves")
    }
}

/// A stored attention continuation whose binding the host stopped after
/// its projection was made calls the model zero times on the runtime-backed
/// executor: it is refused when it is applied and ends abandoned, with the
/// binding named to the one who waits.
#[tokio::test]
async fn a_stored_attention_continuation_of_a_stopped_binding_calls_no_model() {
    let fixture = Fixture::new().await;
    let goal = fixture.bound_goal().await;
    let projection = fixture
        .workgraph_service
        .attention_projection(crate::AttentionProjectionRequest {
            binding_id: goal.attention.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the binding's projection")
        .projection;
    let continuation = crate::surface::workgraph_attention_continuation(&projection)
        .expect("build the continuation");

    fixture
        .workgraph_service
        .close(crate::CloseWorkItemRequest {
            id: goal.item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: goal.item.revision,
            status: crate::WorkStatus::Cancelled,
        })
        .await
        .expect("the host closes the bound item");

    let ended = fixture.handed(Input::Continuation(continuation)).await;
    let calls = fixture.client.calls.load(Ordering::SeqCst);
    let told = format!("{ended:?}");
    let binding = goal.attention.binding_id.to_string();
    assert!(
        calls == 0
            && matches!(
                ended,
                CompletionOutcome::Abandoned { .. } | CompletionOutcome::AbandonedWithError { .. }
            )
            && told.contains(&binding),
        "a continuation of a stopped binding calls no model and ends abandoned, naming the \
         binding {binding}: model calls {calls}, ended {told}"
    );
    fixture.service.try_shutdown().await.expect("shutdown");
}

impl Fixture {
    /// One more session on the fixture's service, created under `labels`
    /// and, where `built_as` names one, built as that mob member.
    async fn session_with_labels(
        &self,
        labels: &std::collections::BTreeMap<String, String>,
        built_as: Option<meerkat_core::MobMemberBinding>,
    ) -> SessionId {
        let request = CreateSessionRequest {
            model: "claude-sonnet-4-5".into(),
            prompt: "a session of a mob member".into(),
            injected_context: Vec::new(),
            system_prompt: meerkat_core::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::default(),
            build: built_as.map(|binding| meerkat_core::service::SessionBuildOptions {
                mob_member_binding: Some(binding),
                ..Default::default()
            }),
            labels: Some(labels.clone()),
        };
        Box::pin(crate::surface::materialize_session(
            &self.service,
            &self.machine,
            meerkat_core::Session::new(),
            request,
            {
                let service = self.service.clone();
                let machine = self.machine.clone();
                let workgraph_service = self.workgraph_service.clone();
                move |id| {
                    crate::surface::default_persistent_executor_with_workgraph_service(
                        service,
                        machine,
                        id,
                        workgraph_service,
                    )
                }
            },
        ))
        .await
        .expect("materialize a session under labels")
        .session_id
    }
}

/// Attention bound to a mob member is given to one session: the newest of
/// the sessions that carry the member's labels and were built as the
/// member. An older session of the member that is still live is given
/// none, so two generations of one member never both hold the member's
/// attention.
#[tokio::test]
async fn attention_bound_to_a_member_goes_to_the_newest_session_with_its_labels() {
    let fixture = Fixture::new().await;
    let member = std::collections::BTreeMap::from([
        ("mob_id".to_string(), "alpha".to_string()),
        ("agent_identity".to_string(), "planner".to_string()),
    ]);
    let built_as = meerkat_core::MobMemberBinding {
        mob_id: "alpha".to_string(),
        role: "planners".to_string(),
        member: "planner".to_string(),
    };
    let older = fixture
        .session_with_labels(&member, Some(built_as.clone()))
        .await;
    // The two sessions are told apart by when they were created. Every
    // store keeps a session's creation time to the millisecond or finer (the
    // SQLite catalog in milliseconds), so 50 ms apart is two times.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let newer = fixture.session_with_labels(&member, Some(built_as)).await;

    // Attention bound to a member lives in that mob's realm.
    let workgraph_service = crate::WorkGraphService::with_scope(
        Arc::new(crate::MemoryWorkGraphStore::new()),
        meerkat_core::mob_realm_id("alpha")
            .expect("mob realm")
            .as_str(),
        crate::WorkNamespace::default(),
    );
    workgraph_service
        .create_goal(crate::GoalCreateRequest {
            failed_child_join_policy: Default::default(),
            cancelled_child_join_policy: Default::default(),
            priority: Default::default(),
            labels: Default::default(),
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
            evidence_refs: Vec::new(),
            status: None,
            realm_id: None,
            namespace: None,
            title: "A goal the member is bound to".to_string(),
            description: None,
            target: crate::GoalAttentionTarget::Owner {
                owner_key: crate::WorkOwnerKey::agent("mob/alpha/agent/planner")
                    .expect("owner key"),
            },
            mode: crate::WorkAttentionMode::Coordinate,
            completion_policy: crate::WorkCompletionPolicy::SelfAttest,
            delegated_authority: crate::AttentionDelegatedAuthority::AddEvidence,
            projection_policy: crate::AttentionProjectionPolicy::default(),
        })
        .await
        .expect("create the member-bound goal");

    let mut given = Vec::new();
    for session_id in [&newer, &older] {
        let mut request = meerkat_core::StartTurnRequest {
            injected_context: Vec::new(),
            prompt: meerkat_core::ContentInput::Text(String::new()),
            system_prompt: None,
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                meerkat_core::types::HandlingMode::Queue,
                None,
                None,
            ),
        };
        crate::surface::inject_workgraph_attention_turn_overlay(
            fixture.service.as_ref(),
            Some(&workgraph_service),
            session_id,
            &mut request,
        )
        .await
        .expect("prepare the session's turn");
        given.push(request.runtime.turn_tool_overlay.is_some_and(|overlay| {
            overlay
                .dispatch_context
                .contains_key("workgraph.attention_projection")
        }));
    }
    assert_eq!(
        given,
        [true, false],
        "the newest session of the member is given the member's attention and the older one \
         is given none: [newest, older] were given {given:?}"
    );
    fixture.service.try_shutdown().await.expect("shutdown");
}

/// An attention target that names a session of a mob member is classified by
/// the labels the session holds: a stored session that no live actor holds
/// names its member, as a live one does.
#[tokio::test]
async fn a_session_attention_target_of_a_stored_member_session_names_its_member() {
    use crate::AttentionTargetRealmResolver;

    let fixture = Fixture::new().await;
    let member = std::collections::BTreeMap::from([
        ("mob_id".to_string(), "alpha".to_string()),
        ("agent_identity".to_string(), "planner".to_string()),
    ]);
    let session_id = fixture.session_with_labels(&member, None).await;
    let sessions: Arc<dyn meerkat_core::SessionService> = fixture.service.clone();
    let resolver = crate::surface::SessionServiceAttentionRealmResolver::new(sessions);
    let owner = crate::WorkOwnerKey::mob_agent("alpha", "planner").expect("owner key");

    assert_eq!(
        resolver
            .member_owner_key_for_session(&session_id)
            .await
            .expect("classify the live session"),
        Some(owner.clone()),
        "a live session of the member names the member"
    );

    fixture
        .service
        .discard_live_session(&session_id)
        .await
        .expect("stop the live session");
    assert!(
        !meerkat_core::SessionService::has_live_session(fixture.service.as_ref(), &session_id)
            .await
            .expect("ask whether the session is live"),
        "no live actor holds the session"
    );
    assert_eq!(
        resolver
            .member_owner_key_for_session(&session_id)
            .await
            .expect("classify the stored session"),
        Some(owner),
        "a stored session of the member names the member"
    );
    fixture.service.try_shutdown().await.expect("shutdown");
}
