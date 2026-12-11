//! Offline tests for WorkGraph-backed parallel live delegation.
//!
//! A scripted LLM client stands in for every forked worker and for the source
//! member: each call blocks until the test releases it, so the tests control
//! exactly when a worker finishes. WorkGraph dependency behaviour is driven
//! through the same `WorkGraphService` the forks' tools would use.

use super::*;
use futures::StreamExt as _;
use meerkat_mob::MobSessionService as _;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Workspace(std::path::PathBuf);

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One model call observed by the scripted client: its index, the text of
/// every user-role message it carried, and the text of the last one.
///
/// A durable fork inherits the source member's transcript, which already
/// holds the committed spoken requests of every delegation on the channel,
/// so `user_text` of one fork can name another delegation's request. The
/// fork's own task is always the last user message; tests that must tell
/// two forks apart read `task_text`. `conversational_text` holds only the
/// conversational user rows (human input), not injected execution context.
#[derive(Debug, Clone)]
struct ObservedCall {
    index: usize,
    user_text: String,
    task_text: String,
    conversational_text: String,
    /// The OpenAI reasoning effort the request carried, if any.
    reasoning_effort: Option<meerkat_core::lifecycle::run_primitive::ReasoningEffort>,
}

struct ScriptedClient {
    calls: AtomicUsize,
    entered: tokio::sync::mpsc::UnboundedSender<ObservedCall>,
    cancelled: tokio::sync::mpsc::UnboundedSender<usize>,
    gates: std::sync::Mutex<HashMap<usize, Arc<tokio::sync::Semaphore>>>,
    /// Calls that answer with one tool call (by tool name) instead of text.
    tool_calls: std::sync::Mutex<HashMap<usize, String>>,
    /// Calls that end the turn without any text.
    wordless: std::sync::Mutex<std::collections::HashSet<usize>>,
}

impl ScriptedClient {
    fn new() -> (
        Arc<Self>,
        tokio::sync::mpsc::UnboundedReceiver<ObservedCall>,
        tokio::sync::mpsc::UnboundedReceiver<usize>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::mpsc::unbounded_channel();
        let (cancelled_tx, cancelled_rx) = tokio::sync::mpsc::unbounded_channel();
        (
            Arc::new(Self {
                calls: AtomicUsize::new(0),
                entered: entered_tx,
                cancelled: cancelled_tx,
                gates: std::sync::Mutex::new(HashMap::new()),
                tool_calls: std::sync::Mutex::new(HashMap::new()),
                wordless: std::sync::Mutex::new(std::collections::HashSet::new()),
            }),
            entered_rx,
            cancelled_rx,
        )
    }

    /// Let call `index`, once released, ask for one call of tool `name`
    /// instead of answering with text.
    fn answer_with_tool_call(&self, index: usize, name: &str) {
        self.tool_calls
            .lock()
            .expect("tool call map")
            .insert(index, name.to_string());
    }

    /// Let call `index`, once released, end the turn without any text.
    fn answer_without_text(&self, index: usize) {
        self.wordless
            .lock()
            .expect("wordless call set")
            .insert(index);
    }

    fn gate(&self, index: usize) -> Arc<tokio::sync::Semaphore> {
        Arc::clone(
            self.gates
                .lock()
                .expect("gate map")
                .entry(index)
                .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(0))),
        )
    }

    /// Let call `index` finish with the text `completed:<index>`.
    fn release(&self, index: usize) {
        self.gate(index).add_permits(1);
    }
}

struct InFlightCall {
    index: usize,
    cancelled: tokio::sync::mpsc::UnboundedSender<usize>,
    completed: bool,
}

impl Drop for InFlightCall {
    fn drop(&mut self) {
        if !self.completed {
            let _ = self.cancelled.send(self.index);
        }
    }
}

#[async_trait::async_trait]
impl meerkat_client::LlmClient for ScriptedClient {
    fn project_replay_messages(
        &self,
        messages: &[meerkat_core::Message],
    ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        let user_messages = request
            .messages
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::User(user) => Some(user.text_content()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let task_text = user_messages.last().cloned().unwrap_or_default();
        let user_text = user_messages.join("\n");
        let conversational_text = request
            .messages
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::User(user) if user.transcript_role.is_conversational() => {
                    Some(user.text_content())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let reasoning_effort = match request.provider_params.as_ref() {
            Some(meerkat_core::lifecycle::run_primitive::ProviderTag::OpenAi(tag)) => {
                tag.reasoning_effort
            }
            _ => None,
        };
        let response = futures::stream::once(async move {
            let index = self.calls.fetch_add(1, Ordering::SeqCst);
            let mut call = InFlightCall {
                index,
                cancelled: self.cancelled.clone(),
                completed: false,
            };
            let _ = self.entered.send(ObservedCall {
                index,
                user_text,
                task_text,
                conversational_text,
                reasoning_effort,
            });
            self.gate(index)
                .acquire()
                .await
                .expect("scripted gate")
                .forget();
            call.completed = true;
            let tool_call = self
                .tool_calls
                .lock()
                .expect("tool call map")
                .remove(&index);
            let wordless = self
                .wordless
                .lock()
                .expect("wordless call set")
                .remove(&index);
            let events = match tool_call {
                Some(name) => vec![
                    meerkat_client::LlmEvent::ToolCallComplete {
                        id: format!("scripted-call-{index}"),
                        name,
                        args: serde_json::json!({}),
                        meta: None,
                    },
                    meerkat_client::LlmEvent::Done {
                        outcome: meerkat_client::LlmDoneOutcome::success(
                            meerkat_core::StopReason::ToolUse,
                        ),
                    },
                ],
                None if wordless => vec![meerkat_client::LlmEvent::Done {
                    outcome: meerkat_client::LlmDoneOutcome::success(
                        meerkat_core::StopReason::EndTurn,
                    ),
                }],
                None => vec![
                    meerkat_client::LlmEvent::TextDelta {
                        delta: format!("completed:{index}"),
                        meta: None,
                    },
                    meerkat_client::LlmEvent::Done {
                        outcome: meerkat_client::LlmDoneOutcome::success(
                            meerkat_core::StopReason::EndTurn,
                        ),
                    },
                ],
            };
            futures::stream::iter(events.into_iter().map(Ok::<_, meerkat_client::LlmError>))
        });
        Box::pin(response.flatten())
    }

    fn provider(&self) -> meerkat_core::Provider {
        meerkat_core::Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

struct Fixture {
    _workspace: Workspace,
    client: Arc<ScriptedClient>,
    entered: tokio::sync::mpsc::UnboundedReceiver<ObservedCall>,
    cancelled: tokio::sync::mpsc::UnboundedReceiver<usize>,
    runtime: Arc<meerkat_runtime::MeerkatMachine>,
    handle: MobHandle,
    identity: AgentIdentity,
    session_id: SessionId,
    coordinator: Arc<ExperimentalLiveDelegationCoordinator>,
    control: Arc<ExactProjectionControl>,
    binding: LiveDelegationRuntimeBinding,
    provider_binding: ProviderWebrtcBinding,
    workgraph: Option<meerkat::WorkGraphService>,
    service: Arc<meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>>,
}

const WAIT: std::time::Duration = std::time::Duration::from_secs(30);
const QUIET: std::time::Duration = std::time::Duration::from_millis(1500);

async fn fixture(with_workgraph: bool) -> Fixture {
    fixture_with_policy(with_workgraph, LiveDelegationExecutionPolicy::DurableFork).await
}

async fn fixture_with_policy(
    with_workgraph: bool,
    policy: LiveDelegationExecutionPolicy,
) -> Fixture {
    fixture_with_reasoning(with_workgraph, policy, None).await
}

async fn fixture_with_reasoning(
    with_workgraph: bool,
    policy: LiveDelegationExecutionPolicy,
    member_turn_reasoning: Option<
        meerkat_core::lifecycle::run_primitive::RequestReasoningPreference,
    >,
) -> Fixture {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "meerkat_mob_mcp::live_delegation=debug,meerkat_mob::runtime::delegation=debug"
                    .into()
            }),
        )
        .with_test_writer()
        .try_init();
    let workspace = Workspace(std::path::PathBuf::from(format!(
        ".live-parallel-{}",
        uuid::Uuid::new_v4(),
    )));
    std::fs::create_dir(&workspace.0).expect("project-local test root");
    for name in ["user", "runtime", "project", "context"] {
        std::fs::create_dir(workspace.0.join(name)).expect("factory root");
    }
    let (client, entered, cancelled) = ScriptedClient::new();
    // The host hands the mob state a WorkGraph service scoped to its own
    // realm (`default` here, the RPC runtime realm in `rkat serve`). The mob
    // runtime rescopes that service's store to `mob.<id>`, where members
    // build, so the fixture never pre-scopes it.
    let mob_name = format!("parallel-{}", uuid::Uuid::new_v4());
    let factory = meerkat::AgentFactory::new(workspace.0.join("factory"))
        .user_config_root(workspace.0.join("user"))
        .runtime_root(workspace.0.join("runtime"))
        .project_root(workspace.0.join("project"))
        .context_root(workspace.0.join("context"))
        .builtins(false)
        .comms(true);
    let mut builder = meerkat::FactoryAgentBuilder::new(factory, meerkat::Config::default());
    builder.default_llm_client = Some(client.clone());
    let host_workgraph = with_workgraph
        .then(|| meerkat::WorkGraphService::new(Arc::new(meerkat::MemoryWorkGraphStore::new())));
    if let Some(service) = host_workgraph.as_ref() {
        meerkat::surface::set_default_workgraph_namespace_grant(
            &builder,
            Some(service.namespace_grant().clone()),
        );
        meerkat::surface::set_default_workgraph_tools(
            &builder,
            Some(Arc::new(meerkat::WorkGraphToolSurface::new(
                service.clone(),
            ))),
        );
    }
    let store = Arc::new(meerkat_store::MemoryStore::new());
    builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(store.clone())));
    let service = Arc::new(meerkat_session::PersistentSessionService::new(
        builder,
        8,
        store,
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
        Arc::new(meerkat_store::MemoryBlobStore::new()),
    ));
    let runtime = service
        .acquire_runtime_adapter(None)
        .expect("acquire runtime authority")
        .expect("runtime");
    let session_service = service.clone();
    let mobs = Arc::new(
        crate::MobMcpState::new(service.clone(), meerkat_mob::MobControlPrincipal::Owner)
            .expect("construct runtime authority")
            .with_workgraph_service(host_workgraph.clone()),
    );
    let mob_id = mobs
        .mob_create_definition(meerkat_mob::MobDefinition::implicit(&mob_name, "gpt-5.5"))
        .await
        .expect("mob");
    // Tests drive dependencies through the same mob-scoped service the forks'
    // tools use.
    let workgraph = mobs
        .workgraph_service_for_mob(&mob_id)
        .expect("mob workgraph scope");
    if let Some(service) = workgraph.as_ref() {
        assert_eq!(
            service.default_realm_id(),
            meerkat_core::mob_realm_id(mob_id.as_str())
                .expect("mob realm")
                .as_str(),
            "voice items live in the mob realm the forks build in"
        );
        assert_ne!(
            service.default_realm_id(),
            host_workgraph
                .as_ref()
                .expect("host workgraph")
                .default_realm_id(),
            "the host service was scoped elsewhere"
        );
    }
    let identity = AgentIdentity::from("voice-source");
    let mut spec = meerkat_mob::SpawnMemberSpec::new("delegate", identity.as_str());
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    mobs.mob_spawn_spec(&mob_id, spec)
        .await
        .expect("source member");
    let handle = mobs.handle_for(&mob_id).await.expect("mob handle");
    let session_id = handle
        .resolve_bridge_session_id(&identity)
        .await
        .expect("source session");
    let coordinator = Arc::new(
        ExperimentalLiveDelegationCoordinator::new(Arc::clone(&runtime), mobs)
            .with_execution_policy(policy),
    );
    let control = Arc::new(ExactProjectionControl::default());
    // The channel is bound on the generated experimental (client-context)
    // path, exactly as a public GPT Live open leaves it: result delivery
    // authority requires that binding, so releases reach the control plane.
    let binding = runtime
        .__test_open_live_context_channel_with_member_turn_reasoning(
            &session_id,
            0,
            member_turn_reasoning,
        )
        .await
        .expect("binding");
    let provider_binding = provider_binding_from_runtime(&binding);
    Fixture {
        _workspace: workspace,
        client,
        entered,
        cancelled,
        runtime,
        handle,
        identity,
        session_id,
        coordinator,
        control,
        binding,
        provider_binding,
        workgraph,
        service: session_service,
    }
}

impl Fixture {
    /// Drive one provider user turn that ends in a client delegation, then
    /// hand the joined delegation to the coordinator.
    async fn delegate(&self, key: &str, transcript: &str) -> OperationId {
        let (turn, delegation, operation) = self.admit_delegation_turn(key, transcript).await;
        let control: Arc<dyn ExperimentalGptLiveControlPlane> =
            Arc::clone(&self.control) as Arc<dyn ExperimentalGptLiveControlPlane>;
        self.coordinator
            .start_client_context_delegation(
                &self.provider_binding,
                control,
                turn,
                delegation,
                transcript.to_string(),
                Vec::new(),
                LiveDelegationExecutorInput {
                    request_transcript: transcript.to_string(),
                    assistant_context: String::new(),
                },
            )
            .await
            .expect("delegation scheduled");
        operation
    }

    /// The lifecycle half of [`Self::delegate`]: the provider's user turn
    /// ends in a client delegation and the lifecycle seam admits it, before
    /// the control consumer schedules it. Returns the turn and delegation the
    /// provider observation carries, and the admitted operation.
    async fn admit_delegation_turn(
        &self,
        key: &str,
        transcript: &str,
    ) -> (LiveSidebandTurnRef, LiveSidebandDelegationRef, OperationId) {
        let turn = LiveSidebandTurnRef::__from_provider_observation(
            self.binding.channel_id(),
            format!("{key}-turn"),
            format!("{key}-provider-turn"),
        )
        .expect("turn");
        let delegation = LiveSidebandDelegationRef::__from_provider_observation(
            format!("{key}-delegation"),
            format!("{key}-provider-delegation"),
        )
        .expect("delegation");
        self.coordinator
            .observe_turn_started(&LiveSidebandObservation::new(
                self.provider_binding.clone(),
                LiveSidebandObservationKind::TurnStarted {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await
            .expect("user turn starts");
        self.coordinator
            .observe_delegation_turn_finished(
                &LiveSidebandObservation::new(
                    self.provider_binding.clone(),
                    LiveSidebandObservationKind::TurnFinished {
                        turn: turn.clone(),
                        role: meerkat_live::LiveSidebandTurnRole::User,
                        transcript: transcript.to_string(),
                    },
                ),
                &delegation,
                transcript,
            )
            .await
            .expect("delegation turn finished");
        let operation = self
            .coordinator
            .completed_delegation_turns
            .lock()
            .await
            .get(&(
                self.session_id.clone(),
                self.binding.channel_id().clone(),
                turn.adapter_key().to_string(),
            ))
            .expect("operation admitted")
            .operation
            .operation_id()
            .clone();
        (turn, delegation, operation)
    }

    /// Wait until `operation` settles (Completed, Failed, Cancelled or
    /// Blocked), releasing every model call that starts meanwhile. Returns
    /// the schedule state it settled in (the last one read when nothing
    /// settles within [`WAIT`]) and the calls released on the way.
    async fn settle_releasing_calls(
        &mut self,
        operation: &OperationId,
    ) -> (
        Option<meerkat_runtime::live_execution::LiveDelegationScheduleState>,
        Vec<ObservedCall>,
    ) {
        use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
        let started = std::time::Instant::now();
        let mut released = Vec::new();
        loop {
            while let Ok(call) = self.entered.try_recv() {
                self.client.release(call.index);
                released.push(call);
            }
            let state = self.schedule_state(operation).await;
            if matches!(
                state,
                Some(State::Completed | State::Failed | State::Cancelled | State::Blocked)
            ) || started.elapsed() >= WAIT
            {
                return (state, released);
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    /// The source member's canonical transcript: whether it holds `request`
    /// as a conversational user row, and the injected executor input row for
    /// `request` with the assistant reply committed after it.
    async fn source_committed(&self, request: &str) -> (bool, bool, bool) {
        let session = self
            .service
            .export_realtime_refresh_session_snapshot(&self.session_id)
            .await
            .expect("source session snapshot");
        let messages = session.messages();
        let spoken = messages.iter().any(|message| {
            matches!(message, meerkat_core::Message::User(user)
                if user.transcript_role.is_conversational() && user.text_content().contains(request))
        });
        let executor_input = messages.iter().position(|message| {
            matches!(message, meerkat_core::Message::User(user)
                if !user.transcript_role.is_conversational()
                    && user.text_content().starts_with("Live delegation execution context")
                    && user.text_content().contains(request))
        });
        let answered = executor_input.is_some_and(|index| {
            messages[index + 1..].iter().any(|message| {
                matches!(message, meerkat_core::Message::BlockAssistant(_))
                    && serde_json::to_string(message).is_ok_and(|text| text.contains("completed:"))
            })
        });
        (spoken, executor_input.is_some(), answered)
    }

    /// The provider marked the next finished user turn as continuing the
    /// utterance of delegation `key`.
    async fn continue_utterance(&self, key: &str, continuation_id: &str, transcript: &str) {
        let delegation = LiveSidebandDelegationRef::__from_provider_observation(
            format!("{key}-delegation"),
            format!("{key}-provider-delegation"),
        )
        .expect("delegation");
        self.coordinator
            .steer_continuation(PendingContinuation {
                provider_binding: self.provider_binding.clone(),
                delegation,
                continuation_id: continuation_id.to_string(),
                transcript: transcript.to_string(),
            })
            .await;
    }

    /// The continuation's canonical row commits with `text`.
    async fn commit_continuation(&self, continuation_id: &str, text: &str) {
        self.control.continuation_commits.lock().await.insert(
            continuation_id.to_string(),
            meerkat::experimental_gpt_live::ExperimentalGptLiveContinuationCommit::Committed {
                text: text.to_string(),
            },
        );
    }

    async fn steered(&self, continuation_id: &str) -> bool {
        self.runtime
            .live_delegation_continuation_steered(&self.session_id, continuation_id)
            .await
            .expect("machine state")
    }

    async fn unconfirmed_continuations(&self, operation: &OperationId) -> Option<usize> {
        let retained = self
            .coordinator
            .retained
            .lock()
            .await
            .get(operation)
            .cloned()?;
        let count = retained.result.lock().await.unconfirmed_continuations;
        Some(count)
    }

    async fn next_call(&mut self) -> ObservedCall {
        tokio::time::timeout(WAIT, self.entered.recv())
            .await
            .expect("a model call starts in time")
            .expect("client alive")
    }

    async fn expect_no_call(&mut self) {
        assert!(
            tokio::time::timeout(QUIET, self.entered.recv())
                .await
                .is_err(),
            "no model call must start while the schedule is full or serial"
        );
    }

    fn assert_nothing_cancelled(&mut self) {
        assert!(
            self.cancelled.try_recv().is_err(),
            "no worker may be cancelled by arrival or close"
        );
    }

    async fn schedule_state(
        &self,
        operation: &OperationId,
    ) -> Option<meerkat_runtime::live_execution::LiveDelegationScheduleState> {
        self.runtime
            .live_delegation_schedule_state(&self.session_id, operation)
            .await
            .expect("schedule state readable")
    }

    /// Result delivery to the provider needs the experimental context
    /// binding this fixture does not open, so completion is observed through
    /// the generated schedule state instead of provider releases.
    /// Wait for one operation's generated schedule state; on timeout, dump
    /// the coordinator's and runtime's view so a stall names its stage.
    #[allow(
        clippy::panic,
        reason = "a timed-out test wait fails with the diagnostic dump as its message"
    )]
    async fn wait_for_schedule_state(
        &mut self,
        operation: &OperationId,
        expected: meerkat_runtime::live_execution::LiveDelegationScheduleState,
    ) {
        let started = std::time::Instant::now();
        while started.elapsed() < WAIT {
            if self.schedule_state(operation).await == Some(expected) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let snapshots = self
            .runtime
            .live_delegation_recovery_snapshots(&self.session_id)
            .await
            .map(|snapshots| {
                snapshots
                    .iter()
                    .map(|snapshot| {
                        format!(
                            "{}: phase={:?} terminal={:?} late={}",
                            snapshot.operation_id(),
                            snapshot.phase(),
                            snapshot.terminal(),
                            snapshot.late()
                        )
                    })
                    .collect::<Vec<_>>()
            });
        let schedules = {
            let schedules = self.coordinator.schedules.lock().await;
            schedules
                .values()
                .map(|schedule| {
                    format!(
                        "queue={:?} running={:?} pending={:?}",
                        schedule.queue,
                        schedule.running,
                        schedule
                            .pending
                            .iter()
                            .map(|(id, pending)| format!(
                                "{id}: blocked={} deferred={} attempts={}",
                                pending.blocked, pending.deferred, pending.start_attempts
                            ))
                            .collect::<Vec<_>>()
                    )
                })
                .collect::<Vec<_>>()
        };
        let retained = self
            .coordinator
            .retained
            .lock()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        let active = self
            .coordinator
            .active
            .lock()
            .await
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        let mut cancelled = Vec::new();
        while let Ok(index) = self.cancelled.try_recv() {
            cancelled.push(index);
        }
        let mut entered = Vec::new();
        while let Ok(call) = self.entered.try_recv() {
            entered.push((
                call.index,
                call.task_text.chars().take(60).collect::<String>(),
            ));
        }
        let items = if self.workgraph.is_some() {
            self.voice_items()
                .await
                .iter()
                .map(|item| format!("{} {:?} rev={}", item.title, item.status, item.revision))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        panic!(
            "operation {operation} did not reach {expected:?} within {WAIT:?}: state={:?}\nsnapshots={snapshots:?}\nschedules={schedules:?}\nretained={retained:?}\nactive={active:?}\ncancelled_calls={cancelled:?}\nunconsumed_calls={entered:?}\nitems={items:?}\nnarrations={:?}",
            self.schedule_state(operation).await,
            self.narrations().await,
        );
    }

    async fn wait_for_completed(&self, operations: &[OperationId]) {
        wait_until(WAIT, || async {
            let mut all = true;
            for operation in operations {
                all &= self.schedule_state(operation).await
                    == Some(
                        meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed,
                    );
            }
            all
        })
        .await;
    }

    /// Wait until the schedule pass that follows `operation`'s blocked
    /// hand-back has run and found nothing to start: the request is back in
    /// the queue as blocked, and the pass marked it as told that it waits.
    /// The machine holds the request Blocked before that pass runs, so a row
    /// that changes what the request waits on reads this first.
    async fn wait_for_settled_hand_back(&self, operation: &OperationId) {
        wait_until(WAIT, || async {
            self.coordinator
                .schedules
                .lock()
                .await
                .values()
                .any(|schedule| {
                    schedule
                        .pending
                        .get(operation)
                        .is_some_and(|pending| pending.blocked && pending.queued_narrated)
                })
        })
        .await;
    }

    async fn narrations(&self) -> Vec<(LiveDelegationNarrationKind, String)> {
        self.control.narrations.lock().await.clone()
    }

    async fn events(&self) -> Vec<ExactProjectionControlEvent> {
        self.control.events.lock().await.clone()
    }

    async fn announced_releases(&self) -> Vec<(String, String)> {
        self.control.announced_releases.lock().await.clone()
    }

    async fn separate_narration_kinds(&self) -> Vec<LiveDelegationNarrationKind> {
        self.control.separate_narration_kinds.lock().await.clone()
    }

    /// Close a voice item the way a fork's `workgraph_close` tool call does.
    async fn close_item_as(&self, title: &str, status: meerkat::WorkStatus) {
        let item = self.voice_item_titled(title).await;
        self.workgraph
            .as_ref()
            .expect("workgraph")
            .close(meerkat::CloseWorkItemRequest {
                id: item.id,
                realm_id: None,
                namespace: None,
                expected_revision: item.revision,
                status,
            })
            .await
            .expect("close voice item");
    }

    async fn voice_items(&self) -> Vec<meerkat::WorkItem> {
        self.workgraph
            .as_ref()
            .expect("workgraph")
            .list(meerkat::WorkItemFilter {
                labels: vec![schedule::VOICE_WORK_LABEL.to_string()],
                include_terminal: true,
                ..meerkat::WorkItemFilter::default()
            })
            .await
            .expect("voice items")
    }

    async fn voice_item_titled(&self, title: &str) -> meerkat::WorkItem {
        self.voice_items()
            .await
            .into_iter()
            .find(|item| item.title == title)
            .unwrap_or_else(|| unreachable!("voice item {title:?} exists"))
    }

    async fn wait_for_retired(&self, expected: usize) {
        wait_until(WAIT, || async {
            let snapshots = self
                .runtime
                .live_delegation_recovery_snapshots(&self.session_id)
                .await
                .expect("snapshots");
            snapshots.len() == expected
                && snapshots.iter().all(|snapshot| {
                    snapshot.phase()
                        == meerkat_runtime::live_execution::LiveDelegationRecoveryPhase::Retired
                })
        })
        .await;
    }

    /// Close the fixture channel once every completed result has left the
    /// coordinator. A close with a result still queued for the provider
    /// merges that result into the source member as a new turn (the
    /// post-close path), which these scheduling tests do not drive.
    /// Close this channel's binding and open a replacement on the same
    /// runtime incarnation (same generation) sealing `member_turn_reasoning`.
    async fn reopen_with(
        &mut self,
        member_turn_reasoning: Option<
            meerkat_core::lifecycle::run_primitive::RequestReasoningPreference,
        >,
    ) {
        wait_until(WAIT, || async {
            self.coordinator.retained.lock().await.is_empty()
                && self
                    .coordinator
                    .result_delivery_tasks
                    .lock()
                    .await
                    .is_empty()
        })
        .await;
        self.coordinator
            .cancel_channel_binding(&self.provider_binding)
            .await;
        self.runtime
            .abandon_live_open_admission(&self.session_id, self.binding.channel_id())
            .await
            .expect("close the first channel");
        let previous_generation = self.binding.generation();
        self.binding = self
            .runtime
            .__test_open_live_context_channel_with_member_turn_reasoning(
                &self.session_id,
                0,
                member_turn_reasoning,
            )
            .await
            .expect("replacement binding");
        assert_eq!(
            self.binding.generation(),
            previous_generation,
            "the replacement channel shares the runtime incarnation"
        );
        self.provider_binding = provider_binding_from_runtime(&self.binding);
    }

    async fn close(self) {
        assert_eq!(
            self.handle.resolve_bridge_session_id(&self.identity).await,
            Some(self.session_id.clone()),
            "the source member keeps its session through voice scheduling"
        );
        wait_until(WAIT, || async {
            self.coordinator.retained.lock().await.is_empty()
                && self
                    .coordinator
                    .result_delivery_tasks
                    .lock()
                    .await
                    .is_empty()
        })
        .await;
        self.coordinator
            .cancel_channel_binding(&self.provider_binding)
            .await;
        self.runtime
            .abandon_live_open_admission(&self.session_id, self.binding.channel_id())
            .await
            .expect("close fixture channel");
        self.handle.shutdown().await.expect("shutdown");
    }
}

/// Poll `condition` until it holds or `timeout` elapses. The caller's
/// location is captured before the first await so a timeout names the wait
/// that failed.
#[track_caller]
#[allow(
    clippy::panic,
    reason = "a timed-out test wait fails with its call site as the message"
)]
fn wait_until<F, Fut>(
    timeout: std::time::Duration,
    mut condition: F,
) -> impl std::future::Future<Output = ()>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let caller = std::panic::Location::caller();
    async move {
        tokio::time::timeout(timeout, async {
            loop {
                if condition().await {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "condition at {}:{} did not hold within {timeout:?}",
                caller.file(),
                caller.line()
            )
        });
    }
}

fn kinds(narrations: &[(LiveDelegationNarrationKind, String)]) -> Vec<LiveDelegationNarrationKind> {
    narrations.iter().map(|(kind, _)| *kind).collect()
}

#[tokio::test]
async fn two_delegations_run_in_parallel_and_both_complete() {
    let mut fx = fixture(true).await;
    let first = fx.delegate("first", "find the fastest train to Oslo").await;
    let second = fx
        .delegate("second", "summarize the budget spreadsheet")
        .await;

    // Both forks reach the model before either finishes: arrival never
    // cancels or waits for the earlier delegation.
    let a = fx.next_call().await;
    let b = fx.next_call().await;
    assert_eq!(
        [a.index, b.index]
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>(),
        [0, 1].into_iter().collect()
    );
    fx.assert_nothing_cancelled();
    assert_eq!(
        fx.schedule_state(&first).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Running)
    );
    assert_eq!(
        fx.schedule_state(&second).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Running)
    );

    fx.client.release(1);
    fx.client.release(0);
    fx.wait_for_completed(&[first.clone(), second.clone()])
        .await;
    fx.wait_for_retired(2).await;
    fx.assert_nothing_cancelled();

    // Each delegation was narrated as started and as finished.
    wait_until(WAIT, || async {
        fx.narrations()
            .await
            .iter()
            .filter(|(kind, _)| *kind == LiveDelegationNarrationKind::Completed)
            .count()
            == 2
    })
    .await;
    let narrations = fx.narrations().await;
    let claimed = narrations
        .iter()
        .filter(|(kind, _)| *kind == LiveDelegationNarrationKind::Claimed)
        .count();
    let completed = narrations
        .iter()
        .filter(|(kind, _)| *kind == LiveDelegationNarrationKind::Completed)
        .count();
    assert_eq!((claimed, completed), (2, 2), "{narrations:?}");
    assert!(
        narrations.iter().any(
            |(kind, text)| *kind == LiveDelegationNarrationKind::Completed
                && text.contains("find the fastest train to Oslo")
        ),
        "{narrations:?}"
    );

    // The Completed sentence is never its own provider event: it rides in
    // the release of the result it introduces, so the provider never holds
    // "Finished ..." without that result (Turbo S S101: sent separately it
    // was answered with an invented value before the result landed).
    assert!(
        !fx.separate_narration_kinds()
            .await
            .contains(&LiveDelegationNarrationKind::Completed),
        "{:?}",
        fx.separate_narration_kinds().await
    );
    let announced = fx.announced_releases().await;
    assert_eq!(announced.len(), 2, "{announced:?}");
    assert!(announced.iter().any(|(key, text)| key == "first-delegation"
        && text.contains("find the fastest train to Oslo")
        && text.starts_with("Finished voice request")));
    assert!(announced.iter().any(
        |(key, text)| key == "second-delegation" && text.starts_with("Finished voice request")
    ));

    // The Completed sentence and the result it introduces are released under
    // one hold of the channel's delegation append lane: nothing from the
    // other worker lands between them.
    let events = fx.events().await;
    for (index, event) in events.iter().enumerate() {
        if let ExactProjectionControlEvent::Narration(
            LiveDelegationNarrationKind::Completed,
            text,
        ) = event
        {
            let key = if text.contains("find the fastest train to Oslo") {
                "first-delegation"
            } else {
                "second-delegation"
            };
            assert_eq!(
                events.get(index + 1),
                Some(&ExactProjectionControlEvent::Release(key.to_string())),
                "{events:?}"
            );
        }
    }

    // Each item's close settles after its result's release, off that path.
    wait_until(WAIT, || async {
        fx.voice_items()
            .await
            .iter()
            .all(|item| item.status == meerkat::WorkStatus::Completed)
    })
    .await;
    let items = fx.voice_items().await;
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|item| {
        item.evidence_refs
            .iter()
            .any(|evidence| evidence.kind == "live_delegation_result")
    }));
    fx.close().await;
}

/// combined5 S102 R3: the worker's turn asked another member, and the voice
/// answered the "Finished voice request ... The result follows."
/// announcement with an invented reply before the member had answered. A
/// result released while the worker's peer request still awaits its answer
/// carries those members, so the broker sends its pending-answer notice
/// ahead of the result, and no Completed sentence goes out before them. An
/// ordinary result keeps its Completed sentence and carries no members.
#[tokio::test]
async fn a_result_awaiting_a_peer_answer_is_released_without_the_completed_sentence() {
    for awaiting in [true, false] {
        let mut fx = fixture(true).await;
        *fx.coordinator
            .awaiting_peer_replies_for_test
            .lock()
            .expect("override") = Some(if awaiting {
            vec!["analyst-pemberton".to_string()]
        } else {
            Vec::new()
        });
        let operation = fx
            .delegate("ask", "ask analyst-pemberton what time it is")
            .await;
        let call = fx.next_call().await;
        fx.client.release(call.index);
        fx.wait_for_completed(std::slice::from_ref(&operation))
            .await;
        wait_until(WAIT, || async {
            !fx.control.releases.lock().await.is_empty()
        })
        .await;
        let narrations = fx.narrations().await;
        let expected = if awaiting {
            vec![LiveDelegationNarrationKind::Claimed]
        } else {
            vec![
                LiveDelegationNarrationKind::Claimed,
                LiveDelegationNarrationKind::Completed,
            ]
        };
        assert_eq!(
            kinds(&narrations),
            expected,
            "awaiting={awaiting}: {narrations:?}"
        );
        let awaiting_releases = fx.control.awaiting_peer_replies.lock().await.clone();
        let expected_members: Vec<Vec<String>> = if awaiting {
            vec![vec!["analyst-pemberton".to_string()]]
        } else {
            vec![Vec::new()]
        };
        assert_eq!(awaiting_releases, expected_members, "awaiting={awaiting}");
        fx.assert_nothing_cancelled();
        fx.close().await;
    }
}

#[tokio::test]
async fn fifth_delegation_waits_for_a_worker_slot_and_is_narrated_queued() {
    let mut fx = fixture(true).await;
    let mut operations = Vec::new();
    for index in 0..5 {
        operations.push(
            fx.delegate(&format!("d{index}"), &format!("voice task number {index}"))
                .await,
        );
    }
    let mut running = std::collections::BTreeSet::new();
    for _ in 0..4 {
        running.insert(fx.next_call().await.index);
    }
    assert_eq!(running, (0..4).collect());
    fx.expect_no_call().await;
    assert_eq!(
        fx.schedule_state(&operations[4]).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Created)
    );
    wait_until(WAIT, || async {
        fx.narrations()
            .await
            .iter()
            .any(|(kind, _)| *kind == LiveDelegationNarrationKind::Queued)
    })
    .await;
    let queued = fx
        .narrations()
        .await
        .into_iter()
        .find(|(kind, _)| *kind == LiveDelegationNarrationKind::Queued)
        .expect("queued narration");
    assert_eq!(
        queued.1,
        "Voice request queued: \"voice task number 4\". 4 request(s) are running ahead of it; it starts when a slot frees."
    );

    // Finishing one worker frees a slot; the queued item starts.
    fx.client.release(2);
    let fifth = fx.next_call().await;
    assert_eq!(fifth.index, 4);
    assert!(fifth.user_text.contains("voice task number 4"));
    for index in [0, 1, 3, 4] {
        fx.client.release(index);
    }
    fx.wait_for_completed(&operations).await;
    fx.wait_for_retired(5).await;
    fx.assert_nothing_cancelled();
    fx.close().await;
}

#[tokio::test]
async fn blocked_worker_is_retired_and_requeued_with_the_dependency_result() {
    let mut fx = fixture(true).await;
    let first = fx.delegate("first", "collect the quarterly numbers").await;
    let second = fx
        .delegate("second", "write the summary from the numbers")
        .await;
    let first_call = fx.next_call().await;
    let second_call = fx.next_call().await;
    assert_eq!(
        [first_call.index, second_call.index]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>(),
        [0, 1].into_iter().collect()
    );
    let first_call_index = if first_call.task_text.contains("quarterly") {
        first_call.index
    } else {
        second_call.index
    };
    let second_call_index = 1 - first_call_index;
    let fork_instructions_seen = [&first_call, &second_call].iter().all(|call| {
        call.user_text.contains("collect the quarterly")
            || call.user_text.contains("write the summary")
    });
    assert!(fork_instructions_seen);

    // The second worker declares its dependency exactly the way its briefing
    // says: a `blocks` edge from the first item, then release, then end turn.
    let workgraph = fx.workgraph.clone().expect("workgraph");
    let first_item = fx.voice_item_titled("collect the quarterly numbers").await;
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    assert_eq!(second_item.status, meerkat::WorkStatus::InProgress);
    workgraph
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: first_item.id.clone(),
            to_id: second_item.id.clone(),
        })
        .await
        .expect("blocks edge");
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: second_item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: second_item.revision,
        })
        .await
        .expect("release behind the blocker");
    fx.client.release(second_call_index);
    fx.wait_for_schedule_state(
        &second,
        meerkat_runtime::live_execution::LiveDelegationScheduleState::Blocked,
    )
    .await;
    wait_until(WAIT, || async {
        fx.narrations()
            .await
            .iter()
            .any(|(kind, _)| *kind == LiveDelegationNarrationKind::Blocked)
    })
    .await;
    let blocked = fx
        .narrations()
        .await
        .into_iter()
        .find(|(kind, _)| *kind == LiveDelegationNarrationKind::Blocked)
        .expect("blocked narration");
    assert_eq!(
        blocked.1,
        "Voice request \"write the summary from the numbers\" is waiting for \"collect the quarterly numbers\" to finish first."
    );
    // Nothing was released to the provider for the blocked worker.
    assert!(fx.control.releases.lock().await.is_empty());
    fx.expect_no_call().await;

    // The dependency finishes: its item closes, the blocked item becomes
    // ready, the same operation binds a fresh worker with the result.
    fx.client.release(first_call_index);
    let restarted = fx.next_call().await;
    assert_eq!(restarted.index, 2);
    assert!(
        restarted
            .user_text
            .contains("Results of the voice requests this one waited for"),
        "{}",
        restarted.user_text
    );
    assert!(
        restarted
            .user_text
            .contains(&format!("completed:{first_call_index}")),
        "{}",
        restarted.user_text
    );
    assert!(
        restarted
            .user_text
            .contains("write the summary from the numbers")
    );
    assert_eq!(
        fx.schedule_state(&second).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Running)
    );
    fx.client.release(2);
    fx.wait_for_completed(&[first.clone(), second.clone()])
        .await;
    fx.assert_nothing_cancelled();
    wait_until(WAIT, || async {
        fx.narrations()
            .await
            .iter()
            .filter(|(kind, _)| *kind == LiveDelegationNarrationKind::Completed)
            .count()
            == 2
    })
    .await;
    let second_narrations = fx
        .narrations()
        .await
        .into_iter()
        .filter(|(_, text)| text.contains("write the summary from the numbers"))
        .collect::<Vec<_>>();
    assert_eq!(
        kinds(&second_narrations),
        vec![
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Blocked,
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Completed,
        ],
        "{second_narrations:?}"
    );
    wait_until(WAIT, || async {
        fx.voice_item_titled("write the summary from the numbers")
            .await
            .status
            == meerkat::WorkStatus::Completed
    })
    .await;
    fx.close().await;
}

/// A worker closes its own work item as completed before it gives its last
/// answer, as its briefing tells it to. From that close the request that
/// waited on it is ready in the WorkGraph, while the result it waited for
/// does not exist yet: it is recorded when that worker's turn has ended. A
/// schedule pass in between (here a new request arrives) must not restart
/// the waiting request: restarted then, it ran with neither its dependency's
/// result nor a word that the result was missing. It restarts when the worker
/// it waited on has ended, with that worker's result.
#[tokio::test]
async fn a_waiting_request_restarts_only_after_the_worker_it_waited_on_has_ended() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(true).await;
    let first_request = "collect the quarterly numbers";
    let second_request = "write the summary from the numbers";
    let third_request = "check the calendar for Friday";
    let first = fx.delegate("first", first_request).await;
    let second = fx.delegate("second", second_request).await;
    let first_call = fx.next_call().await;
    let second_call = fx.next_call().await;
    let first_call_index = if first_call.task_text.contains("quarterly") {
        first_call.index
    } else {
        second_call.index
    };
    let second_call_index = 1 - first_call_index;

    // The second worker declares its dependency on the first request the way
    // its briefing says, and hands back.
    let workgraph = fx.workgraph.clone().expect("workgraph");
    let first_item = fx.voice_item_titled(first_request).await;
    let second_item = fx.voice_item_titled(second_request).await;
    workgraph
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: first_item.id.clone(),
            to_id: second_item.id.clone(),
        })
        .await
        .expect("blocks edge");
    let second_item = fx.voice_item_titled(second_request).await;
    workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: second_item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: second_item.revision,
        })
        .await
        .expect("release behind the blocker");
    fx.client.release(second_call_index);
    fx.wait_for_schedule_state(&second, State::Blocked).await;

    // The first worker closes its own item as completed. Its turn has not
    // ended: its model call is still held.
    fx.close_item_as(first_request, meerkat::WorkStatus::Completed)
        .await;

    // A new request arrives, which runs the schedule. It starts; the waiting
    // request does not, although its item is ready now. Every model call
    // that starts in the quiet window is read, in whatever order the two
    // workers reach the model.
    let third = fx.delegate("third", third_request).await;
    let mut started = vec![fx.next_call().await];
    while let Ok(Some(call)) = tokio::time::timeout(QUIET, fx.entered.recv()).await {
        started.push(call);
    }
    let early = started
        .iter()
        .find(|call| call.task_text.contains(second_request));
    assert!(
        early.is_none(),
        "the waiting request restarted while the worker of its dependency was still running, \
         without its dependency's result: {}",
        early
            .map(|call| call.task_text.as_str())
            .unwrap_or_default()
    );
    assert_eq!(started.len(), 1, "only the new request starts");
    let started = started.remove(0);
    assert!(
        started.task_text.contains(third_request),
        "{}",
        started.task_text
    );
    assert_eq!(
        fx.schedule_state(&second).await,
        Some(State::Blocked),
        "the waiting request stays blocked until the worker it waited on has ended"
    );

    // The first worker's turn ends: its result exists, and the waiting
    // request restarts with it.
    fx.client.release(first_call_index);
    let restarted = fx.next_call().await;
    assert!(
        restarted.task_text.contains(second_request),
        "{}",
        restarted.task_text
    );
    assert!(
        restarted
            .task_text
            .contains("Results of the voice requests this one waited for"),
        "{}",
        restarted.task_text
    );
    assert!(
        restarted
            .task_text
            .contains(&format!("completed:{first_call_index}")),
        "{}",
        restarted.task_text
    );
    fx.client.release(started.index);
    fx.client.release(restarted.index);
    fx.wait_for_completed(&[first.clone(), second.clone(), third.clone()])
        .await;
    fx.assert_nothing_cancelled();
    fx.close().await;
}

/// #1820: an item's WorkGraph close is maintenance, not the result's release
/// path. With the first item's close held, its result still reaches the
/// provider, and the item that waits on it stays parked. Once the close
/// settles, the item carries its evidence and the waiting operation restarts
/// with no new user event.
#[tokio::test]
async fn a_result_is_released_before_its_work_item_close_settles() {
    let mut fx = fixture(true).await;
    let first = fx.delegate("first", "collect the quarterly numbers").await;
    let second = fx
        .delegate("second", "write the summary from the numbers")
        .await;
    let first_call = fx.next_call().await;
    let second_call = fx.next_call().await;
    let first_call_index = if first_call.task_text.contains("quarterly") {
        first_call.index
    } else {
        second_call.index
    };
    let second_call_index = 1 - first_call_index;
    let workgraph = fx.workgraph.clone().expect("workgraph");
    let first_item = fx.voice_item_titled("collect the quarterly numbers").await;
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: first_item.id.clone(),
            to_id: second_item.id.clone(),
        })
        .await
        .expect("blocks edge");
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: second_item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: second_item.revision,
        })
        .await
        .expect("release behind the blocker");
    fx.client.release(second_call_index);
    fx.wait_for_schedule_state(
        &second,
        meerkat_runtime::live_execution::LiveDelegationScheduleState::Blocked,
    )
    .await;

    let (entered_tx, entered_rx) = oneshot::channel();
    let (resume_tx, resume_rx) = oneshot::channel();
    *fx.coordinator
        .deferred_close_gate_for_test
        .lock()
        .expect("gate") = Some((entered_tx, resume_rx));
    fx.client.release(first_call_index);
    tokio::time::timeout(WAIT, entered_rx)
        .await
        .expect("the first item's close reached its gate")
        .expect("gate sender");
    wait_until(WAIT, || async {
        fx.control
            .releases
            .lock()
            .await
            .iter()
            .any(|(key, _)| key == "first-delegation")
    })
    .await;
    assert_eq!(
        fx.voice_item_titled("collect the quarterly numbers")
            .await
            .status,
        meerkat::WorkStatus::InProgress,
        "the result was released while its item's close was held"
    );
    fx.expect_no_call().await;

    resume_tx.send(()).expect("release the close");
    let restarted = fx.next_call().await;
    assert!(
        restarted
            .user_text
            .contains("write the summary from the numbers"),
        "{}",
        restarted.user_text
    );
    let first_item = fx.voice_item_titled("collect the quarterly numbers").await;
    assert_eq!(first_item.status, meerkat::WorkStatus::Completed);
    assert!(
        first_item
            .evidence_refs
            .iter()
            .any(|evidence| evidence.kind == "live_delegation_result")
    );
    fx.client.release(restarted.index);
    fx.wait_for_completed(&[first, second]).await;
    fx.close().await;
}

/// An item its worker leaves Open with no Blocks edge is ready only when the
/// WorkGraph says so: a not-before time still in the future keeps it
/// waiting, and nothing is released for it.
#[tokio::test]
async fn an_open_item_not_yet_due_keeps_its_worker_waiting() {
    let mut fx = fixture(true).await;
    let operation = fx.delegate("later", "call the venue tomorrow").await;
    let call = fx.next_call().await;
    let workgraph = fx.workgraph.clone().expect("workgraph");
    let item = fx.voice_item_titled("call the venue tomorrow").await;
    let item = workgraph
        .update(meerkat::UpdateWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            title: None,
            description: None,
            priority: None,
            completion_policy: None,
            labels: None,
            due_at: None,
            not_before: Some(chrono::Utc::now() + chrono::Duration::days(1)),
            snoozed_until: None,
            external_refs: Vec::new(),
        })
        .await
        .expect("defer the item");
    workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
        })
        .await
        .expect("release the deferred item");
    fx.client.release(call.index);
    fx.wait_for_schedule_state(
        &operation,
        meerkat_runtime::live_execution::LiveDelegationScheduleState::Blocked,
    )
    .await;
    assert!(fx.control.releases.lock().await.is_empty());
    assert_eq!(
        fx.voice_item_titled("call the venue tomorrow").await.status,
        meerkat::WorkStatus::Open
    );
    fx.close().await;
}

/// Channel close keeps every admitted delegation. Running forks keep their
/// machine custody and finish; a delegation still queued behind the worker
/// cap keeps its admission and starts on a fork of its own once a slot frees
/// after the close (it used to be cancelled as work that never started, so
/// its spoken request was neither executed nor recorded). Every result
/// merges into the source member instead of reaching the closed provider
/// channel.
#[tokio::test]
async fn channel_close_keeps_queued_admitted_work_and_every_fork_merges_into_the_source() {
    let mut fx = fixture(true).await;
    let mut operations = Vec::new();
    for index in 0..5 {
        operations.push(
            fx.delegate(&format!("c{index}"), &format!("long task {index}"))
                .await,
        );
    }
    let mut running = Vec::new();
    for _ in 0..4 {
        running.push(fx.next_call().await);
    }
    fx.expect_no_call().await;

    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");

    // The queued delegation keeps its admission, in the machine and in the
    // WorkGraph; the running ones keep theirs.
    assert_eq!(
        fx.schedule_state(&operations[4]).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Created),
        "an admitted delegation queued behind the worker cap survives the close"
    );
    assert_eq!(
        fx.voice_item_titled("long task 4").await.status,
        meerkat::WorkStatus::Open
    );
    for operation in &operations[..4] {
        assert_eq!(
            fx.schedule_state(operation).await,
            Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Running)
        );
    }
    fx.assert_nothing_cancelled();

    // The running forks finish after the close and each result merges into
    // the source member as injected execution context; the queued
    // delegation then runs on its own fork and merges too. The source member
    // runs one queued turn at a time, so every call is released as it
    // starts.
    for call in &running {
        fx.client.release(call.index);
    }
    let mut merges = Vec::new();
    let mut queued_fork = None;
    while merges.len() < 5 || queued_fork.is_none() {
        let call = fx.next_call().await;
        if call
            .task_text
            .contains("finished after the voice call ended")
        {
            merges.push(call.task_text.clone());
        } else {
            assert!(
                call.task_text.contains("long task 4"),
                "only the queued delegation starts after the close: {}",
                call.task_text
            );
            assert!(
                queued_fork.replace(call.index).is_none(),
                "the queued delegation starts once"
            );
        }
        fx.client.release(call.index);
    }
    for index in 0..5 {
        assert!(
            merges
                .iter()
                .any(|merge| merge.contains(&format!("long task {index}"))),
            "the result of long task {index} merges into the source member: {merges:?}"
        );
    }
    fx.wait_for_retired(5).await;
    let snapshots = fx
        .runtime
        .live_delegation_recovery_snapshots(&fx.session_id)
        .await
        .expect("snapshots");
    assert!(snapshots.iter().all(|snapshot| {
        snapshot.terminal() == Some(LiveDelegationWorkerTerminalKind::Completed) && snapshot.late()
    }));
    assert!(
        fx.control.releases.lock().await.is_empty(),
        "nothing reaches the closed provider channel"
    );
    // Completed work whose channel closed never dispatches a result; its
    // item still settles.
    for title in (0..5).map(|index| format!("long task {index}")) {
        wait_until(WAIT, || async {
            fx.voice_item_titled(&title).await.status == meerkat::WorkStatus::Completed
        })
        .await;
    }
    fx.assert_nothing_cancelled();
    fx.handle.shutdown().await.expect("shutdown");
}

/// Turbo S S107 (stuck close convergence): the provider's delegation reached
/// the host as the host began to close the channel. The lifecycle seam
/// admitted it and the control consumer queued it, then the observation
/// stream ended before the schedule pump read its WorkGraph readiness, and
/// the close cancelled the queued item as work that never started: the
/// spoken request was neither executed nor recorded. A delegation admitted
/// before the close runs after it, on its operation's own retired channel:
/// the request row and the executor input commit to the canonical session,
/// the existing member answers, and the worker settles late, like a worker
/// that was running at the close.
#[tokio::test]
async fn a_delegation_admitted_as_its_channel_closes_runs_after_the_close() {
    let mut fx = fixture_with_policy(true, LiveDelegationExecutionPolicy::ExistingMember).await;
    let request = "write a four line poem about lighthouses into lighthouse dot md";
    // The schedule pump stops at its next WorkGraph readiness read.
    let (pump_entered_tx, pump_entered) = oneshot::channel();
    let (resume_pump, pump_resume) = oneshot::channel();
    *fx.coordinator
        .pump_readiness_gate_for_test
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((pump_entered_tx, pump_resume));

    // The provider ends the user's turn in a client delegation: the
    // lifecycle seam admits it, then the control consumer receives it and
    // the observation stream ends once the test says so.
    let (turn, delegation, operation) = fx.admit_delegation_turn("closing", request).await;
    let (end_stream, stream_end) = oneshot::channel();
    fx.control
        .script_observations([
            ScriptedObservation::Observation(ExperimentalGptLiveControlObservation::Provider(
                LiveSidebandObservation::new(
                    fx.provider_binding.clone(),
                    LiveSidebandObservationKind::DelegationRequested {
                        turn,
                        delegation,
                        final_transcript: request.to_string(),
                        request_transcript: request.to_string(),
                        assistant_context: String::new(),
                        represented_user_rows: Vec::new(),
                    },
                ),
            )),
            ScriptedObservation::EndAfter(stream_end),
        ])
        .await;
    let consumer = {
        let coordinator = Arc::clone(&fx.coordinator);
        let control: Arc<dyn ExperimentalGptLiveControlPlane> =
            Arc::clone(&fx.control) as Arc<dyn ExperimentalGptLiveControlPlane>;
        let binding = fx.provider_binding.clone();
        tokio::spawn(async move {
            coordinator
                .run_channel(binding, control, CancellationToken::new())
                .await;
        })
    };
    tokio::time::timeout(WAIT, pump_entered)
        .await
        .expect("the queued delegation's pump reaches its readiness read")
        .expect("pump readiness gate");
    assert_eq!(
        fx.schedule_state(&operation).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Created),
        "the delegation is admitted and queued"
    );

    // The observation stream ends, so the control consumer realizes the
    // channel close, and the machine closes the channel. Only then does the
    // pump read the WorkGraph's readiness.
    let _ = end_stream.send(());
    tokio::time::timeout(WAIT, consumer)
        .await
        .expect("the control consumer ends with its observation stream")
        .expect("control consumer task");
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    let _ = resume_pump.send(());

    let (settled, calls) = fx.settle_releasing_calls(&operation).await;
    assert_eq!(
        settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed),
        "a delegation admitted before the close runs after it"
    );
    assert!(
        calls.iter().any(|call| call.task_text.contains(request)),
        "the existing member executed the request: {calls:?}"
    );
    let (spoken, executor_input, answered) = fx.source_committed(request).await;
    assert!(
        spoken,
        "the spoken request is committed to the canonical session"
    );
    assert!(
        executor_input,
        "the executor input is committed to the canonical session"
    );
    assert!(answered, "the member's answer is committed after it");
    let snapshots = fx
        .runtime
        .live_delegation_recovery_snapshots(&fx.session_id)
        .await
        .expect("snapshots");
    let snapshot = snapshots
        .iter()
        .find(|snapshot| snapshot.operation_id() == &operation)
        .expect("the worker is bound to the operation");
    assert_eq!(
        snapshot.terminal(),
        Some(LiveDelegationWorkerTerminalKind::Completed)
    );
    assert!(snapshot.late(), "it settled after its channel closed");
    assert_eq!(
        snapshot.worker_ownership(),
        LiveDelegationWorkerOwnership::ExistingMember
    );
    wait_until(WAIT, || async {
        fx.voice_item_titled(request).await.status == meerkat::WorkStatus::Completed
    })
    .await;
    assert!(
        fx.control.releases.lock().await.is_empty(),
        "nothing reaches the closed provider channel"
    );
    fx.assert_nothing_cancelled();
    fx.handle.shutdown().await.expect("shutdown");
}

/// A voice host that delegates to the existing member runs one delegated
/// turn at a time, so a second spoken request waits behind the first. When
/// the user ended the voice session while the first job ran, the second
/// request was cancelled as work that never started. It is admitted, so it
/// keeps its admission through the close and runs once the first job ends.
#[tokio::test]
async fn an_existing_member_request_queued_behind_a_running_one_runs_after_the_close() {
    let mut fx = fixture_with_policy(true, LiveDelegationExecutionPolicy::ExistingMember).await;
    let first_request = "draft the release notes";
    let second_request = "book the small meeting room";
    let first = fx.delegate("first", first_request).await;
    let running = fx.next_call().await;
    assert!(running.task_text.contains(first_request), "{running:?}");
    let second = fx.delegate("second", second_request).await;
    fx.expect_no_call().await;
    assert_eq!(
        fx.schedule_state(&second).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Created)
    );

    // The user ends the voice session while the first job runs.
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    assert_eq!(
        fx.schedule_state(&second).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Created),
        "an admitted request that has not started survives the close"
    );
    fx.assert_nothing_cancelled();

    // The first job finishes after the close; the second then starts.
    fx.client.release(running.index);
    let call = fx.next_call().await;
    assert!(
        call.task_text.contains(second_request),
        "the queued request starts after the close: {call:?}"
    );
    fx.client.release(call.index);
    fx.wait_for_completed(&[first.clone(), second.clone()])
        .await;
    let snapshots = fx
        .runtime
        .live_delegation_recovery_snapshots(&fx.session_id)
        .await
        .expect("snapshots");
    for operation in [&first, &second] {
        let snapshot = snapshots
            .iter()
            .find(|snapshot| snapshot.operation_id() == operation)
            .expect("each request bound the existing member");
        assert_eq!(
            snapshot.terminal(),
            Some(LiveDelegationWorkerTerminalKind::Completed)
        );
        assert!(snapshot.late(), "it settled after its channel closed");
    }
    for request in [first_request, second_request] {
        let (spoken, executor_input, answered) = fx.source_committed(request).await;
        assert!(
            spoken && executor_input && answered,
            "{request:?} is committed with its executor input and answer: spoken={spoken} executor_input={executor_input} answered={answered}"
        );
    }
    assert!(
        fx.control.releases.lock().await.is_empty(),
        "nothing reaches the closed provider channel"
    );
    fx.assert_nothing_cancelled();
    fx.handle.shutdown().await.expect("shutdown");
}

/// A fork still running at the close that then hands its item back blocked
/// behind another item is cancelled: the machine settles a blocked hand-back
/// on the unbound channel Cancelled (a requeue needs the binding), and the
/// WorkGraph item follows. It used to stay blocked with no schedule to wake
/// it. The fork it waited on still finishes and merges, and the closed
/// channel's schedule then drains.
#[tokio::test]
async fn a_fork_that_blocks_after_its_channel_closed_is_cancelled() {
    let mut fx = fixture(true).await;
    let first = fx.delegate("first", "collect the quarterly numbers").await;
    let second = fx
        .delegate("second", "write the summary from the numbers")
        .await;
    let first_call = fx.next_call().await;
    let second_call = fx.next_call().await;
    let (first_call, second_call) = if first_call.task_text.contains("quarterly") {
        (first_call, second_call)
    } else {
        (second_call, first_call)
    };
    let workgraph = fx.workgraph.clone().expect("workgraph");
    let first_item = fx.voice_item_titled("collect the quarterly numbers").await;
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: first_item.id.clone(),
            to_id: second_item.id.clone(),
        })
        .await
        .expect("blocks edge");
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: second_item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: second_item.revision,
        })
        .await
        .expect("release behind the blocker");

    // The channel closes while both forks run; then the second hands its
    // item back blocked behind the first.
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    fx.client.release(second_call.index);
    let (settled, _) = fx.settle_releasing_calls(&second).await;
    assert_eq!(
        settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Cancelled),
        "a fork that blocks after its channel closed is cancelled"
    );
    assert_eq!(
        fx.voice_item_titled("write the summary from the numbers")
            .await
            .status,
        meerkat::WorkStatus::Cancelled
    );
    fx.expect_no_call().await;

    // The first fork finishes and its result merges into the source member.
    fx.client.release(first_call.index);
    let merge = fx.next_call().await;
    assert!(
        merge
            .task_text
            .contains("finished after the voice call ended"),
        "{}",
        merge.task_text
    );
    fx.client.release(merge.index);
    fx.wait_for_completed(std::slice::from_ref(&first)).await;
    wait_until(WAIT, || async {
        fx.coordinator.schedules.lock().await.is_empty()
    })
    .await;
    fx.assert_nothing_cancelled();
    fx.handle.shutdown().await.expect("shutdown");
}

/// Whether `operation` is post-close work a channel reopened on the session
/// is told about.
fn is_post_close_work(fx: &Fixture, operation: &OperationId) -> bool {
    fx.coordinator
        .running_after_close
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains_key(operation)
}

impl Fixture {
    /// Release every model call until no post-close work is left: each
    /// owned result merged into the source member and its merge turn
    /// completed. A shutdown waits on a merge turn, so a merge call left
    /// unreleased would hold it.
    async fn release_until_post_close_work_settles(&mut self) {
        let started = std::time::Instant::now();
        loop {
            while let Ok(call) = self.entered.try_recv() {
                self.client.release(call.index);
            }
            let settled = self
                .coordinator
                .running_after_close
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty()
                && self
                    .coordinator
                    .merges_awaiting_commit
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .is_empty();
            if settled {
                return;
            }
            assert!(
                started.elapsed() < WAIT,
                "post-close work settles: notices and merges awaiting commit remain"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }
}

/// A continuation the user spoke while their delegation waited for a worker
/// is held for it. The channel then closes and the delegation starts after
/// the close: the held continuation joins its task under steer authority,
/// recorded delivered, so the request runs as spoken.
#[tokio::test]
async fn a_continuation_held_for_a_queued_delegation_joins_its_start_after_the_close() {
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.continue_utterance("second", "continuation-q", " with three headings")
        .await;
    assert!(
        !fx.steered("continuation-q").await,
        "no worker accepts input before it starts"
    );
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");

    fx.client.release(head.index);
    let (settled, calls) = fx.settle_releasing_calls(&second).await;
    assert_eq!(
        settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed),
        "the queued delegation runs after the close"
    );
    let tail = calls
        .iter()
        .find(|call| call.task_text.contains("serial task two"))
        .expect("the queued delegation's worker started after the close");
    assert!(
        tail.task_text.contains("with three headings"),
        "the held continuation joined the post-close worker's task: {tail:?}"
    );
    assert!(fx.steered("continuation-q").await);
    assert_eq!(
        fx.runtime
            .live_delegation_steer_delivered(&fx.session_id, "continuation-q")
            .await
            .expect("machine state"),
        Some(true)
    );
    fx.wait_for_completed(&[first, second]).await;
    fx.release_until_post_close_work_settles().await;
    fx.handle.shutdown().await.expect("shutdown");
}

/// A held continuation the machine refuses to join its delegation never
/// leaves the request to run without it: the start is retired, not run, and
/// recorded. Here the continuation's identity already steered another
/// delegation's running worker, and each continuation steers once. The
/// queued request ends Failed in the machine, is narrated as failed, and its
/// worker never starts.
#[tokio::test]
async fn a_held_continuation_the_machine_refuses_retires_the_start_instead_of_running_it() {
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.continue_utterance("first", "continuation-shared", " with three headings")
        .await;
    assert!(
        fx.steered("continuation-shared").await,
        "the continuation steered the running worker"
    );
    fx.continue_utterance("second", "continuation-shared", " with three headings")
        .await;

    fx.client.release(head.index);
    let (first_settled, mut calls) = fx.settle_releasing_calls(&first).await;
    assert_eq!(
        first_settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed)
    );
    let (settled, later_calls) = fx.settle_releasing_calls(&second).await;
    calls.extend(later_calls);
    assert_eq!(
        settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Failed),
        "a start whose held continuation cannot join is retired, not run"
    );
    assert!(
        calls
            .iter()
            .all(|call| !call.task_text.contains("serial task two")),
        "the queued request's worker never started: {calls:?}"
    );
    wait_until(WAIT, || async {
        fx.narrations()
            .await
            .iter()
            .any(|(kind, _)| *kind == LiveDelegationNarrationKind::Failed)
    })
    .await;
    fx.close().await;
}

/// The lifecycle seam admitted a delegation, then a retirement cancelled the
/// channel's run before the channel loop claimed it: the buffered request
/// never reached the loop. The admitted operation cannot run after the close
/// (its control payload never arrived), so the close settles it in the
/// machine as cancelled instead of leaving it Created with no schedule and no
/// worker.
#[tokio::test]
async fn a_delegation_admitted_but_unclaimed_when_a_retirement_closes_the_channel_is_cancelled() {
    let mut fx = fixture_with_policy(true, LiveDelegationExecutionPolicy::ExistingMember).await;
    let request = "write a four line poem about lighthouses";
    let (turn, delegation, operation) = fx.admit_delegation_turn("forced", request).await;
    fx.control
        .script_observations([ScriptedObservation::Observation(
            ExperimentalGptLiveControlObservation::Provider(LiveSidebandObservation::new(
                fx.provider_binding.clone(),
                LiveSidebandObservationKind::DelegationRequested {
                    turn,
                    delegation,
                    final_transcript: request.to_string(),
                    request_transcript: request.to_string(),
                    assistant_context: String::new(),
                    represented_user_rows: Vec::new(),
                },
            )),
        )])
        .await;
    // The retirement cancels the run first; the loop's biased select takes
    // the cancellation before the buffered request.
    let cancellation = CancellationToken::new();
    cancellation.cancel();
    let control: Arc<dyn ExperimentalGptLiveControlPlane> =
        Arc::clone(&fx.control) as Arc<dyn ExperimentalGptLiveControlPlane>;
    fx.coordinator
        .run_channel(fx.provider_binding.clone(), control, cancellation)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    fx.expect_no_call().await;
    assert_eq!(
        fx.schedule_state(&operation).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Cancelled),
        "an admitted delegation the loop never claimed is settled at the close"
    );
    assert!(
        fx.coordinator.schedules.lock().await.is_empty(),
        "nothing was scheduled for it"
    );
    fx.handle.shutdown().await.expect("shutdown");
}

/// Nothing runs and no timer is armed when the channel closes; a queued
/// delegation waits on blocked work, and the close cancels that blocked
/// work. Only the close's own schedule wake can start the waiting delegation
/// after the close.
#[tokio::test]
async fn the_close_wakes_work_waiting_on_blocked_work_it_cancels() {
    let mut fx = fixture(true).await;
    let _a = fx.delegate("a", "collect the quarterly numbers").await;
    let b = fx.delegate("b", "write the summary from the numbers").await;
    let call_one = fx.next_call().await;
    let call_two = fx.next_call().await;
    let (a_call, b_call) = if call_one.task_text.contains("quarterly") {
        (call_one, call_two)
    } else {
        (call_two, call_one)
    };
    let workgraph = fx.workgraph.clone().expect("workgraph");
    let a_item = fx.voice_item_titled("collect the quarterly numbers").await;
    let b_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: a_item.id.clone(),
            to_id: b_item.id.clone(),
        })
        .await
        .expect("blocks edge a -> b");
    let b_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: b_item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: b_item.revision,
        })
        .await
        .expect("release b behind a");
    fx.client.release(b_call.index);
    fx.wait_for_schedule_state(
        &b,
        meerkat_runtime::live_execution::LiveDelegationScheduleState::Blocked,
    )
    .await;
    fx.expect_no_call().await;

    // C arrives with the pump held at its readiness read, so C waits on B.
    let (pump_entered_tx, pump_entered) = oneshot::channel();
    let (resume_pump, pump_resume) = oneshot::channel();
    *fx.coordinator
        .pump_readiness_gate_for_test
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((pump_entered_tx, pump_resume));
    let c = fx
        .delegate("c", "draft the press release from the summary")
        .await;
    tokio::time::timeout(WAIT, pump_entered)
        .await
        .expect("c's pump reaches its readiness read")
        .expect("pump readiness gate");
    let c_item = fx
        .voice_item_titled("draft the press release from the summary")
        .await;
    workgraph
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: b_item.id.clone(),
            to_id: c_item.id.clone(),
        })
        .await
        .expect("blocks edge b -> c");
    let _ = resume_pump.send(());
    fx.expect_no_call().await;
    assert_eq!(
        fx.schedule_state(&c).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Created)
    );

    // The close cancels B (blocked); C's blocker failed, so C may start.
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    let call = tokio::time::timeout(WAIT, fx.entered.recv())
        .await
        .expect("the waiting delegation starts after the close")
        .expect("client alive");
    assert!(
        call.task_text.contains("draft the press release"),
        "{call:?}"
    );
    assert_eq!(
        fx.schedule_state(&b).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Cancelled)
    );
    fx.client.release(call.index);
    fx.client.release(a_call.index);
    let (settled, _) = fx.settle_releasing_calls(&c).await;
    assert_eq!(
        settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed)
    );
    fx.release_until_post_close_work_settles().await;
    fx.handle.shutdown().await.expect("shutdown");
}

/// An owned delegation still waiting for its worker at the close is
/// post-close work: a channel reopened on the session is told that work from
/// the earlier call is still finishing, as it is for the fork running at the
/// close.
#[tokio::test]
async fn an_owned_delegation_waiting_at_the_close_is_post_close_work() {
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    assert!(
        is_post_close_work(&fx, &first),
        "the running fork is post-close work"
    );
    assert!(
        is_post_close_work(&fx, &second),
        "the waiting fork is post-close work too"
    );
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    fx.client.release(head.index);
    let (settled, _) = fx.settle_releasing_calls(&second).await;
    assert_eq!(
        settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed)
    );
    wait_until(WAIT, || async {
        !is_post_close_work(&fx, &first) && !is_post_close_work(&fx, &second)
    })
    .await;
    fx.release_until_post_close_work_settles().await;
    fx.handle.shutdown().await.expect("shutdown");
}

/// An owned delegation waiting at the close is post-close work until its
/// start after the close is retired (here a held continuation the machine
/// refuses): then a reopened channel is no longer told that work from the
/// earlier call is still finishing.
#[tokio::test]
async fn an_owned_delegation_retired_after_the_close_stops_being_post_close_work() {
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.continue_utterance("first", "continuation-shared", " with three headings")
        .await;
    fx.continue_utterance("second", "continuation-shared", " with three headings")
        .await;
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    assert!(is_post_close_work(&fx, &second));

    fx.client.release(head.index);
    let (first_settled, mut calls) = fx.settle_releasing_calls(&first).await;
    assert_eq!(
        first_settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed)
    );
    let (settled, later_calls) = fx.settle_releasing_calls(&second).await;
    calls.extend(later_calls);
    assert_eq!(
        settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Failed),
        "its start after the close is retired"
    );
    assert!(
        calls
            .iter()
            .all(|call| !call.task_text.contains("serial task two")),
        "the retired request's worker never started: {calls:?}"
    );
    wait_until(WAIT, || async { !is_post_close_work(&fx, &second) }).await;
    fx.release_until_post_close_work_settles().await;
    fx.handle.shutdown().await.expect("shutdown");
}

/// A durable fork's start after its channel closed can meet the source member
/// mid-turn at the fork cut: the executor refuses with a busy source before
/// anything physical exists. The machine records the start as not started,
/// the operation requeues on its own closed channel, and the retry runs it.
#[tokio::test]
async fn a_start_after_the_close_that_meets_a_busy_source_requeues_and_runs() {
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    fx.coordinator
        .source_busy_starts_for_test
        .store(1, std::sync::atomic::Ordering::Release);

    fx.client.release(head.index);
    // The first fork finishes and its result merges into the source member;
    // every model call is released until the second delegation's start after
    // the close has met the busy source. That start is recorded as not
    // started and requeued: the operation is Created again while its retry
    // waits.
    let started = std::time::Instant::now();
    let mut calls = Vec::new();
    while fx
        .coordinator
        .source_busy_starts_for_test
        .load(std::sync::atomic::Ordering::Acquire)
        != 0
    {
        assert!(
            started.elapsed() < WAIT,
            "the delegation's start after the close is attempted"
        );
        while let Ok(call) = fx.entered.try_recv() {
            fx.client.release(call.index);
            calls.push(call);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    fx.wait_for_schedule_state(
        &second,
        meerkat_runtime::live_execution::LiveDelegationScheduleState::Created,
    )
    .await;
    let (settled, later_calls) = fx.settle_releasing_calls(&second).await;
    calls.extend(later_calls);
    assert_eq!(
        settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed),
        "the requeued start runs after the close"
    );
    assert!(
        calls
            .iter()
            .any(|call| call.task_text.contains("serial task two")),
        "{calls:?}"
    );
    fx.wait_for_completed(&[first, second]).await;
    fx.release_until_post_close_work_settles().await;
    fx.handle.shutdown().await.expect("shutdown");
}

/// An owned fork that is mid-start at the close (taken off its queue, its
/// worker not yet running) starts and runs after the close like one still
/// queued, so it is post-close work too: a channel reopened on the session
/// meanwhile is told that work from the earlier call is still finishing.
#[tokio::test]
async fn an_owned_fork_mid_start_at_the_close_is_post_close_work() {
    let mut fx = fixture(false).await;
    let (start_entered_tx, start_entered) = oneshot::channel();
    let (resume_start, start_resume) = oneshot::channel();
    *fx.coordinator
        .start_gate_for_test
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) =
        Some((start_entered_tx, start_resume));
    let operation = fx.delegate("starting", "serial task one").await;
    tokio::time::timeout(WAIT, start_entered)
        .await
        .expect("the start begins")
        .expect("start gate");

    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    assert!(
        is_post_close_work(&fx, &operation),
        "a fork mid-start at the close is post-close work"
    );

    let _ = resume_start.send(());
    let (settled, calls) = fx.settle_releasing_calls(&operation).await;
    assert_eq!(
        settled,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed)
    );
    assert!(
        calls
            .iter()
            .any(|call| call.task_text.contains("serial task one")),
        "{calls:?}"
    );
    wait_until(WAIT, || async { !is_post_close_work(&fx, &operation) }).await;
    fx.release_until_post_close_work_settles().await;
    fx.handle.shutdown().await.expect("shutdown");
}

/// The reasoning preference a channel's open sealed reaches a delegated turn
/// that starts after that channel closed (both execution policies): the
/// delegation keeps the preference it was admitted under, although the close
/// removed the channel's own.
#[tokio::test]
async fn a_delegation_started_after_its_channel_closed_keeps_the_channel_reasoning_preference() {
    use meerkat_core::lifecycle::run_primitive::{ReasoningEffort, RequestReasoningPreference};
    use meerkat_core::model_profile::capabilities::EffortLevel;
    for policy in [
        LiveDelegationExecutionPolicy::DurableFork,
        LiveDelegationExecutionPolicy::ExistingMember,
    ] {
        let mut fx = fixture_with_reasoning(
            false,
            policy,
            Some(RequestReasoningPreference::set(EffortLevel::Low).expect("low")),
        )
        .await;
        let _first = fx.delegate("first", "draft the outline").await;
        let head = fx.next_call().await;
        assert_eq!(head.reasoning_effort, Some(ReasoningEffort::Low));
        let second = fx.delegate("second", "draft the summary").await;
        fx.coordinator
            .cancel_channel_binding(&fx.provider_binding)
            .await;
        fx.runtime
            .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
            .await
            .expect("channel closes");

        fx.client.release(head.index);
        let (settled, calls) = fx.settle_releasing_calls(&second).await;
        assert_eq!(
            settled,
            Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed),
            "{policy:?}"
        );
        let call = calls
            .iter()
            .find(|call| call.task_text.contains("draft the summary"))
            .expect("the delegation ran after the close");
        assert_eq!(
            call.reasoning_effort,
            Some(ReasoningEffort::Low),
            "{policy:?}: the turn started after the close keeps the sealed preference"
        );
        fx.release_until_post_close_work_settles().await;
        fx.handle.shutdown().await.expect("shutdown");
    }
}

/// A continuation held for a queued fork joins that fork's start, and the
/// start then meets a busy source at the fork cut: nothing physical started,
/// so the request is deferred and retried. The retry runs the same request,
/// with the words the user spoke for it, and the machine records them
/// delivered only once a worker started with them.
#[tokio::test]
async fn a_continuation_folded_into_a_start_joins_its_busy_source_retry() {
    folded_continuation_joins_the_busy_source_retry(false).await;
}

/// The same for a start after the channel closed.
#[tokio::test]
async fn a_continuation_folded_into_a_start_after_the_close_joins_its_busy_source_retry() {
    folded_continuation_joins_the_busy_source_retry(true).await;
}

async fn folded_continuation_joins_the_busy_source_retry(close_first: bool) {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.continue_utterance("second", "continuation-q", " with three headings")
        .await;
    assert!(
        !fx.steered("continuation-q").await,
        "the continuation is held for the queued delegation"
    );
    if close_first {
        fx.coordinator
            .cancel_channel_binding(&fx.provider_binding)
            .await;
        fx.runtime
            .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
            .await
            .expect("channel closes");
    }
    fx.coordinator
        .source_busy_starts_for_test
        .store(1, Ordering::Release);
    fx.client.release(head.index);
    // Every model call is released until the queued delegation's first
    // start has met the busy source.
    let started = std::time::Instant::now();
    let mut calls = Vec::new();
    while fx
        .coordinator
        .source_busy_starts_for_test
        .load(Ordering::Acquire)
        != 0
    {
        assert!(
            started.elapsed() < WAIT,
            "the queued delegation's first start is attempted"
        );
        while let Ok(call) = fx.entered.try_recv() {
            fx.client.release(call.index);
            calls.push(call);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // Read before the retry: the deferred start ran nothing.
    let delivered_before_retry = fx
        .runtime
        .live_delegation_steer_delivered(&fx.session_id, "continuation-q")
        .await
        .expect("machine state");
    let (settled, later_calls) = fx.settle_releasing_calls(&second).await;
    calls.extend(later_calls);
    assert_eq!(
        settled,
        Some(State::Completed),
        "the busy-source retry runs"
    );
    let tail = calls
        .iter()
        .find(|call| call.task_text.contains("serial task two"))
        .expect("the retried start's worker ran");
    assert!(
        tail.task_text.contains("with three headings"),
        "the held continuation reaches the retried start's task: {tail:?}"
    );
    assert_eq!(
        delivered_before_retry, None,
        "a start that met a busy source delivered nothing"
    );
    assert!(fx.steered("continuation-q").await);
    assert_eq!(
        fx.runtime
            .live_delegation_steer_delivered(&fx.session_id, "continuation-q")
            .await
            .expect("machine state"),
        Some(true)
    );
    fx.wait_for_completed(&[first, second]).await;
    if close_first {
        fx.release_until_post_close_work_settles().await;
        fx.handle.shutdown().await.expect("shutdown");
    } else {
        fx.close().await;
    }
}

/// A fork hands its item back blocked while its channel is still bound. Its
/// realization read the machine's settlement (Blocked) when the close's sweep
/// and the machine's unbind land, before it takes the schedule lock. Blocked
/// work a close finds is cancelled, so this hand-back ends Cancelled too, in
/// the machine and in the WorkGraph, and the closed schedule keeps nothing to
/// requeue.
#[tokio::test]
async fn a_blocked_hand_back_realized_across_the_close_is_cancelled() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(true).await;
    let first = fx.delegate("first", "collect the quarterly numbers").await;
    let second = fx
        .delegate("second", "write the summary from the numbers")
        .await;
    let first_call = fx.next_call().await;
    let second_call = fx.next_call().await;
    let (first_call, second_call) = if first_call.task_text.contains("quarterly") {
        (first_call, second_call)
    } else {
        (second_call, first_call)
    };
    let workgraph = fx.workgraph.clone().expect("workgraph");
    let first_item = fx.voice_item_titled("collect the quarterly numbers").await;
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: first_item.id.clone(),
            to_id: second_item.id.clone(),
        })
        .await
        .expect("blocks edge");
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: second_item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: second_item.revision,
        })
        .await
        .expect("release behind the blocker");

    let (entered_tx, entered) = oneshot::channel();
    let (resume, resume_rx) = oneshot::channel();
    *fx.coordinator
        .realization_lock_gate_for_test
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered_tx, resume_rx));
    fx.client.release(second_call.index);
    tokio::time::timeout(WAIT, entered)
        .await
        .expect("the blocked hand-back's realization reaches the schedule lock")
        .expect("realization gate");
    assert_eq!(
        fx.schedule_state(&second).await,
        Some(State::Blocked),
        "the machine recorded the hand-back while the channel was bound"
    );
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    let _ = resume.send(());
    tokio::time::sleep(QUIET).await;
    assert_eq!(
        fx.schedule_state(&second).await,
        Some(State::Cancelled),
        "a blocked hand-back realized across the close is cancelled"
    );
    assert_eq!(
        fx.voice_item_titled("write the summary from the numbers")
            .await
            .status,
        meerkat::WorkStatus::Cancelled
    );
    assert!(
        !fx.coordinator
            .schedules
            .lock()
            .await
            .values()
            .any(|schedule| schedule.pending.contains_key(&second)),
        "the closed schedule keeps nothing to requeue"
    );

    // The fork it waited on finishes after the close; its result merges.
    fx.client.release(first_call.index);
    let (settled, _) = fx.settle_releasing_calls(&first).await;
    assert_eq!(settled, Some(State::Completed));
    fx.release_until_post_close_work_settles().await;
    fx.handle.shutdown().await.expect("shutdown");
}

/// How a worker's completed turn was classified against its item, recorded
/// while the channel was bound, for the restart rows below.
#[derive(Clone, Copy, Debug)]
enum RecordedClassification {
    /// The worker handed its item back blocked behind another item.
    Blocked,
    /// The item was closed Failed while the worker ran.
    ItemFailed,
    /// The item was closed Cancelled while the worker ran.
    ItemCancelled,
}

/// A worker's turn completes and its item's state turns that completion into
/// Blocked, Failed or Cancelled; the machine records it while the channel is
/// bound and the worker is retired. The process then stops, leaving the
/// channel revoked, and restart recovery observes the Mob's durable work of
/// the retired worker: a completed turn. The recorded classification stands:
/// the operation settles as the in-process close settles it (a blocked
/// hand-back Cancelled, a failed or cancelled item as recorded), its item
/// ends the same, and the report says it reconciled without completing.
async fn restart_recovery_settles_a_recorded_classification(
    classification: RecordedClassification,
) {
    use meerkat_runtime::live_execution::{
        LiveDelegationRecoveryPhase, LiveDelegationScheduleState as State,
        LiveDelegationWorkerTerminalKind as Terminal,
    };
    let mut fx = fixture(true).await;
    let title = "write the summary from the numbers";
    let (operation, blocker_call, recorded, settled, item_status) = match classification {
        RecordedClassification::Blocked => {
            let _first = fx.delegate("first", "collect the quarterly numbers").await;
            let second = fx.delegate("second", title).await;
            let call_one = fx.next_call().await;
            let call_two = fx.next_call().await;
            let (first_call, second_call) = if call_one.task_text.contains("quarterly") {
                (call_one, call_two)
            } else {
                (call_two, call_one)
            };
            let workgraph = fx.workgraph.clone().expect("workgraph");
            let first_item = fx.voice_item_titled("collect the quarterly numbers").await;
            let second_item = fx.voice_item_titled(title).await;
            workgraph
                .link(meerkat::LinkWorkItemsRequest {
                    realm_id: None,
                    namespace: None,
                    kind: meerkat::WorkEdgeKind::Blocks,
                    from_id: first_item.id.clone(),
                    to_id: second_item.id.clone(),
                })
                .await
                .expect("blocks edge");
            let second_item = fx.voice_item_titled(title).await;
            workgraph
                .release(meerkat::ReleaseWorkItemRequest {
                    id: second_item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: second_item.revision,
                })
                .await
                .expect("release behind the blocker");
            fx.client.release(second_call.index);
            fx.wait_for_schedule_state(&second, State::Blocked).await;
            (
                second,
                Some(first_call),
                Terminal::Blocked,
                State::Cancelled,
                meerkat::WorkStatus::Cancelled,
            )
        }
        RecordedClassification::ItemFailed | RecordedClassification::ItemCancelled => {
            let operation = fx.delegate("only", title).await;
            let call = fx.next_call().await;
            let (status, recorded, settled) = match classification {
                RecordedClassification::ItemFailed => {
                    (meerkat::WorkStatus::Failed, Terminal::Failed, State::Failed)
                }
                _ => (
                    meerkat::WorkStatus::Cancelled,
                    Terminal::Cancelled,
                    State::Cancelled,
                ),
            };
            fx.close_item_as(title, status).await;
            fx.client.release(call.index);
            fx.wait_for_schedule_state(&operation, settled).await;
            (operation, None, recorded, settled, status)
        }
    };
    let snapshot_of = |fx: &Fixture| {
        let runtime = Arc::clone(&fx.runtime);
        let session_id = fx.session_id.clone();
        let operation = operation.clone();
        async move {
            runtime
                .live_delegation_recovery_snapshots(&session_id)
                .await
                .expect("snapshots")
                .into_iter()
                .find(|snapshot| snapshot.operation_id() == &operation)
        }
    };
    // The bound realization finishes its worker's retirement.
    wait_until(WAIT, || async {
        snapshot_of(&fx)
            .await
            .is_some_and(|snapshot| snapshot.phase() == LiveDelegationRecoveryPhase::Retired)
    })
    .await;
    // The process stops: nothing sweeps the schedule, and the restart finds
    // the provider channel revoked.
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel revoked as a restart leaves it");
    let snapshot = snapshot_of(&fx)
        .await
        .expect("the recorded operation has a recovery snapshot");
    assert_eq!(snapshot.terminal(), Some(recorded), "{classification:?}");
    let disposition = fx
        .coordinator
        .reconcile_one_client_context_snapshot(
            &fx.handle,
            &snapshot,
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .await;
    assert_eq!(
        disposition,
        ExperimentalClientContextRestartDisposition::Reconciled { completed: false },
        "{classification:?}: restart recovery reconciles the recorded classification"
    );
    assert_eq!(
        fx.schedule_state(&operation).await,
        Some(settled),
        "{classification:?}: the operation settles as the close settles it"
    );
    let reconciled = snapshot_of(&fx)
        .await
        .expect("the reconciled operation keeps its snapshot");
    assert_eq!(reconciled.terminal(), Some(recorded), "{classification:?}");
    assert!(reconciled.late(), "{classification:?}");
    assert!(!reconciled.result_eligible(), "{classification:?}");
    assert_eq!(
        fx.voice_item_titled(title).await.status,
        item_status,
        "{classification:?}: its item ends as the close leaves it"
    );

    if let Some(call) = blocker_call {
        // The fork the blocked one waited on finishes; its result merges.
        fx.client.release(call.index);
    }
    fx.release_until_post_close_work_settles().await;
    fx.handle.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn restart_recovery_settles_a_recorded_blocked_hand_back_cancelled() {
    restart_recovery_settles_a_recorded_classification(RecordedClassification::Blocked).await;
}

#[tokio::test]
async fn restart_recovery_settles_a_completed_turn_whose_item_failed() {
    restart_recovery_settles_a_recorded_classification(RecordedClassification::ItemFailed).await;
}

#[tokio::test]
async fn restart_recovery_settles_a_completed_turn_whose_item_was_cancelled() {
    restart_recovery_settles_a_recorded_classification(RecordedClassification::ItemCancelled).await;
}

/// The provider marks the same continuation twice for a queued delegation:
/// it is one steer. It joins the delegation's task once, and the request
/// runs.
#[tokio::test]
async fn a_continuation_observed_twice_joins_its_start_once() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.continue_utterance("second", "continuation-q", " with three headings")
        .await;
    fx.continue_utterance("second", "continuation-q", " with three headings")
        .await;
    fx.client.release(head.index);
    let (first_settled, mut calls) = fx.settle_releasing_calls(&first).await;
    assert_eq!(first_settled, Some(State::Completed));
    let (settled, later_calls) = fx.settle_releasing_calls(&second).await;
    calls.extend(later_calls);
    assert_eq!(
        settled,
        Some(State::Completed),
        "a continuation observed twice does not retire its request"
    );
    let tail = calls
        .iter()
        .find(|call| call.task_text.contains("serial task two"))
        .expect("the queued delegation's worker ran");
    assert_eq!(
        tail.task_text.matches("with three headings").count(),
        1,
        "the continuation joins the task once: {tail:?}"
    );
    assert_eq!(
        fx.runtime
            .live_delegation_steer_delivered(&fx.session_id, "continuation-q")
            .await
            .expect("machine state"),
        Some(true)
    );
    fx.close().await;
}

/// Two continuations are held for a queued delegation; the machine authorizes
/// the first and refuses the second (its identity already steered another
/// delegation's worker). The start is retired, and the steer it had already
/// authorized is recorded as not delivered: the words never reached a worker.
#[tokio::test]
async fn a_refused_fold_records_the_steers_it_authorized_as_undelivered() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.continue_utterance("first", "continuation-shared", " with three headings")
        .await;
    assert!(
        fx.steered("continuation-shared").await,
        "the shared continuation steered the running worker"
    );
    fx.continue_utterance("second", "continuation-own", " as a table")
        .await;
    fx.continue_utterance("second", "continuation-shared", " with three headings")
        .await;
    fx.client.release(head.index);
    let (first_settled, mut calls) = fx.settle_releasing_calls(&first).await;
    assert_eq!(first_settled, Some(State::Completed));
    let (settled, later_calls) = fx.settle_releasing_calls(&second).await;
    calls.extend(later_calls);
    assert_eq!(
        settled,
        Some(State::Failed),
        "a start whose held continuation cannot join is retired"
    );
    assert!(
        calls
            .iter()
            .all(|call| !call.task_text.contains("serial task two")),
        "the retired request's worker never started: {calls:?}"
    );
    assert!(
        fx.steered("continuation-own").await,
        "the start authorized the first held continuation"
    );
    assert_eq!(
        fx.runtime
            .live_delegation_steer_delivered(&fx.session_id, "continuation-own")
            .await
            .expect("machine state"),
        Some(false),
        "the steer a retired start authorized is recorded as not delivered"
    );
    fx.close().await;
}

/// A continuation held for a queued delegation joins that delegation's start
/// under generated steer authority, and the executor then fails to start for
/// a reason other than a busy source: nothing physical started. The request
/// is retired, and the folded steer is recorded as not delivered: the words
/// never reached a worker.
#[tokio::test]
async fn an_executor_start_failure_records_its_folded_steers_as_undelivered() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.continue_utterance("second", "continuation-q", " with three headings")
        .await;
    assert!(
        !fx.steered("continuation-q").await,
        "the continuation is held for the queued delegation"
    );
    fx.coordinator
        .failed_starts_for_test
        .store(1, Ordering::Release);
    fx.client.release(head.index);
    let (first_settled, mut calls) = fx.settle_releasing_calls(&first).await;
    assert_eq!(first_settled, Some(State::Completed));
    let (settled, later_calls) = fx.settle_releasing_calls(&second).await;
    calls.extend(later_calls);
    assert_eq!(
        settled,
        Some(State::Failed),
        "a start whose executor did not start is retired"
    );
    assert_eq!(
        fx.coordinator
            .failed_starts_for_test
            .load(Ordering::Acquire),
        0,
        "the queued delegation's start met the executor failure"
    );
    assert!(
        calls
            .iter()
            .all(|call| !call.task_text.contains("serial task two")),
        "the retired request's worker never started: {calls:?}"
    );
    assert!(
        fx.steered("continuation-q").await,
        "the start folded the held continuation under steer authority"
    );
    assert_eq!(
        fx.runtime
            .live_delegation_steer_delivered(&fx.session_id, "continuation-q")
            .await
            .expect("machine state"),
        Some(false),
        "the steer folded into a start whose executor did not start is recorded as not delivered"
    );
    fx.close().await;
}

/// Stand down the mob state and return what it reported unsettled among the
/// live delegation work a start or the schedule pump holds.
async fn delegation_start_holds_left(fx: &Fixture) -> Vec<String> {
    fx.coordinator
        .mobs
        .state_tasks
        .stand_down(std::time::Instant::now() + WAIT)
        .await
        .into_iter()
        .filter(|unsettled| {
            unsettled.starts_with("live delegation worker")
                || unsettled.starts_with("live delegation schedule pump")
        })
        .collect()
}

/// A held continuation the machine refuses fails its delegation's start, and
/// the machine then refuses the report that the start did not start (a
/// mechanical fault before it is offered again). That refusal cannot change:
/// the report is not retried, the start is retired as a refused fold retires
/// it, the schedule moves on to the next request, and nothing is left
/// holding the mob state's stand-down.
#[tokio::test]
async fn a_refused_start_report_after_a_refused_fold_retires_the_start() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let third = fx.delegate("third", "serial task three").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.continue_utterance("first", "continuation-shared", " with three headings")
        .await;
    assert!(fx.steered("continuation-shared").await);
    fx.continue_utterance("second", "continuation-shared", " with three headings")
        .await;
    let faults = Arc::clone(&fx.coordinator.start_report_faults_for_test);
    faults.transient.store(1, Ordering::Release);
    faults.refused.store(true, Ordering::Release);
    fx.client.release(head.index);
    let (first_settled, mut calls) = fx.settle_releasing_calls(&first).await;
    assert_eq!(first_settled, Some(State::Completed));
    let (third_settled, later_calls) = fx.settle_releasing_calls(&third).await;
    calls.extend(later_calls);
    assert_eq!(
        third_settled,
        Some(State::Completed),
        "the schedule moves on past the retired start"
    );
    assert_eq!(
        faults.reports.load(Ordering::Acquire),
        2,
        "a mechanical fault is offered again; the refusal ends the report"
    );
    assert!(
        calls
            .iter()
            .all(|call| !call.task_text.contains("serial task two")),
        "the retired request never ran: {calls:?}"
    );
    assert!(
        !fx.coordinator
            .schedules
            .lock()
            .await
            .values()
            .any(|schedule| schedule.pending.contains_key(&second)),
        "the retired request left the schedule"
    );
    // The machine refused the report, so it never held the start Failed and
    // authorizes no Failed narration for it (it refuses a narration that does
    // not match the item's state); the retirement's own tasks still end.
    let left = delegation_start_holds_left(&fx).await;
    assert!(left.is_empty(), "{left:?}");
    fx.unbind_and_shut_down().await;
}

/// A delegation's start meets a busy source at the fork cut, and the machine
/// refuses the report that the start did not start (a mechanical fault before
/// it is offered again). That refusal cannot change: the report is not
/// retried and the request is not requeued; the start is retired, the
/// schedule moves on to the next request, and nothing is left holding the mob
/// state's stand-down.
#[tokio::test]
async fn a_refused_start_report_after_a_busy_source_retires_the_start() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(false).await;
    let faults = Arc::clone(&fx.coordinator.start_report_faults_for_test);
    faults.transient.store(1, Ordering::Release);
    faults.refused.store(true, Ordering::Release);
    fx.coordinator
        .source_busy_starts_for_test
        .store(1, Ordering::Release);
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let (settled, calls) = fx.settle_releasing_calls(&second).await;
    assert_eq!(
        settled,
        Some(State::Completed),
        "the schedule moves on past the retired start"
    );
    assert_eq!(
        faults.reports.load(Ordering::Acquire),
        2,
        "a mechanical fault is offered again; the refusal ends the report"
    );
    assert!(
        calls
            .iter()
            .all(|call| !call.task_text.contains("serial task one")),
        "the retired request never ran: {calls:?}"
    );
    assert!(
        !fx.coordinator
            .schedules
            .lock()
            .await
            .values()
            .any(|schedule| schedule.pending.contains_key(&first)),
        "the retired request left the schedule"
    );
    // The machine refused the report, so it never held the start Failed and
    // authorizes no Failed narration for it (it refuses a narration that does
    // not match the item's state); the retirement's own tasks still end.
    let left = delegation_start_holds_left(&fx).await;
    assert!(left.is_empty(), "{left:?}");
    fx.unbind_and_shut_down().await;
}

impl Fixture {
    /// The coordinator's custody of this channel as a running channel loop
    /// leaves it, without the loop: the lifecycle seam accepts observations.
    async fn run_bound_channel_custody(&self) {
        reserve_bound_channel(&self.coordinator.bound_channels, self.binding.clone())
            .await
            .expect("channel custody reserved");
        begin_bound_channel_run(&self.coordinator.bound_channels, &self.binding)
            .await
            .expect("channel custody running");
    }

    /// A provider user turn started through the lifecycle seam: the turn
    /// and the delegation the provider will join to it.
    async fn seam_turn_started(
        &self,
        key: &str,
    ) -> (LiveSidebandTurnRef, LiveSidebandDelegationRef) {
        self.try_seam_turn_started(key)
            .await
            .expect("user turn starts through the seam")
    }

    /// [`Self::seam_turn_started`], returning the seam's refusal instead of
    /// failing the test on it.
    async fn try_seam_turn_started(
        &self,
        key: &str,
    ) -> Result<
        (LiveSidebandTurnRef, LiveSidebandDelegationRef),
        ExperimentalLiveLifecycleObservationError,
    > {
        let turn = LiveSidebandTurnRef::__from_provider_observation(
            self.binding.channel_id(),
            format!("{key}-turn"),
            format!("{key}-provider-turn"),
        )
        .expect("turn");
        let delegation = LiveSidebandDelegationRef::__from_provider_observation(
            format!("{key}-delegation"),
            format!("{key}-provider-delegation"),
        )
        .expect("delegation");
        self.coordinator
            .observe_provider_lifecycle(&LiveSidebandObservation::new(
                self.provider_binding.clone(),
                LiveSidebandObservationKind::TurnStarted {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                },
            ))
            .await?;
        Ok((turn, delegation))
    }

    /// A provider user turn finished through the lifecycle seam with its
    /// final transcript, as a speaker change finishes it.
    async fn seam_turn_finished(
        &self,
        turn: &LiveSidebandTurnRef,
        transcript: &str,
    ) -> Result<(), ExperimentalLiveLifecycleObservationError> {
        self.coordinator
            .observe_provider_lifecycle(&LiveSidebandObservation::new(
                self.provider_binding.clone(),
                LiveSidebandObservationKind::TurnFinished {
                    turn: turn.clone(),
                    role: meerkat_live::LiveSidebandTurnRole::User,
                    transcript: transcript.to_string(),
                },
            ))
            .await
    }

    /// The model's turn started. The machine admits it for the host that
    /// owns the assistant-turn correlation, which passes it to this seam only
    /// afterwards; the refusal returned is the machine's own.
    async fn assistant_turn_started(&self, key: &str) -> Result<(), String> {
        let observation = self.machine_assistant_turn_started(key).await?;
        self.coordinator
            .observe_provider_lifecycle(&observation)
            .await
            .map_err(|error| error.to_string())
    }

    /// The machine's half of [`Self::assistant_turn_started`]: the model's
    /// turn start as the machine admits or refuses it, without the seam. It
    /// returns the observation the machine admitted.
    async fn machine_assistant_turn_started(
        &self,
        key: &str,
    ) -> Result<LiveSidebandObservation, String> {
        let turn = LiveSidebandTurnRef::__from_provider_observation(
            self.binding.channel_id(),
            format!("{key}-turn"),
            format!("{key}-provider-turn"),
        )
        .expect("turn");
        let observation = LiveSidebandObservation::new(
            self.provider_binding.clone(),
            LiveSidebandObservationKind::TurnStarted {
                turn,
                role: meerkat_live::LiveSidebandTurnRole::Assistant,
            },
        );
        self.runtime
            .observe_live_assistant_turn_started(&observation)
            .await
            .map_err(|error| error.to_string())?;
        Ok(observation)
    }

    /// The provider's joined delegation for `turn`, on its own task through
    /// the lifecycle seam.
    fn spawn_seam_delegation(
        &self,
        turn: LiveSidebandTurnRef,
        delegation: LiveSidebandDelegationRef,
        request: &str,
    ) -> tokio::task::JoinHandle<Result<(), ExperimentalLiveLifecycleObservationError>> {
        let coordinator = Arc::clone(&self.coordinator);
        let observation = LiveSidebandObservation::new(
            self.provider_binding.clone(),
            LiveSidebandObservationKind::DelegationRequested {
                turn,
                delegation,
                final_transcript: request.to_string(),
                request_transcript: request.to_string(),
                assistant_context: String::new(),
                represented_user_rows: Vec::new(),
            },
        );
        tokio::spawn(async move { coordinator.observe_provider_lifecycle(&observation).await })
    }

    /// A retirement of the channel's coordinator custody: the loop's run is
    /// cancelled and ends with its own sweep, then the deactivation sweeps
    /// again. The machine's channel stays bound.
    async fn retire_bound_channel_custody(&self) {
        let coordinator = Arc::clone(&self.coordinator);
        let binding = self.binding.clone();
        let deactivation =
            tokio::spawn(async move { coordinator.deactivate_bound_channel(&binding).await });
        let key = (self.session_id.clone(), self.binding.channel_id().clone());
        wait_until(WAIT, || async {
            self.coordinator
                .bound_channels
                .lock()
                .await
                .get(&key)
                .is_some_and(|custody| custody.phase == BoundChannelPhase::StopRequested)
        })
        .await;
        self.coordinator
            .cancel_channel_binding(&self.provider_binding)
            .await;
        finish_bound_channel_run(&self.coordinator.bound_channels, &self.binding).await;
        deactivation
            .await
            .expect("deactivation task")
            .expect("custody released");
    }

    /// Unbind the channel in the machine, as a live channel's close does, then
    /// shut the mob down: a session that still owns a live channel is not
    /// unregistered without a live cleanup host.
    async fn unbind_and_shut_down(&self) {
        self.runtime
            .abandon_live_open_admission(&self.session_id, self.binding.channel_id())
            .await
            .expect("close fixture channel");
        self.handle.shutdown().await.expect("shutdown");
    }

    /// Whether completed-turn custody of this channel is left behind.
    async fn completed_turn_custody_left(&self) -> bool {
        self.coordinator
            .completed_delegation_turns
            .lock()
            .await
            .keys()
            .any(|(session_id, channel_id, _)| {
                session_id == &self.session_id && channel_id == self.binding.channel_id()
            })
    }
}

/// The provider's joined delegation reaches the lifecycle seam as a
/// retirement closes the channel: the seam found the channel running and read
/// its started turn, then the close's sweeps ran to completion before it
/// admitted the delegation. The machine refuses that admission, so no
/// operation is admitted that no channel loop can claim and no sweep settles.
#[tokio::test]
async fn a_delegation_reaching_the_seam_after_the_close_sweeps_is_refused_admission() {
    let fx = fixture(true).await;
    fx.run_bound_channel_custody().await;
    let (turn, delegation) = fx.seam_turn_started("late").await;
    let (entered_tx, entered) = oneshot::channel();
    let (resume, resume_rx) = oneshot::channel();
    *fx.coordinator
        .delegation_admission_gate_for_test
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered_tx, resume_rx));
    let seam = fx.spawn_seam_delegation(turn, delegation, "write a haiku about tides");
    tokio::time::timeout(WAIT, entered)
        .await
        .expect("the seam reaches its admission")
        .expect("admission gate");
    fx.retire_bound_channel_custody().await;
    let _ = resume.send(());
    let admitted = seam.await.expect("seam task");
    assert!(
        !fx.completed_turn_custody_left().await,
        "no admitted delegation is left without a loop or a sweep after the close"
    );
    assert!(
        admitted.is_err(),
        "the closed channel's delegation intake refused the admission"
    );
    // The machine refused the admission, and the refusal still ended the
    // user turn the delegation was joined to: the machine, whose channel is
    // still bound, admits the model's next turn. Left open, that user turn
    // stayed the channel's active turn and every later turn was refused.
    fx.machine_assistant_turn_started("after-refusal")
        .await
        .expect("the machine admits the model's next turn after the refused admission");
    fx.unbind_and_shut_down().await;
}

/// The lifecycle seam admitted the delegation while the channel was open, but
/// recorded its custody only after the close's sweeps ran: no channel loop
/// can claim it and no sweep will settle it. The seam settles it: the machine
/// cancels it, as the close cancels an admitted delegation no loop claimed,
/// and no custody is left behind.
#[tokio::test]
async fn a_delegation_whose_custody_lands_after_the_close_sweeps_is_cancelled() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let fx = fixture(true).await;
    fx.run_bound_channel_custody().await;
    let (turn, delegation) = fx.seam_turn_started("late").await;
    let (entered_tx, entered) = oneshot::channel();
    let (resume, resume_rx) = oneshot::channel();
    *fx.coordinator
        .delegation_custody_gate_for_test
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered_tx, resume_rx));
    let seam = fx.spawn_seam_delegation(turn, delegation, "write a haiku about tides");
    let operation = tokio::time::timeout(WAIT, entered)
        .await
        .expect("the seam admitted the delegation")
        .expect("custody gate");
    assert_eq!(
        fx.schedule_state(&operation).await,
        Some(State::Created),
        "the machine admitted the delegation while the channel was open"
    );
    fx.retire_bound_channel_custody().await;
    let _ = resume.send(());
    let _ = seam.await.expect("seam task");
    assert!(
        !fx.completed_turn_custody_left().await,
        "no admitted delegation is left without a loop or a sweep after the close"
    );
    assert_eq!(
        fx.schedule_state(&operation).await,
        Some(State::Cancelled),
        "the admission whose custody landed after the close is settled cancelled"
    );
    fx.unbind_and_shut_down().await;
}

/// The provider can join a client delegation to a user turn that holds no
/// words. That delegation is refused: it carries no request a worker could
/// act on. The provider's user turn still ended with it, so the refusal ends
/// that turn too: the model's next turn and the user's next turns are
/// admitted, and a later delegation on the channel runs. Left open, the
/// wordless turn stayed the channel's active user turn, and the machine
/// refused every later turn of the call until the channel closed.
#[tokio::test]
async fn a_refused_delegation_still_ends_the_user_turn_it_was_joined_to() {
    let mut fx = fixture(true).await;
    fx.run_bound_channel_custody().await;

    // An ordinary user turn, which the model answers itself.
    let (spoken, _) = fx.seam_turn_started("spoken").await;
    fx.seam_turn_finished(&spoken, "make it Thursday instead")
        .await
        .expect("the spoken user turn finishes");
    fx.assistant_turn_started("native-answer")
        .await
        .expect("the model's own answer starts");

    // A user turn without words, and the delegation the provider joins to
    // it: the words the delegation means are in the turn that finished.
    let (wordless, stray) = fx.seam_turn_started("wordless").await;
    let refused = fx
        .coordinator
        .observe_provider_lifecycle(&LiveSidebandObservation::new(
            fx.provider_binding.clone(),
            LiveSidebandObservationKind::DelegationRequested {
                turn: wordless,
                delegation: stray,
                final_transcript: " ".to_string(),
                request_transcript: "make it Thursday instead".to_string(),
                assistant_context: String::new(),
                represented_user_rows: Vec::new(),
            },
        ))
        .await;
    assert!(
        matches!(
            refused,
            Err(ExperimentalLiveLifecycleObservationError::Refused(_))
        ),
        "a delegation without a request is refused and the channel keeps its custody: {refused:?}"
    );
    assert!(
        !fx.completed_turn_custody_left().await,
        "nothing is admitted for the refused delegation"
    );

    // The refused delegation ended the wordless turn: the call goes on.
    fx.assistant_turn_started("after-refusal")
        .await
        .expect("the model's next turn is admitted after the refused delegation");
    let (next, _) = fx
        .try_seam_turn_started("next")
        .await
        .expect("the user's next turn starts after the refused delegation");
    fx.seam_turn_finished(&next, "actually make it Friday")
        .await
        .expect("the user's next turn finishes after the refused delegation");
    fx.assistant_turn_started("friday-answer")
        .await
        .expect("the model answers the user's next turn");
    assert!(
        fx.coordinator.active_user_turns.lock().await.is_empty(),
        "no user turn is left open on the channel"
    );

    // A later delegation on the same channel is admitted and runs.
    let request = "move the kickoff to Friday afternoon";
    let (turn, delegation) = fx
        .try_seam_turn_started("edit")
        .await
        .expect("the delegating user turn starts");
    fx.coordinator
        .observe_provider_lifecycle(&LiveSidebandObservation::new(
            fx.provider_binding.clone(),
            LiveSidebandObservationKind::DelegationRequested {
                turn: turn.clone(),
                delegation: delegation.clone(),
                final_transcript: request.to_string(),
                request_transcript: request.to_string(),
                assistant_context: String::new(),
                represented_user_rows: Vec::new(),
            },
        ))
        .await
        .expect("a later delegation is admitted");
    let operation = fx
        .coordinator
        .completed_delegation_turns
        .lock()
        .await
        .get(&(
            fx.session_id.clone(),
            fx.binding.channel_id().clone(),
            turn.adapter_key().to_string(),
        ))
        .expect("the later delegation holds completed-turn custody")
        .operation
        .operation_id()
        .clone();
    let control: Arc<dyn ExperimentalGptLiveControlPlane> =
        Arc::clone(&fx.control) as Arc<dyn ExperimentalGptLiveControlPlane>;
    fx.coordinator
        .start_client_context_delegation(
            &fx.provider_binding,
            control,
            turn,
            delegation,
            request.to_string(),
            Vec::new(),
            LiveDelegationExecutorInput {
                request_transcript: request.to_string(),
                assistant_context: String::new(),
            },
        )
        .await
        .expect("the later delegation is scheduled");
    let call = fx.next_call().await;
    assert!(
        call.task_text.contains(request),
        "the worker acts on the later request: {call:?}"
    );
    fx.client.release(call.index);
    fx.wait_for_completed(std::slice::from_ref(&operation))
        .await;
    fx.wait_for_retired(1).await;
    fx.assert_nothing_cancelled();
    wait_until(WAIT, || async {
        fx.coordinator.retained.lock().await.is_empty()
            && fx.coordinator.result_delivery_tasks.lock().await.is_empty()
    })
    .await;
    fx.retire_bound_channel_custody().await;
    fx.unbind_and_shut_down().await;
}

#[tokio::test]
async fn without_a_workgraph_store_delegations_run_strictly_serially_and_never_supersede() {
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    assert!(head.user_text.contains("serial task one"));
    fx.expect_no_call().await;
    assert_eq!(
        fx.schedule_state(&second).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Created)
    );
    fx.assert_nothing_cancelled();

    fx.client.release(0);
    let tail = fx.next_call().await;
    assert_eq!(tail.index, 1);
    assert!(tail.user_text.contains("serial task two"));
    fx.client.release(1);
    fx.wait_for_completed(&[first.clone(), second.clone()])
        .await;
    fx.wait_for_retired(2).await;
    fx.assert_nothing_cancelled();
    let narrations = fx.narrations().await;
    assert_eq!(
        kinds(&narrations)
            .into_iter()
            .filter(|kind| *kind == LiveDelegationNarrationKind::Queued)
            .count(),
        1,
        "{narrations:?}"
    );
    fx.close().await;
}

/// The late window: the worker is on its final model call when the rest of
/// the user's sentence arrives. The steer is authorized, but the run ends
/// without another model boundary, so it is NotDelivered: no follow-up turn
/// runs (no extra row, no orphan reply). It is still reconciled against its
/// canonical commit; a differing commit is recorded on the delegation.
#[tokio::test]
async fn a_continuation_that_misses_the_workers_last_model_call_is_not_delivered() {
    let mut fx = fixture(false).await;
    let split = fx
        .delegate("split", "write a note of at least two hundred words")
        .await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);

    fx.commit_continuation("continuation-1", "something else entirely")
        .await;
    // The steer returns once authorized while the worker is still parked on
    // its model call: the channel's observation loop never waits for a
    // worker's next boundary (a running tool call can hold one for as long
    // as the tool runs), so later delegation requests are never held back.
    // The clock is paused around the steer: a steer that waited for the
    // boundary would leave the runtime idle, the paused clock would advance
    // straight to the deadline, and the test fails at once (a deadlock
    // detector, not a wall-clock margin). The worker's turn runs on this
    // runtime too (a member's actor lives on the runtime that provisions
    // it), so it shares the paused clock; its held model call's
    // stream-inactivity window (a minute at least) is longer than `WAIT`, so
    // the paused clock still reaches the steer's deadline first.
    tokio::time::pause();
    let steered = tokio::time::timeout(
        WAIT,
        fx.coordinator.steer_continuation(PendingContinuation {
            provider_binding: fx.provider_binding.clone(),
            delegation: LiveSidebandDelegationRef::__from_provider_observation(
                "split-delegation".to_string(),
                "split-provider-delegation".to_string(),
            )
            .expect("delegation"),
            continuation_id: "continuation-1".to_string(),
            transcript: " into a file called notes dot md".to_string(),
        }),
    )
    .await;
    tokio::time::resume();
    steered.expect("the steer returns without waiting for the worker's model boundary");
    assert!(fx.steered("continuation-1").await);
    // The model returns final text: the run ends with no further boundary,
    // so the delivery resolves as a missed run and the machine records it.
    fx.client.release(0);
    wait_until(WAIT, || async {
        fx.runtime
            .live_delegation_steer_delivered(&fx.session_id, "continuation-1")
            .await
            .expect("machine state")
            .is_some()
    })
    .await;
    assert_eq!(
        fx.runtime
            .live_delegation_steer_delivered(&fx.session_id, "continuation-1")
            .await
            .expect("machine state"),
        Some(false)
    );
    fx.expect_no_call().await;
    wait_until(WAIT, || async {
        fx.unconfirmed_continuations(&split).await == Some(1)
            || fx.unconfirmed_continuations(&split).await.is_none()
    })
    .await;
    fx.close().await;
}

/// The rest of the user's sentence reaches a running worker after its tool
/// round: it lands at the worker's next model call, and the worker completes
/// and releases its result. By then the round's commits wrote the run's
/// provisional tail, and the steer's boundary receipt is a mid-run receipt of
/// that run. Live gate run 40073579938 (release/0.9.5): the store refused that
/// receipt beside the tail, the worker's runtime went repair-blocked, and the
/// delegation ended Failed with its result never delivered.
#[tokio::test]
async fn a_continuation_after_the_workers_tool_round_lands_and_the_worker_completes() {
    let mut fx = fixture(true).await;
    // The worker's first model call asks for a tool, so its round commits
    // run before the next model call; that call ends the turn.
    fx.client.answer_with_tool_call(0, "count_workspace_files");
    let quick = fx
        .delegate("quick", "how many files are in your working directory")
        .await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);

    fx.commit_continuation("continuation-1", " and answer in one sentence")
        .await;
    fx.continue_utterance("quick", "continuation-1", " and answer in one sentence")
        .await;
    assert!(fx.steered("continuation-1").await);
    fx.client.release(0);
    let next = fx.next_call().await;
    fx.client.release(next.index);
    wait_until(WAIT, || async {
        matches!(
            fx.schedule_state(&quick).await,
            Some(
                meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed
                    | meerkat_runtime::live_execution::LiveDelegationScheduleState::Failed
            )
        )
    })
    .await;
    assert_eq!(
        fx.schedule_state(&quick).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed),
        "a steer into the running worker must not fail it"
    );
    assert!(
        next.task_text.contains("answer in one sentence"),
        "the continuation reached the worker's next model call: {next:?}"
    );
    assert_eq!(
        fx.runtime
            .live_delegation_steer_delivered(&fx.session_id, "continuation-1")
            .await
            .expect("machine state"),
        Some(true)
    );
    wait_until(WAIT, || async {
        fx.announced_releases()
            .await
            .iter()
            .any(|(key, _)| key == "quick-delegation")
    })
    .await;
    fx.assert_nothing_cancelled();
    fx.close().await;
}

/// A continuation for a delegation still waiting for its worker joins that
/// worker's task at start under steer authority (recorded delivered); one for
/// a delegation with no live worker stays an ordinary turn.
#[tokio::test]
async fn a_continuation_for_a_queued_worker_joins_its_task_and_is_dropped_without_one() {
    let mut fx = fixture(false).await;
    let first = fx.delegate("first", "serial task one").await;
    let second = fx.delegate("second", "serial task two").await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);

    fx.continue_utterance("second", "continuation-q", " with three headings")
        .await;
    assert!(
        !fx.steered("continuation-q").await,
        "no worker accepts input before it starts"
    );
    fx.continue_utterance("nobody", "continuation-x", " stray words")
        .await;
    assert!(!fx.steered("continuation-x").await);

    fx.client.release(0);
    let tail = fx.next_call().await;
    assert!(tail.user_text.contains("serial task two"), "{tail:?}");
    assert!(
        tail.task_text.contains("with three headings"),
        "the held continuation joined the worker's task: {tail:?}"
    );
    assert!(fx.steered("continuation-q").await);
    assert_eq!(
        fx.runtime
            .live_delegation_steer_delivered(&fx.session_id, "continuation-q")
            .await
            .expect("machine state"),
        Some(true)
    );
    fx.client.release(tail.index);
    fx.wait_for_completed(&[first, second]).await;
    fx.close().await;
}

/// A worker that closes its own item as failed (the briefing's "cannot be
/// done" path) ends Failed: the failure is spoken, nothing is released as a
/// result, and the item stays Failed.
#[tokio::test]
async fn failed_worker_is_narrated_as_failed_and_releases_no_result() {
    let mut fx = fixture(true).await;
    let operation = fx.delegate("doomed", "book a table on the moon").await;
    let call = fx.next_call().await;
    assert!(call.user_text.contains("book a table on the moon"));
    fx.close_item_as("book a table on the moon", meerkat::WorkStatus::Failed)
        .await;
    fx.client.release(call.index);
    wait_until(WAIT, || async {
        fx.schedule_state(&operation).await
            == Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Failed)
    })
    .await;
    wait_until(WAIT, || async {
        fx.narrations()
            .await
            .iter()
            .any(|(kind, _)| *kind == LiveDelegationNarrationKind::Failed)
    })
    .await;
    let narrations = fx.narrations().await;
    assert_eq!(
        kinds(&narrations),
        vec![
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Failed,
        ],
        "{narrations:?}"
    );
    assert_eq!(
        narrations[1].1,
        "Voice request \"book a table on the moon\" could not be completed."
    );
    assert!(fx.control.releases.lock().await.is_empty());
    fx.wait_for_retired(1).await;
    assert_eq!(
        fx.voice_item_titled("book a table on the moon")
            .await
            .status,
        meerkat::WorkStatus::Failed
    );
    fx.assert_nothing_cancelled();
    fx.close().await;
}

/// A worker can end its turn without an answer: the agent loop accepts an
/// empty last reply once a tool call of the run succeeded. When the worker
/// also left its work item open, nothing says the work was done, and the
/// delegation has no result to release: it ends Failed and the voice is told
/// that the request ended without an answer and may have acted before it
/// ended, which is true whether or not it did. Dropped without a word, the
/// user heard the request acknowledged and then nothing.
#[tokio::test]
async fn a_worker_that_ends_without_an_answer_is_narrated_as_failed() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(true).await;
    // The worker's first model call asks for a tool the worker holds, which
    // succeeds; its second ends the turn without any text.
    fx.client.answer_with_tool_call(0, "workgraph_list");
    fx.client.answer_without_text(1);
    let request = "print your working directory";
    let operation = fx.delegate("silent", request).await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.client.release(0);
    let tail = fx.next_call().await;
    assert_eq!(tail.index, 1);
    fx.client.release(1);

    // The worker's turn has ended and the delegation is settled.
    fx.wait_for_retired(1).await;
    wait_until(WAIT, || async {
        fx.coordinator.retained.lock().await.is_empty()
    })
    .await;
    let narrations = fx.narrations().await;
    assert_eq!(
        kinds(&narrations),
        vec![
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Failed,
        ],
        "the voice is told how the request ended: {narrations:?}"
    );
    assert_eq!(
        narrations[1].1,
        format!(
            "Voice request \"{request}\" ended without an answer; it may have acted before it ended."
        ),
        "the sentence does not say the request could not be completed: the worker may have acted"
    );
    assert!(
        fx.control.releases.lock().await.is_empty(),
        "a worker without an answer releases no result"
    );
    assert_eq!(
        fx.schedule_state(&operation).await,
        Some(State::Failed),
        "no result is held as eligible for a release that cannot happen"
    );
    wait_until(WAIT, || async {
        fx.voice_item_titled(request).await.status == meerkat::WorkStatus::Failed
    })
    .await;
    fx.assert_nothing_cancelled();
    fx.close().await;
}

/// A worker that closed its own work item as completed and then ended its
/// turn without an answer did the work. Its delegation stays completed, and
/// one host sentence stands in for the missing answer: it is released as the
/// result behind the usual finished sentence, so the voice does not say that
/// finished work could not be done. A request that waited on it restarts
/// with that result and is not told its dependency ended without one.
#[tokio::test]
async fn a_worker_that_completed_its_item_without_an_answer_releases_a_host_sentence() {
    use meerkat_runtime::live_execution::LiveDelegationScheduleState as State;
    let mut fx = fixture(true).await;
    let first_request = "collect the quarterly numbers";
    let second_request = "write the summary from the numbers";
    let sentence = format!(
        "Voice request \"{first_request}\" was completed; the worker gave no further answer."
    );
    let first = fx.delegate("first", first_request).await;
    let second = fx.delegate("second", second_request).await;
    let first_call = fx.next_call().await;
    let second_call = fx.next_call().await;
    let first_call_index = if first_call.task_text.contains("quarterly") {
        first_call.index
    } else {
        second_call.index
    };
    let second_call_index = 1 - first_call_index;

    // The second worker declares its dependency on the first request the way
    // its briefing says, and hands back.
    let workgraph = fx.workgraph.clone().expect("workgraph");
    let first_item = fx.voice_item_titled(first_request).await;
    let second_item = fx.voice_item_titled(second_request).await;
    workgraph
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: first_item.id.clone(),
            to_id: second_item.id.clone(),
        })
        .await
        .expect("blocks edge");
    let second_item = fx.voice_item_titled(second_request).await;
    workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: second_item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: second_item.revision,
        })
        .await
        .expect("release behind the blocker");
    fx.client.release(second_call_index);
    fx.wait_for_schedule_state(&second, State::Blocked).await;
    // The hand-back is settled before the first worker closes its item: a
    // schedule pass that ran after that close and before the first worker's
    // terminal would restart the waiting request without the result.
    fx.wait_for_settled_hand_back(&second).await;

    // The first worker makes a tool call that succeeds, closes its own item
    // as completed, and ends its turn without any text.
    fx.client
        .answer_with_tool_call(first_call_index, "workgraph_list");
    fx.client.release(first_call_index);
    let last = fx.next_call().await;
    assert_eq!(last.index, 2, "{last:?}");
    fx.client.answer_without_text(2);
    fx.close_item_as(first_request, meerkat::WorkStatus::Completed)
        .await;
    fx.client.release(2);

    // The request that waited restarts with the host sentence as the result
    // of its dependency.
    let restarted = fx.next_call().await;
    assert_eq!(restarted.index, 3, "{restarted:?}");
    assert!(
        restarted
            .user_text
            .contains("Results of the voice requests this one waited for"),
        "the waiting request is given its dependency's result: {}",
        restarted.user_text
    );
    assert!(
        restarted.user_text.contains(&sentence),
        "{}",
        restarted.user_text
    );
    assert!(
        !restarted.user_text.contains("ended without a result"),
        "a completed dependency is not reported as ended without a result: {}",
        restarted.user_text
    );
    fx.client.release(3);
    fx.wait_for_completed(&[first.clone(), second.clone()])
        .await;

    // The voice gets the finished sentence and, as the result, the host
    // sentence; nothing says the request could not be completed.
    wait_until(WAIT, || async {
        fx.control
            .releases
            .lock()
            .await
            .iter()
            .any(|(key, _)| key == "first-delegation")
    })
    .await;
    let releases = fx.control.releases.lock().await.clone();
    assert!(
        releases
            .iter()
            .any(|(key, text)| key == "first-delegation" && text == &sentence),
        "{releases:?}"
    );
    let first_narrations = fx
        .narrations()
        .await
        .into_iter()
        .filter(|(_, text)| text.contains(first_request) && !text.contains(second_request))
        .collect::<Vec<_>>();
    assert_eq!(
        kinds(&first_narrations),
        vec![
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Completed,
        ],
        "{first_narrations:?}"
    );
    assert_eq!(
        fx.voice_item_titled(first_request).await.status,
        meerkat::WorkStatus::Completed
    );
    fx.assert_nothing_cancelled();
    fx.close().await;
}

/// The host sentence that stands in for a missing answer is the request's
/// result after the voice channel closed too: a worker that closed its own
/// item as completed and ended without an answer once the call was over
/// merges that sentence into the source member, as any result that finished
/// after the call does. Nothing reaches the closed provider channel.
#[tokio::test]
async fn a_host_sentence_merges_into_the_source_after_the_channel_closed() {
    let mut fx = fixture(true).await;
    let request = "collect the quarterly numbers";
    let sentence =
        format!("Voice request \"{request}\" was completed; the worker gave no further answer.");
    // The worker's first model call asks for a tool the worker holds, which
    // succeeds; its second ends the turn without any text.
    fx.client.answer_with_tool_call(0, "workgraph_list");
    fx.client.answer_without_text(1);
    let operation = fx.delegate("silent", request).await;
    let head = fx.next_call().await;
    assert_eq!(head.index, 0);
    fx.client.release(0);
    let tail = fx.next_call().await;
    assert_eq!(tail.index, 1);

    // The channel closes while the worker still runs.
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");

    // The worker closes its own item as completed and ends without text.
    fx.close_item_as(request, meerkat::WorkStatus::Completed)
        .await;
    fx.client.release(1);

    // The source member is given the host sentence as the request's result.
    let merge = fx.next_call().await;
    assert!(
        merge
            .task_text
            .contains("finished after the voice call ended"),
        "{}",
        merge.task_text
    );
    assert!(merge.task_text.contains(&sentence), "{}", merge.task_text);
    fx.client.release(merge.index);
    fx.wait_for_retired(1).await;
    let snapshots = fx
        .runtime
        .live_delegation_recovery_snapshots(&fx.session_id)
        .await
        .expect("snapshots");
    assert!(
        snapshots.iter().any(|snapshot| {
            snapshot.operation_id() == &operation
                && snapshot.terminal() == Some(LiveDelegationWorkerTerminalKind::Completed)
                && snapshot.late()
        }),
        "the request stays completed, recorded late as any terminal after the close"
    );
    assert!(
        fx.control.releases.lock().await.is_empty(),
        "nothing reaches the closed provider channel"
    );
    assert_eq!(
        fx.voice_item_titled(request).await.status,
        meerkat::WorkStatus::Completed
    );
    fx.assert_nothing_cancelled();
    fx.handle.shutdown().await.expect("shutdown");
}

/// A blocked item whose dependency ends without completing never becomes
/// ready in the WorkGraph (only a Completed blocker satisfies an edge). The
/// scheduler replaces the item and restarts the same operation with a
/// preface naming what did not finish, instead of leaving it waiting until
/// the channel closes.
#[tokio::test]
async fn blocked_worker_restarts_with_a_preface_when_its_blocker_fails() {
    let mut fx = fixture(true).await;
    let first = fx.delegate("first", "collect the quarterly numbers").await;
    let second = fx
        .delegate("second", "write the summary from the numbers")
        .await;
    let first_call = fx.next_call().await;
    let second_call = fx.next_call().await;
    let first_call_index = if first_call.task_text.contains("quarterly") {
        first_call.index
    } else {
        second_call.index
    };
    let second_call_index = 1 - first_call_index;

    let workgraph = fx.workgraph.clone().expect("workgraph");
    let first_item = fx.voice_item_titled("collect the quarterly numbers").await;
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .link(meerkat::LinkWorkItemsRequest {
            realm_id: None,
            namespace: None,
            kind: meerkat::WorkEdgeKind::Blocks,
            from_id: first_item.id.clone(),
            to_id: second_item.id.clone(),
        })
        .await
        .expect("blocks edge");
    let second_item = fx
        .voice_item_titled("write the summary from the numbers")
        .await;
    workgraph
        .release(meerkat::ReleaseWorkItemRequest {
            id: second_item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: second_item.revision,
        })
        .await
        .expect("release behind the blocker");
    fx.client.release(second_call_index);
    fx.wait_for_schedule_state(
        &second,
        meerkat_runtime::live_execution::LiveDelegationScheduleState::Blocked,
    )
    .await;
    fx.expect_no_call().await;

    // The dependency fails instead of completing.
    fx.close_item_as("collect the quarterly numbers", meerkat::WorkStatus::Failed)
        .await;
    fx.client.release(first_call_index);
    let restarted = fx.next_call().await;
    assert_eq!(restarted.index, 2);
    assert!(
        restarted
            .user_text
            .contains("ended without a result (failed or cancelled)"),
        "{}",
        restarted.user_text
    );
    assert!(
        restarted
            .user_text
            .contains("\"collect the quarterly numbers\""),
        "{}",
        restarted.user_text
    );
    assert!(
        restarted
            .user_text
            .contains("write the summary from the numbers")
    );
    assert_eq!(
        fx.schedule_state(&second).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Running)
    );
    fx.client.release(2);
    fx.wait_for_completed(std::slice::from_ref(&second)).await;
    wait_until(WAIT, || async {
        fx.schedule_state(&first).await
            == Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Failed)
    })
    .await;
    fx.assert_nothing_cancelled();

    // The original blocked item was replaced: it closed Cancelled with the
    // failed blocker as evidence, and the replacement completed.
    wait_until(WAIT, || async {
        fx.voice_items()
            .await
            .iter()
            .filter(|item| item.title == "write the summary from the numbers")
            .any(|item| item.status == meerkat::WorkStatus::Completed)
    })
    .await;
    let summaries = fx
        .voice_items()
        .await
        .into_iter()
        .filter(|item| item.title == "write the summary from the numbers")
        .collect::<Vec<_>>();
    assert_eq!(summaries.len(), 2, "{summaries:?}");
    let replaced = summaries
        .iter()
        .find(|item| item.id == second_item.id)
        .expect("original item");
    assert_eq!(replaced.status, meerkat::WorkStatus::Cancelled);
    assert!(replaced.evidence_refs.iter().any(|evidence| {
        evidence.kind == "live_delegation_result"
            && evidence
                .summary
                .as_deref()
                .is_some_and(|summary| summary.contains("blockers ended without completing"))
    }));
    let replacement = summaries
        .iter()
        .find(|item| item.id != second_item.id)
        .expect("replacement item");
    assert_eq!(replacement.status, meerkat::WorkStatus::Completed);
    assert!(replacement.evidence_refs.iter().any(|evidence| {
        evidence.kind == "superseded_voice_item" && evidence.id == second_item.id.to_string()
    }));
    wait_until(WAIT, || async {
        fx.narrations().await.iter().any(|(kind, text)| {
            *kind == LiveDelegationNarrationKind::Completed
                && text.contains("write the summary from the numbers")
        })
    })
    .await;
    let narrations = fx.narrations().await;
    let second_narrations = narrations
        .iter()
        .filter(|(_, text)| text.contains("write the summary from the numbers"))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(
        kinds(&second_narrations),
        vec![
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Blocked,
            LiveDelegationNarrationKind::Claimed,
            LiveDelegationNarrationKind::Completed,
        ],
        "{narrations:?}"
    );
    assert!(
        narrations.iter().any(|(kind, text)| {
            *kind == LiveDelegationNarrationKind::Failed
                && text.contains("collect the quarterly numbers")
        }),
        "{narrations:?}"
    );
    fx.close().await;
}

/// Finding 2 (close-time terminal race): the transport retires and the close
/// sweep runs while a fork is still running; its terminal lands while the
/// machine still holds the channel active, so the result is scheduled for
/// provider delivery against a binding that is gone. Once the machine
/// records the close the result merges into the source exactly once, and
/// nothing reaches the retired provider channel.
#[tokio::test]
async fn terminal_landing_between_transport_retirement_and_machine_close_merges_once() {
    let mut fx = fixture(true).await;
    let operation = fx.delegate("late", "long running late job").await;
    let running = fx.next_call().await;
    assert!(running.user_text.contains("long running late job"));

    // Physical close: the transport is gone and the sweep skips the running
    // fork; the machine still binds the channel.
    fx.control
        .binding_unavailable
        .store(true, std::sync::atomic::Ordering::Release);
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    assert!(
        fx.runtime
            .live_channel_is_active_for_session(&fx.session_id, fx.binding.channel_id())
            .await
    );

    // The worker finishes in the window: its terminal is recorded on the
    // still-active machine channel and provider delivery cannot land.
    fx.client.release(running.index);
    wait_until(WAIT, || async {
        fx.schedule_state(&operation).await
            == Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed)
    })
    .await;
    fx.expect_no_call().await;
    assert!(fx.control.releases.lock().await.is_empty());

    // The machine records the close: the pending delivery is interrupted by
    // the close and the retained result merges into the source once.
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("machine close");
    let merge = fx.next_call().await;
    assert!(
        merge
            .user_text
            .contains("finished after the voice call ended"),
        "{}",
        merge.user_text
    );
    fx.client.release(merge.index);
    fx.expect_no_call().await;
    assert!(
        fx.control.releases.lock().await.is_empty(),
        "nothing reaches the retired provider channel"
    );
    wait_until(WAIT, || async {
        fx.coordinator.retained.lock().await.is_empty()
    })
    .await;
    fx.assert_nothing_cancelled();
    fx.handle.shutdown().await.expect("shutdown");
}

/// The reverse close order: the machine records the close before the
/// transport's sweep runs. The delivery task, retrying against a retired
/// provider binding, sees the machine channel inactive and merges the
/// result; the sweep that follows must find nothing left to merge.
#[tokio::test]
async fn machine_close_before_the_transport_sweep_merges_a_pending_result_once() {
    let mut fx = fixture(true).await;
    let operation = fx.delegate("late", "long running late job").await;
    let running = fx.next_call().await;
    assert!(running.user_text.contains("long running late job"));

    // The provider binding is gone but no sweep has run: the worker's
    // terminal lands on the still-active machine channel and its delivery
    // keeps retrying.
    fx.control
        .binding_unavailable
        .store(true, std::sync::atomic::Ordering::Release);
    fx.client.release(running.index);
    wait_until(WAIT, || async {
        fx.schedule_state(&operation).await
            == Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Completed)
    })
    .await;
    fx.expect_no_call().await;

    // Machine close first: the delivery task takes the post-close path.
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("machine close");
    let merge = fx.next_call().await;
    assert!(
        merge
            .user_text
            .contains("finished after the voice call ended"),
        "{}",
        merge.user_text
    );
    // Runtime-authored: the merge is injected execution context, never a
    // conversational user row a reopened live channel would voice.
    assert!(
        !merge
            .conversational_text
            .contains("finished after the voice call ended"),
        "{}",
        merge.conversational_text
    );
    fx.client.release(merge.index);
    // The member's committed reply carries the turn's runtime authorship on
    // its identity, which a live channel's mirror reads as runtime work.
    wait_until(WAIT, || async {
        fx.service
            .export_realtime_refresh_session_snapshot(&fx.session_id)
            .await
            .is_ok_and(|session| {
                session.messages().iter().any(|message| {
                    matches!(message, meerkat_core::Message::BlockAssistant(reply)
                        if reply.identity.turn_input
                            == Some(meerkat_core::types::TranscriptTurnInput::RuntimeAuthored))
                })
            })
    })
    .await;

    // The transport sweep runs after the task merged: nothing merges twice.
    fx.coordinator
        .cancel_channel_binding(&fx.provider_binding)
        .await;
    fx.expect_no_call().await;
    assert!(fx.control.releases.lock().await.is_empty());
    assert!(fx.coordinator.retained.lock().await.is_empty());
    fx.assert_nothing_cancelled();
    fx.handle.shutdown().await.expect("shutdown");
}

// The source member is mid-turn when the delegation arrives. The bounded
// fork wait ends in the typed `LiveDelegationStartFailure::SourceBusy`; the
// coordinator requeues the exact operation, narrates SourceBusy, and starts
// the fork once the source turn has ended.
#[tokio::test]
async fn busy_source_member_defers_the_fork_narrates_and_retries_without_dropping_it() {
    let mut fx = fixture(true).await;
    // The source member is mid-turn when the delegation arrives, so the
    // bounded fork wait ends in SourceBusy.
    let busy = fx
        .handle
        .start_work_for_identity_bounded(
            fx.identity.clone(),
            WorkSpec::new("long running text turn", WorkOrigin::Internal),
            meerkat_core::types::HandlingMode::Queue,
            BoundedResultSpec::new("busy", 256).expect("bound"),
        )
        .await
        .expect("queue source text");
    let source_call = fx.next_call().await;
    assert!(source_call.user_text.contains("long running text turn"));

    let operation = fx.delegate("busy", "task while the source is busy").await;
    let busy_wait = meerkat_mob::DelegationExecutionService::SOURCE_TURN_BOUNDARY_WAIT
        + std::time::Duration::from_secs(20);
    wait_until(busy_wait, || async {
        fx.narrations()
            .await
            .iter()
            .any(|(kind, _)| *kind == LiveDelegationNarrationKind::SourceBusy)
    })
    .await;
    assert_eq!(
        fx.schedule_state(&operation).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Created)
    );
    fx.assert_nothing_cancelled();

    // The source finishes; the deferred delegation starts on the retry.
    fx.client.release(source_call.index);
    tokio::time::timeout(
        WAIT,
        busy.wait_bounded(BoundedResultSpec::new("busy", 256).expect("bound")),
    )
    .await
    .expect("source turn completes")
    .expect("source result");
    let fork = tokio::time::timeout(busy_wait, fx.entered.recv())
        .await
        .expect("retried fork reaches the model")
        .expect("client alive");
    assert!(
        fork.user_text.contains("task while the source is busy"),
        "{}",
        fork.user_text
    );
    fx.client.release(fork.index);
    fx.wait_for_completed(&[operation]).await;
    fx.assert_nothing_cancelled();
    fx.close().await;
}

/// Bug 1 (S107): closing the channel while a delegation runs must not wait
/// for the worker. The control consumer finishes at once, so the provider
/// drain can settle inside its bound, and an existing member's result stays
/// in its own canonical session (no merge turn is queued).
#[tokio::test]
async fn channel_close_returns_without_awaiting_a_running_existing_member_turn() {
    let mut fx = fixture_with_policy(true, LiveDelegationExecutionPolicy::ExistingMember).await;
    let operation = fx.delegate("em", "existing member task").await;
    let running = fx.next_call().await;
    assert!(running.user_text.contains("existing member task"));

    let close_started = std::time::Instant::now();
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        fx.coordinator.cancel_channel_binding(&fx.provider_binding),
    )
    .await
    .expect("close never waits for the running turn");
    assert!(close_started.elapsed() < std::time::Duration::from_secs(2));
    fx.runtime
        .abandon_live_open_admission(&fx.session_id, fx.binding.channel_id())
        .await
        .expect("channel closes");
    fx.assert_nothing_cancelled();
    assert_eq!(
        fx.schedule_state(&operation).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Running),
        "the running turn keeps its custody through the close"
    );

    fx.client.release(running.index);
    fx.wait_for_retired(1).await;
    let snapshots = fx
        .runtime
        .live_delegation_recovery_snapshots(&fx.session_id)
        .await
        .expect("snapshots");
    assert_eq!(snapshots.len(), 1);
    assert_eq!(
        snapshots[0].worker_ownership(),
        LiveDelegationWorkerOwnership::ExistingMember
    );
    assert_eq!(
        snapshots[0].terminal(),
        Some(LiveDelegationWorkerTerminalKind::Completed)
    );
    // The member's own turn already carries the result: no merge turn.
    fx.expect_no_call().await;
    assert_eq!(
        fx.handle.resolve_bridge_session_id(&fx.identity).await,
        Some(fx.session_id.clone()),
        "an existing member is never retired by the post-close path"
    );
    fx.handle.shutdown().await.expect("shutdown");
}

/// Number of LiveResponses outcome appends in the source session's transcript.
async fn responses_outcomes_in_transcript(fx: &Fixture) -> usize {
    let session = fx
        .service
        .export_realtime_refresh_session_snapshot(&fx.session_id)
        .await
        .expect("source session snapshot");
    session
        .messages()
        .iter()
        .filter(|message| {
            serde_json::to_string(message)
                .is_ok_and(|text| text.contains("MEERKAT_LIVE_EXECUTOR_OUTCOME_V1"))
        })
        .count()
}

/// Committed-snapshot revalidation (B7): an already committed bridge snapshot
/// is re-read through its runtime owner just before its outcome append.
/// Evidence limit: this re-reads one live in-memory runtime store with a plain
/// append; it does not close and reopen the runtime or change the current
/// authority, so it is not a restart test.
/// - Unchanged control: the committed terminal and digest still match, so the
///   evidence names exactly that operation and its outcome is appended once.
/// - Changed: a terminal or digest that differs from the committed record
///   yields no evidence, so nothing is appended.
/// - Independent fresh work on the same runtime owner is matched by its own
///   exact operation, never by the original's. It runs in a second session: a
///   channel holds one bridge operation until it retires (a different call on
///   an occupied channel is protocol drift that revokes the channel), and a
///   session holds one live channel.
#[tokio::test]
async fn committed_snapshot_revalidation_appends_only_when_unchanged() {
    use meerkat_core::MeerkatExecutionTerminal::{Completed, Failed};

    let fx = fixture(false).await;
    let original = fx
        .runtime
        .__test_admit_started_live_bridge_operation(
            &fx.binding,
            "provider:turn:original",
            "check the garden irrigation",
        )
        .await
        .expect("admit original work");
    fx.runtime
        .record_live_bridge_execution_terminal(&original, Completed, Some("sha256:original"))
        .await
        .expect("commit original terminal");
    let fresh_session = SessionId::new();
    fx.runtime
        .register_session(fresh_session.clone())
        .await
        .expect("register the fresh work's session");
    fx.runtime
        .prepare_bindings(fresh_session.clone())
        .await
        .expect("bind the fresh work's runtime");
    let fresh_binding = fx
        .runtime
        .__test_open_live_context_channel(&fresh_session, 0)
        .await
        .expect("the fresh work's live channel");
    let fresh = fx
        .runtime
        .__test_admit_started_live_bridge_operation(
            &fresh_binding,
            "provider:turn:fresh",
            "water the roses",
        )
        .await
        .expect("admit independent fresh work");
    fx.runtime
        .record_live_bridge_execution_terminal(&fresh, Failed, None)
        .await
        .expect("commit fresh terminal");
    let mut snapshots = fx
        .runtime
        .live_bridge_recovery_snapshots(&fx.session_id)
        .await
        .expect("recovery snapshots");
    snapshots.extend(
        fx.runtime
            .live_bridge_recovery_snapshots(&fresh_session)
            .await
            .expect("fresh work recovery snapshots"),
    );
    let snapshot_of = |admission: &LiveBridgeOperationAdmission| {
        snapshots
            .iter()
            .find(|snapshot| snapshot.operation() == admission.operation())
            .cloned()
            .expect("committed snapshot")
    };
    let original_snapshot = snapshot_of(&original);
    let fresh_snapshot = snapshot_of(&fresh);

    // Changed: the recovered executor disagrees with the committed record.
    assert!(
        revalidate_committed_responses_snapshot(
            fx.runtime.as_ref(),
            &original_snapshot,
            Completed,
            Some("sha256:other"),
        )
        .await
        .is_err()
    );
    assert!(
        revalidate_committed_responses_snapshot(
            fx.runtime.as_ref(),
            &original_snapshot,
            Failed,
            Some("sha256:original"),
        )
        .await
        .is_err()
    );
    // Independent fresh work: the original's expectations never validate it.
    assert!(
        revalidate_committed_responses_snapshot(
            fx.runtime.as_ref(),
            &fresh_snapshot,
            Completed,
            Some("sha256:original"),
        )
        .await
        .is_err()
    );
    assert_eq!(responses_outcomes_in_transcript(&fx).await, 0);

    // Unchanged control: the evidence names exactly the original operation
    // and its outcome is appended once (no host installed: plain route).
    let evidence = revalidate_committed_responses_snapshot(
        fx.runtime.as_ref(),
        &original_snapshot,
        Completed,
        Some("sha256:original"),
    )
    .await
    .expect("unchanged committed snapshot");
    assert_eq!(evidence.operation(), original.operation());
    assert_eq!(evidence.terminal(), Completed);
    assert_eq!(evidence.result_digest(), Some("sha256:original"));
    assert_eq!(
        evidence.original_request_digest(),
        original.request_digest().as_str()
    );
    let fresh_evidence =
        revalidate_committed_responses_snapshot(fx.runtime.as_ref(), &fresh_snapshot, Failed, None)
            .await
            .expect("fresh work revalidates on its own record");
    assert_eq!(fresh_evidence.operation(), fresh.operation());
    assert_ne!(fresh_evidence.operation(), evidence.operation());

    let request = responses_outcome_append_request(
        original.operation().operation_id(),
        DurableExecutorTerminalKind::Completed,
        Some("irrigation checked"),
    );
    assert!(!fx.runtime.has_native_work_authorization_host());
    append_live_responses_outcome(
        &fx.runtime,
        fx.service.as_ref(),
        &fx.session_id,
        request,
        evidence,
        None,
    )
    .await
    .expect("plain outcome append");
    assert_eq!(responses_outcomes_in_transcript(&fx).await, 1);
}

/// #1823: the reasoning preference a channel's open sealed reaches the
/// delegated member turn's provider request (both execution policies); a
/// channel opened without one leaves the request at the member's profile.
#[tokio::test]
async fn a_delegated_member_turn_carries_its_channel_reasoning_preference() {
    use meerkat_core::lifecycle::run_primitive::{ReasoningEffort, RequestReasoningPreference};
    use meerkat_core::model_profile::capabilities::EffortLevel;
    for policy in [
        LiveDelegationExecutionPolicy::DurableFork,
        LiveDelegationExecutionPolicy::ExistingMember,
    ] {
        let mut fx = fixture_with_reasoning(
            false,
            policy,
            Some(RequestReasoningPreference::set(EffortLevel::Low).expect("low")),
        )
        .await;
        let operation = fx.delegate("prefers", "summarize the notes").await;
        let call = fx.next_call().await;
        assert_eq!(
            call.reasoning_effort,
            Some(ReasoningEffort::Low),
            "{policy:?}: the delegated turn carries the sealed preference"
        );
        fx.client.release(call.index);
        fx.wait_for_completed(std::slice::from_ref(&operation))
            .await;
        fx.close().await;

        let mut fx = fixture_with_reasoning(false, policy, None).await;
        let operation = fx.delegate("plain", "summarize the notes").await;
        let call = fx.next_call().await;
        assert_eq!(
            call.reasoning_effort, None,
            "{policy:?}: no preference leaves the member's profile"
        );
        fx.client.release(call.index);
        fx.wait_for_completed(std::slice::from_ref(&operation))
            .await;
        fx.close().await;
    }
}

/// #1823: a replacement channel on the same runtime incarnation (same
/// generation) uses the preference its own open sealed, never the previous
/// channel's.
#[tokio::test]
async fn a_replacement_channel_uses_its_own_reasoning_preference() {
    use meerkat_core::lifecycle::run_primitive::{ReasoningEffort, RequestReasoningPreference};
    use meerkat_core::model_profile::capabilities::EffortLevel;
    let mut fx = fixture_with_reasoning(
        false,
        LiveDelegationExecutionPolicy::DurableFork,
        Some(RequestReasoningPreference::set(EffortLevel::Low).expect("low")),
    )
    .await;
    let first = fx.delegate("first", "draft the outline").await;
    let call = fx.next_call().await;
    assert_eq!(call.reasoning_effort, Some(ReasoningEffort::Low));
    fx.client.release(call.index);
    fx.wait_for_completed(std::slice::from_ref(&first)).await;

    fx.reopen_with(Some(
        RequestReasoningPreference::set(EffortLevel::High).expect("high"),
    ))
    .await;
    let second = fx.delegate("second", "draft the summary").await;
    let call = fx.next_call().await;
    assert_eq!(call.reasoning_effort, Some(ReasoningEffort::High));
    fx.client.release(call.index);
    fx.wait_for_completed(std::slice::from_ref(&second)).await;
    fx.close().await;
}

/// A user turn is open on a voice channel when the member's executor stops.
/// The turn's end, told while the runtime is stopped, is refused, and nothing
/// tells it again. The session registers again with the channel still bound,
/// and the user speaks: the next turn starts and ends, and a turn after it
/// that ends in a delegation is admitted, so the channel is not held by the
/// turn whose end was lost.
#[tokio::test]
async fn a_user_turn_held_open_across_an_executor_stop_does_not_hold_the_channel() {
    let fx = fixture(false).await;
    let turn = |name: &str| {
        LiveSidebandTurnRef::__from_provider_observation(
            fx.binding.channel_id(),
            format!("{name}-turn"),
            format!("{name}-provider-turn"),
        )
        .expect("turn")
    };
    let started = |turn: LiveSidebandTurnRef| {
        LiveSidebandObservation::new(
            fx.provider_binding.clone(),
            LiveSidebandObservationKind::TurnStarted {
                turn,
                role: meerkat_live::LiveSidebandTurnRole::User,
            },
        )
    };
    let finished = |turn: LiveSidebandTurnRef| {
        LiveSidebandObservation::new(
            fx.provider_binding.clone(),
            LiveSidebandObservationKind::TurnFinished {
                turn,
                role: meerkat_live::LiveSidebandTurnRole::User,
                transcript: "spoken input".to_string(),
            },
        )
    };

    fx.coordinator
        .observe_turn_started(&started(turn("held")))
        .await
        .expect("premise: the user's turn starts");
    fx.runtime
        .stop_runtime_executor(&fx.session_id, "the executor stops while the user speaks")
        .await
        .expect("premise: the executor stop is taken");
    fx.coordinator
        .observe_turn_finished(&finished(turn("held")))
        .await
        .expect_err("premise: the turn's end is refused while the runtime is stopped");
    fx.runtime
        .register_session(fx.session_id.clone())
        .await
        .expect("premise: the session registers again");
    assert!(
        fx.runtime
            .live_delegation_runtime_binding(&fx.session_id, fx.binding.channel_id())
            .await
            .is_ok(),
        "premise: the channel is still bound"
    );

    fx.coordinator
        .observe_turn_started(&started(turn("next")))
        .await
        .expect("the user's next turn starts on the channel that held the earlier turn");
    fx.coordinator
        .observe_turn_finished(&finished(turn("held")))
        .await
        .expect_err("the held turn's end, arriving late, is refused");
    fx.coordinator
        .observe_turn_finished(&finished(turn("next")))
        .await
        .expect("the next turn ends");

    // A turn that ends in a delegation is admitted as on any channel.
    let (_turn, _delegation, operation) = fx
        .admit_delegation_turn("after", "collect the quarterly numbers")
        .await;
    assert_eq!(
        fx.schedule_state(&operation).await,
        Some(meerkat_runtime::live_execution::LiveDelegationScheduleState::Created),
        "the delegation joined to the later turn is admitted"
    );
    // The channel is still bound: the fixture's close retires it (and settles
    // the admitted delegation nothing claimed) before the mob shuts down.
    fx.close().await;
}

/// The coordinator replaces its record of the channel's open turn only when
/// the machine says the start took a held turn's place. A record the machine
/// knows nothing of (here: the turn's end reached the machine, never the
/// coordinator) is not replaced on a start the machine did not mark, and the
/// start keeps its refusal.
#[tokio::test]
async fn a_turn_start_the_machine_did_not_mark_keeps_the_duplicate_refusal() {
    let fx = fixture(false).await;
    let turn = |name: &str| {
        LiveSidebandTurnRef::__from_provider_observation(
            fx.binding.channel_id(),
            format!("{name}-turn"),
            format!("{name}-provider-turn"),
        )
        .expect("turn")
    };
    let started = |turn: LiveSidebandTurnRef| {
        LiveSidebandObservation::new(
            fx.provider_binding.clone(),
            LiveSidebandObservationKind::TurnStarted {
                turn,
                role: meerkat_live::LiveSidebandTurnRole::User,
            },
        )
    };
    fx.coordinator
        .observe_turn_started(&started(turn("first")))
        .await
        .expect("the first turn starts");
    // The end reaches the machine and not the coordinator.
    fx.runtime
        .observe_live_provider_turn_finished(&LiveSidebandObservation::new(
            fx.provider_binding.clone(),
            LiveSidebandObservationKind::TurnFinished {
                turn: turn("first"),
                role: meerkat_live::LiveSidebandTurnRole::User,
                transcript: "spoken input".to_string(),
            },
        ))
        .await
        .expect("the machine takes the first turn's end");

    let refusal = fx
        .coordinator
        .observe_turn_started(&started(turn("second")))
        .await
        .expect_err("a start the machine did not mark does not replace the coordinator's record");
    assert_eq!(
        refusal,
        "provider turn start duplicated an active local turn projection"
    );
    // The channel is still bound: the fixture's close retires it before the
    // mob shuts down.
    fx.close().await;
}
