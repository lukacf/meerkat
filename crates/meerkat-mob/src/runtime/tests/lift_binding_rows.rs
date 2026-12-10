#![cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
//! The auth binding a member's live actor runs across the lift of a mob
//! stopped in this process. Stop keeps each member's live actor, so the
//! explicit resume keeps it only when it runs the binding the member's
//! resume request names; otherwise the member is rebuilt on that binding.
//!
//! Real turn-driven members over a real factory, a real SQLite session store
//! and a real head-canonical SQLite runtime store, so the kept actor, its
//! exact runtime attachment and the binding its session recorded are the
//! production ones.

use super::*;
use crate::machines::mob_machine as mob_dsl;

const WAIT: Duration = Duration::from_secs(30);

type Service = meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>;

/// Answers every turn with one fixed text block, and records for each model
/// request whether the probed member's live actor then ran the probed
/// binding (by the one check every live-actor reuse runs).
#[derive(Clone, Default)]
struct BindingProbeClient {
    probe: Arc<Mutex<Option<BindingProbe>>>,
    requests: Arc<Mutex<Vec<bool>>>,
}

#[derive(Clone)]
struct BindingProbe {
    service: Arc<Service>,
    member: AgentIdentity,
    session: SessionId,
    binding: meerkat_core::AuthBindingRef,
}

impl BindingProbeClient {
    fn probe(&self, probe: BindingProbe) {
        *self.probe.lock().expect("probe") = Some(probe);
    }

    /// For each model request so far, in order, whether it ran on the probed
    /// binding.
    fn requests(&self) -> Vec<bool> {
        self.requests.lock().expect("requests").clone()
    }
}

#[async_trait]
impl meerkat_client::LlmClient for BindingProbeClient {
    fn project_replay_messages(
        &self,
        messages: &[Message],
    ) -> Result<Vec<Message>, meerkat_client::LlmError> {
        Ok(messages.to_vec())
    }

    fn stream<'a>(
        &'a self,
        request: &'a meerkat_client::LlmRequest,
    ) -> meerkat_client::types::LlmStream<'a> {
        let probe = self.probe.lock().expect("probe").clone();
        let requests = Arc::clone(&self.requests);
        Box::pin(async_stream::try_stream! {
            let on_binding = match probe.as_ref() {
                Some(probe) => crate::runtime::live_actor_binding::verify_live_actor_auth_binding(
                    probe.service.as_ref(),
                    &probe.member,
                    &probe.session,
                    &probe.binding,
                )
                .await
                .is_ok(),
                None => false,
            };
            requests.lock().expect("requests").push(on_binding);
            yield meerkat_client::LlmEvent::TextDelta {
                delta: "lift-answer".to_string(),
                meta: None,
            };
            yield meerkat_client::LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    Provider::OpenAI,
                    &request.model,
                    Usage::default(),
                ),
            };
            yield meerkat_client::LlmEvent::Done {
                outcome: meerkat_client::LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
            };
        })
    }

    fn provider(&self) -> Provider {
        Provider::OpenAI
    }

    async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
        Ok(())
    }
}

/// A host customizer whose answer names the auth binding it holds now, so a
/// row can change it while the mob is stopped. Its resume answer is its
/// spawn answer (the trait's default `customize_resume`).
#[derive(Default)]
struct BindingCustomizer {
    auth_binding: Mutex<Option<meerkat_core::AuthBindingRef>>,
    /// The one member the binding is named for; every member when `None`.
    only: Mutex<Option<AgentIdentity>>,
    pause: Mutex<Option<CustomizerPause>>,
}

/// One scripted pause of the host's customizer: it says that it was asked,
/// then waits for the row's word before it answers.
struct CustomizerPause {
    asked: tokio::sync::oneshot::Sender<()>,
    release: std::sync::mpsc::Receiver<()>,
}

impl BindingCustomizer {
    fn name_binding(&self, binding: meerkat_core::AuthBindingRef) {
        *self.auth_binding.lock().expect("auth binding") = Some(binding);
    }

    /// [`Self::name_binding`] for `member` alone: every other member keeps
    /// the binding it has.
    fn name_binding_for(&self, member: &AgentIdentity, binding: meerkat_core::AuthBindingRef) {
        *self.only.lock().expect("only") = Some(member.clone());
        self.name_binding(binding);
    }

    /// Pause the next customization. The receiver resolves once the
    /// customizer was asked; the sender lets it answer.
    fn pause_next_customization(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        std::sync::mpsc::Sender<()>,
    ) {
        let (asked, asked_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release) = std::sync::mpsc::channel();
        *self.pause.lock().expect("pause") = Some(CustomizerPause { asked, release });
        (asked_rx, release_tx)
    }
}

impl SpawnMemberCustomizer for BindingCustomizer {
    fn customize_spawn(
        &self,
        _ctx: &SpawnCustomizationContext,
        spec: &mut SpawnMemberSpec,
    ) -> Result<(), MobError> {
        let pause = self.pause.lock().expect("pause").take();
        if let Some(pause) = pause {
            let _ = pause.asked.send(());
            let _ = pause.release.recv_timeout(WAIT);
        }
        let named = self
            .only
            .lock()
            .expect("only")
            .as_ref()
            .is_none_or(|only| only == &spec.identity);
        if named && let Some(binding) = self.auth_binding.lock().expect("auth binding").clone() {
            spec.auth_binding = Some(binding);
        }
        Ok(())
    }
}

/// The binding the rows move a member to: the realm's configured OpenAI key.
fn configured_openai_binding() -> meerkat_core::AuthBindingRef {
    meerkat_core::AuthBindingRef {
        realm: meerkat_core::RealmId::global(),
        binding: meerkat_core::BindingId::parse("default_openai").expect("binding id"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    }
}

fn lift_definition(label: &str) -> MobDefinition {
    let mut definition = with_unique_mob_id(sample_definition(), label);
    let worker = definition
        .profiles
        .get_mut(&ProfileName::from("worker"))
        .and_then(ProfileBinding::as_inline_mut)
        .expect("inline worker");
    worker.model = "gpt-5.5".to_string();
    worker.runtime_mode = crate::MobRuntimeMode::TurnDriven;
    definition
}

struct LiftFixture {
    _root: tempfile::TempDir,
    handle: MobHandle,
    service: Arc<Service>,
    customizer: Arc<BindingCustomizer>,
    client: BindingProbeClient,
}

impl LiftFixture {
    async fn new(label: &str) -> Self {
        Self::with_builder(label, |builder| builder).await
    }

    /// [`Self::new`], with `configure` applied to the mob's builder.
    async fn with_builder(label: &str, configure: impl FnOnce(MobBuilder) -> MobBuilder) -> Self {
        let root = tempfile::Builder::new()
            .prefix("meerkat-lift-binding-")
            .tempdir()
            .expect("fixture storage in the system temp dir");
        let root_path = root.path().canonicalize().expect("absolute fixture root");
        for directory in ["config", "runtime", "project", "context"] {
            std::fs::create_dir_all(root_path.join(directory)).expect("fixture root");
        }
        let factory = meerkat::AgentFactory::new(root_path.join("factory-store"))
            .user_config_root(root_path.join("config"))
            .runtime_root(root_path.join("runtime"))
            .project_root(root_path.join("project"))
            .context_root(root_path.join("context"))
            .builtins(false)
            .comms(true);
        let mut config = meerkat::Config::default();
        config.agent.model = "gpt-5.5".to_string();
        config.compaction.auto_compact_threshold = 1_000_000;
        config.realm.insert(
            "global".to_string(),
            meerkat_core::RealmConfigSection::from_inline_api_keys(&[("openai", "test-key")]),
        );
        let client = BindingProbeClient::default();
        let mut builder = meerkat::FactoryAgentBuilder::new(factory, config);
        builder.default_llm_client = Some(Arc::new(client.clone()));
        let db = root_path.join("realm.db");
        let session_store =
            Arc::new(meerkat_store::SqliteSessionStore::open(&db).expect("session store"));
        builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
            session_store.clone(),
        )));
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
            meerkat_runtime::SqliteRuntimeStore::new_head_canonical(&db)
                .expect("head-canonical runtime store"),
        );
        let service = Arc::new(Service::new(
            builder,
            16,
            session_store,
            runtime_store,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        ));
        let customizer = Arc::new(BindingCustomizer::default());
        let handle = configure(
            MobBuilder::new(lift_definition(label), MobStorage::in_memory())
                .with_session_service(service.clone())
                .with_default_llm_client(Arc::new(client.clone()))
                .with_spawn_member_customizer(customizer.clone()),
        )
        .create()
        .await
        .expect("create the mob");
        Self {
            _root: root,
            handle,
            service,
            customizer,
            client,
        }
    }

    /// Spawn one durable turn-driven worker and wait until it is Live.
    /// Identities are unique per test: comms routes are process-wide.
    async fn spawn(&self, label: &str) -> AgentIdentity {
        let identity = AgentIdentity::from(format!("{label}-{}", Uuid::new_v4().simple()));
        let mut spec = SpawnMemberSpec::new("worker", identity.clone());
        spec.continuity_intent = SpawnContinuityIntent::DurableIdentity {
            continuity_key: identity.to_string(),
        };
        tokio::time::timeout(WAIT, self.handle.spawn_spec(spec))
            .await
            .expect("the spawn answers")
            .expect("spawn the worker");
        self.wait_live(&identity).await;
        identity
    }

    async fn wait_live(&self, identity: &AgentIdentity) {
        let key = mob_dsl::AgentIdentity::from_domain(identity);
        let mut state = self.handle.machine_state_watch_rx.clone();
        let reached = tokio::time::timeout(
            WAIT,
            state.wait_for(|state| {
                state.member_materialization.get(&key)
                    == Some(&mob_dsl::MemberMaterializationPhase::Live)
            }),
        )
        .await;
        assert!(
            matches!(reached, Ok(Ok(_))),
            "member {identity} never became Live"
        );
    }

    async fn session(&self, identity: &AgentIdentity) -> SessionId {
        self.handle
            .resolve_bridge_session_id(identity)
            .await
            .expect("a session-bound member")
    }

    /// Whether `session`'s live actor runs `binding`, by the one check every
    /// live-actor reuse runs.
    async fn live_actor_runs(
        &self,
        identity: &AgentIdentity,
        session: &SessionId,
        binding: &meerkat_core::AuthBindingRef,
    ) -> bool {
        crate::runtime::live_actor_binding::verify_live_actor_auth_binding(
            self.service.as_ref(),
            identity,
            session,
            binding,
        )
        .await
        .is_ok()
    }

    /// Wait until the model has been asked at least `count` times.
    async fn wait_requests(&self, count: usize) -> Vec<bool> {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let requests = self.client.requests();
            if requests.len() >= count {
                return requests;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the model was asked {} times, not {count}",
                requests.len()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// Lift the mob as a host does: a lift that answers one of the lift's
    /// retryable refusals is asked again until the mob is lifted. A host with
    /// no time to give can run out a lift's progress budget (two seconds in
    /// this profile), and the lift's contract for that is a retryable
    /// refusal, not a lifted mob. Returns how many refusals came first.
    async fn lift(&self) -> usize {
        let deadline = tokio::time::Instant::now() + WAIT;
        let mut refusals = 0;
        loop {
            let answer = tokio::time::timeout(WAIT, self.handle.resume())
                .await
                .expect("the lift answers");
            match answer {
                Ok(()) => return refusals,
                Err(
                    error @ (MobError::LifecycleOperationProgressStalled { .. }
                    | MobError::LifecycleOperationPending { .. }
                    | MobError::LifecycleOperationAdmissionPending { .. }),
                ) => {
                    assert!(
                        refusal_says_retryable(&error),
                        "a lift's refusal says it is retryable: {error:?}"
                    );
                    assert!(
                        tokio::time::Instant::now() < deadline,
                        "the lift kept answering a retryable refusal: {error:?}"
                    );
                    refusals += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => panic!("lift the mob: {error:?}"),
            }
        }
    }

    /// Send the member a delivery and wait for its answer.
    async fn deliver(&self, identity: &AgentIdentity, content: &str) {
        tokio::time::timeout(WAIT, async {
            self.handle
                .member(identity)
                .await
                .expect("the member's handle")
                .internal_turn(content)
                .await
        })
        .await
        .expect("the delivery answers")
        .expect("the member takes the delivery");
    }

    async fn finish(self) {
        let _ = tokio::time::timeout(WAIT, self.handle.shutdown()).await;
    }
}

/// A host changes a member's auth binding while its mob is stopped in this
/// process. Stop kept the member's live actor on the old binding; the lift
/// does not keep it: the member is rebuilt on the binding its resume request
/// names, serves Live, and its session records that binding.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lift_after_the_binding_changed_rebuilds_the_member_on_the_new_binding() {
    let fixture = LiftFixture::new("lift-binding").await;
    let member = fixture.spawn("lift-binding-member").await;
    let session = fixture.session(&member).await;
    let binding = configured_openai_binding();
    assert!(
        !fixture.live_actor_runs(&member, &session, &binding).await,
        "precondition: the member was not built on the binding the lift names"
    );

    tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("stop the mob");
    assert!(
        MobSessionService::live_session_actor_registered(&*fixture.service, &session)
            .await
            .unwrap_or(false),
        "precondition: the stop kept the member's live actor"
    );
    fixture.customizer.name_binding(binding.clone());
    let refusals = fixture.lift().await;
    // A host with no time to give can run out one progress budget, and that
    // can cost two refusals: the stalled answer, and then, when the next ask
    // joins the attempt before it has ended, that attempt's own late answer.
    // More than two is a lift that keeps refusing after a binding change,
    // which this row must not pass.
    assert!(
        refusals <= 2,
        "the lift after a binding change was refused {refusals} times before it lifted the mob"
    );
    if refusals > 0 {
        // A lift that was refused first may have retired the member's old
        // actor in the refused attempt. The lift that then succeeds finds
        // the member Dormant and leaves its rebuild to its first delivery,
        // as the default restore policy does for every Dormant member.
        fixture
            .deliver(&member, "first delivery after the lift")
            .await;
    }

    fixture.wait_live(&member).await;
    assert_eq!(
        fixture.session(&member).await,
        session,
        "the member is rebuilt on its own session"
    );
    assert!(
        MobSessionService::live_session_actor_registered(&*fixture.service, &session)
            .await
            .unwrap_or(false),
        "the rebuilt member serves from a live actor"
    );
    assert!(
        fixture.live_actor_runs(&member, &session, &binding).await,
        "the member's live actor runs the binding its resume request names"
    );
    fixture.finish().await;
}

/// A run queued while the mob is stopped (here an input admitted straight to
/// the member's runtime, as a peer message or an external event is) starts
/// only on the binding the lift's request names: the run starts the stop held
/// stay held until the lift's binding check retired the actor on the old
/// binding, so no model request is ever made on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_queued_while_stopped_starts_only_on_the_new_binding() {
    let fixture = LiftFixture::new("lift-queued-run").await;
    let member = fixture.spawn("lift-queued-member").await;
    let session = fixture.session(&member).await;
    let binding = configured_openai_binding();
    assert!(
        !fixture.live_actor_runs(&member, &session, &binding).await,
        "precondition: the member was not built on the binding the lift names"
    );
    fixture.client.probe(BindingProbe {
        service: fixture.service.clone(),
        member: member.clone(),
        session: session.clone(),
        binding: binding.clone(),
    });

    tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("stop the mob");
    let runtime = MobSessionService::acquire_runtime_adapter(&*fixture.service, None)
        .expect("the service's runtime")
        .expect("a runtime-backed service");
    let (admitted, _completion) = runtime
        .accept_input_with_completion(
            &session,
            meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
                "queued while the mob is stopped",
                None,
            )),
        )
        .await
        .expect("the member's runtime admits the input while the mob is stopped");
    assert!(
        matches!(admitted, meerkat_runtime::AcceptOutcome::Accepted { .. }),
        "the input is queued: {admitted:?}"
    );
    assert!(
        fixture.client.requests().is_empty(),
        "no run starts while the mob is stopped"
    );
    fixture.customizer.name_binding(binding.clone());
    // A lift that was refused first keeps the run queued: it starts after
    // the lift that succeeds, on the binding that lift names. One stalled
    // progress budget can cost two refusals (the stalled answer, then the
    // joined attempt's own late answer); more than two fails the row.
    let refusals = fixture.lift().await;
    assert!(
        refusals <= 2,
        "the lift after a binding change was refused {refusals} times before it lifted the mob"
    );

    let requests = fixture.wait_requests(1).await;
    assert!(
        requests.iter().all(|on_binding| *on_binding),
        "every model request of the queued run ran on the binding the lift names: {requests:?}"
    );
    fixture.finish().await;
}

/// The session's turn boundary, held by a row.
type TurnBoundary = Box<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationGuard>;

/// Whether a lift's refusal says, by its own structured data, that asking
/// again can succeed.
fn refusal_says_retryable(error: &MobError) -> bool {
    error
        .structured_data()
        .and_then(|data| data.get("retryable").and_then(serde_json::Value::as_bool))
        == Some(true)
}

/// A lift whose wait for the retirement of the member's old live actor ran
/// out: the mob was stopped, the host named another binding, and the
/// retirement the lift started cannot begin, because the row holds the
/// session's turn boundary, which every retirement takes first.
struct StalledLift {
    fixture: LiftFixture,
    member: AgentIdentity,
    session: SessionId,
    binding: meerkat_core::AuthBindingRef,
    boundary: Option<TurnBoundary>,
}

impl StalledLift {
    /// With `queue_input`, an input is queued on the member's runtime while
    /// the mob is stopped, before the lift.
    async fn new(label: &str, queue_input: bool) -> Self {
        let fixture = LiftFixture::new(label).await;
        let member = fixture.spawn(&format!("{label}-member")).await;
        let session = fixture.session(&member).await;
        let binding = configured_openai_binding();
        fixture.client.probe(BindingProbe {
            service: fixture.service.clone(),
            member: member.clone(),
            session: session.clone(),
            binding: binding.clone(),
        });
        tokio::time::timeout(WAIT, fixture.handle.stop())
            .await
            .expect("the stop answers")
            .expect("stop the mob");
        if queue_input {
            let runtime = MobSessionService::acquire_runtime_adapter(&*fixture.service, None)
                .expect("the service's runtime")
                .expect("a runtime-backed service");
            let (admitted, _completion) = runtime
                .accept_input_with_completion(
                    &session,
                    meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
                        "queued while the mob is stopped",
                        None,
                    )),
                )
                .await
                .expect("the member's runtime admits the input while the mob is stopped");
            assert!(
                matches!(admitted, meerkat_runtime::AcceptOutcome::Accepted { .. }),
                "the input is queued: {admitted:?}"
            );
        }
        fixture.customizer.name_binding(binding.clone());

        // The lift asks the customizer after its takeover step and before
        // its binding check. From that answer on, the row holds the turn
        // boundary: the retirement the binding check starts waits for it.
        let (asked, release) = fixture.customizer.pause_next_customization();
        let lifting = fixture.handle.clone();
        let lift = tokio::spawn(async move { tokio::time::timeout(WAIT, lifting.resume()).await });
        tokio::time::timeout(WAIT, asked)
            .await
            .expect("the lift asks the customizer")
            .expect("the customizer is asked");
        let boundary = tokio::time::timeout(
            WAIT,
            MobSessionService::acquire_runtime_turn_finalization_guard(&*fixture.service, &session),
        )
        .await
        .expect("the turn boundary is free")
        .expect("the turn boundary");
        // The lift's progress budget has been running since before the
        // customizer was asked; its retirement budget, of the same length,
        // starts after the answer. Holding the answer back makes the progress
        // budget the first to run out, as on a host with no time to give.
        tokio::time::sleep(Duration::from_millis(150)).await;
        release.send(()).expect("the customizer waits for the row");

        let first = lift
            .await
            .expect("the lift task")
            .expect("the stalled lift answers")
            .expect_err("a lift whose retirement cannot begin does not lift the mob");
        assert!(
            matches!(
                first,
                MobError::LifecycleOperationProgressStalled { .. }
                    | MobError::LifecycleOperationPending { .. }
            ) && refusal_says_retryable(&first),
            "the stalled lift answers a retryable refusal: {first:?}"
        );
        let stalled = Self {
            fixture,
            member,
            session,
            binding,
            boundary: Some(boundary),
        };
        stalled.wait_late_answer_kept(&first).await;
        stalled
    }

    /// A lift answered at its progress budget leaves its attempt running; the
    /// attempt's own answer arrives later, with no caller left to read it.
    /// Wait until the handle keeps that answer.
    async fn wait_late_answer_kept(&self, answered: &MobError) {
        if !matches!(answered, MobError::LifecycleOperationProgressStalled { .. }) {
            return;
        }
        let deadline = tokio::time::Instant::now() + WAIT;
        while !self.fixture.handle.explicit_resume_operations_for_test().1 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the stalled lift's attempt never answered"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// Give the turn boundary back and wait until the retirement has ended
    /// by itself: the member is Dormant.
    async fn let_the_retirement_end(&mut self) {
        drop(self.boundary.take());
        let key = mob_dsl::AgentIdentity::from_domain(&self.member);
        let mut state = self.fixture.handle.machine_state_watch_rx.clone();
        let reached = tokio::time::timeout(
            WAIT,
            state.wait_for(|state| {
                state.member_materialization.get(&key)
                    == Some(&mob_dsl::MemberMaterializationPhase::Dormant)
            }),
        )
        .await;
        assert!(
            matches!(reached, Ok(Ok(_))),
            "the retirement never ended: member {} is not Dormant",
            self.member
        );
    }

    /// How many explicit resume attempts the handle started.
    fn lifts_started(&self) -> u64 {
        self.fixture.handle.explicit_resume_operations_for_test().0
    }

    /// The mob runs, and the member serves its first delivery from a live
    /// actor on the binding the lift named.
    async fn assert_lifted_and_serving_on_the_new_binding(&self) {
        assert_eq!(
            tokio::time::timeout(WAIT, self.fixture.handle.status())
                .await
                .expect("the status answers")
                .expect("the mob's status"),
            MobState::Running,
            "the lift left the mob running"
        );
        self.fixture
            .deliver(&self.member, "first delivery after the lift")
            .await;
        self.fixture.wait_live(&self.member).await;
        assert_eq!(
            self.fixture.session(&self.member).await,
            self.session,
            "the member serves on its own session"
        );
        assert!(
            self.fixture
                .live_actor_runs(&self.member, &self.session, &self.binding)
                .await,
            "the member's live actor runs the binding the lift named"
        );
    }
}

/// A lift whose wait for the retirement of a member's old live actor ran out
/// answers a retryable refusal, and the retirement then ends by itself. The
/// next lift is a lift of its own: it is not answered with the earlier
/// lift's late refusal, the mob runs, and the member serves on the binding
/// the lift named.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lift_after_a_stalled_lifts_retirement_ended_lifts_the_mob() {
    let mut stalled = StalledLift::new("lift-after-stall", false).await;
    stalled.let_the_retirement_end().await;
    let started = stalled.lifts_started();

    tokio::time::timeout(WAIT, stalled.fixture.handle.resume())
        .await
        .expect("the second lift answers")
        .expect("a lift asked after the retirement ended lifts the mob");
    assert_eq!(
        stalled.lifts_started(),
        started + 1,
        "the second lift ran an attempt of its own"
    );
    stalled.assert_lifted_and_serving_on_the_new_binding().await;
    stalled.fixture.finish().await;
}

/// While that retirement is still wedged, the next lift is a lift of its own
/// too: it runs a fresh attempt, which waits for the same retirement inside
/// its own budget and answers its own retryable refusal, never the earlier
/// lift's kept one. The lift asked once the retirement ended lifts the mob.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lift_over_a_still_wedged_retirement_runs_its_own_attempt() {
    let mut stalled = StalledLift::new("lift-over-wedge", false).await;
    let started = stalled.lifts_started();

    let second = tokio::time::timeout(WAIT, stalled.fixture.handle.resume())
        .await
        .expect("the second lift answers")
        .expect_err("no lift completes while the retirement is wedged");
    assert!(
        matches!(
            second,
            MobError::LifecycleOperationProgressStalled { .. }
                | MobError::LifecycleOperationPending { .. }
        ) && refusal_says_retryable(&second),
        "the second lift answers a retryable refusal: {second:?}"
    );
    assert_eq!(
        stalled.lifts_started(),
        started + 1,
        "the second lift ran an attempt of its own; it answered {second:?}"
    );
    stalled.wait_late_answer_kept(&second).await;

    stalled.let_the_retirement_end().await;
    tokio::time::timeout(WAIT, stalled.fixture.handle.resume())
        .await
        .expect("the third lift answers")
        .expect("a lift asked after the retirement ended lifts the mob");
    stalled.assert_lifted_and_serving_on_the_new_binding().await;
    stalled.fixture.finish().await;
}

/// A run queued while the mob was stopped is not lost to a stalled lift: the
/// retirement keeps it queued, and after the next lift it starts on the
/// binding that lift named, never on the old one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_queued_while_stopped_starts_on_the_new_binding_after_a_stalled_lift() {
    let mut stalled = StalledLift::new("lift-queued-after-stall", true).await;
    stalled.let_the_retirement_end().await;
    assert!(
        stalled.fixture.client.requests().is_empty(),
        "no run starts while the mob is stopped"
    );

    tokio::time::timeout(WAIT, stalled.fixture.handle.resume())
        .await
        .expect("the second lift answers")
        .expect("a lift asked after the retirement ended lifts the mob");
    let requests = stalled.fixture.wait_requests(1).await;
    assert!(
        requests.iter().all(|on_binding| *on_binding),
        "every model request of the queued run ran on the binding the lift named: {requests:?}"
    );
    stalled.fixture.finish().await;
}

/// A run queued while the mob was stopped is not lost to a slow host at the
/// lift, and does not run twice. The lift rebuilds the member on the binding
/// its request names, and the rebuilt registration recovers the queued
/// input. The rebuilt member's own readiness step is held past its bound:
/// the member is not broken for it, and nothing the lift built is released,
/// so the registration keeps the input it recovered. The lift releases the
/// run starts before the members' readiness is settled, so the input's run
/// starts while the member's own step is still running, before the
/// member's next wake. It runs once: one model request in all, counted
/// before that wake and after it, and the input's durable receipt is a
/// completed run, not a stopped one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_queued_while_stopped_runs_once_after_the_rebuilt_members_readiness_outlasts_its_bound()
 {
    use meerkat_runtime::service_ext::SessionServiceRuntimeExt as _;

    let fixture = LiftFixture::new("lift-queued-bound").await;
    let member = fixture.spawn("lift-queued-bound-member").await;
    let session = fixture.session(&member).await;
    let binding = configured_openai_binding();
    fixture.client.probe(BindingProbe {
        service: fixture.service.clone(),
        member: member.clone(),
        session: session.clone(),
        binding: binding.clone(),
    });

    tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("stop the mob");
    let runtime = MobSessionService::acquire_runtime_adapter(&*fixture.service, None)
        .expect("the service's runtime")
        .expect("a runtime-backed service");
    let (admitted, _completion) = runtime
        .accept_input_with_completion(
            &session,
            meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
                "queued while the mob is stopped",
                None,
            )),
        )
        .await
        .expect("the member's runtime admits the input while the mob is stopped");
    let meerkat_runtime::AcceptOutcome::Accepted { input_id, .. } = admitted else {
        panic!("the input is queued: {admitted:?}");
    };
    assert!(
        fixture.client.requests().is_empty(),
        "no run starts while the mob is stopped"
    );
    fixture.customizer.name_binding(binding.clone());

    // The rebuilt member's own readiness step is held past its bound.
    let mob_id = fixture.handle.mob_id().clone();
    let hold = crate::runtime::actor::hold_bounded_member_readiness_for_test(
        &mob_id,
        &member,
        0,
        crate::runtime::actor::BoundedReadinessHoldPoint::BeforeWork,
    );
    // A lift whose member is held runs out its progress budget first: it is
    // asked again, as a host asks.
    fixture.lift().await;
    let key = mob_dsl::AgentIdentity::from_domain(&member);
    tokio::time::timeout(WAIT, async {
        loop {
            let wakeable =
                crate::runtime::actor::readiness_bound_wakeable_for_test(&mob_id, &member);
            let broken = fixture
                .handle
                .machine_state_watch_rx
                .borrow()
                .member_restore_failures
                .contains_key(&key);
            if wakeable > 0 || broken {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the rebuilt member's readiness step ends at its bound and its outcome is applied");
    let status = fixture
        .handle
        .member_status(&member)
        .await
        .expect("the member's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a readiness step that outlasts its bound never breaks the member: {status:?}"
    );

    // The lift releases the run starts its stop held before the members'
    // readiness is settled, so the queued run starts on the rebuilt
    // registration while the member's own step is still running: it has
    // started before the member's next wake, while the machine holds the
    // member waking or, after the bound, dormant. The bound neither ends it
    // nor repeats it.
    let before_the_wake = fixture.wait_requests(1).await;
    assert_eq!(
        before_the_wake.len(),
        1,
        "the queued run started once before the member's next wake: {before_the_wake:?}"
    );

    // The slow step would finish now. The member's next wake (its owed
    // retry, or this one) binds the registration the lift rebuilt.
    let _ = hold.send(true);
    tokio::time::timeout(WAIT, fixture.handle.ensure_member_live(&member))
        .await
        .expect("the member's next wake answers")
        .expect("the member's next wake makes it live");
    let requests = fixture.wait_requests(1).await;
    assert!(
        requests.iter().all(|on_binding| *on_binding),
        "the queued run ran on the binding the lift names: {requests:?}"
    );
    let receipt = tokio::time::timeout(WAIT, async {
        loop {
            match runtime.input_terminal_completion(&session, &input_id).await {
                Ok(Some(outcome)) => return outcome,
                Ok(None) => tokio::time::sleep(Duration::from_millis(20)).await,
                Err(error) => panic!("the queued input has no receipt: {error:?}"),
            }
        }
    })
    .await
    .expect("the queued input reaches its receipt");
    assert!(
        matches!(receipt, meerkat_runtime::CompletionOutcome::Completed(_)),
        "the queued input's receipt is a completed run: {receipt:?}"
    );
    // Not twice: no further model request follows the run's end.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let requests = fixture.client.requests();
    assert_eq!(requests.len(), 1, "the queued input ran once: {requests:?}");
    fixture.finish().await;
}

/// Two wired members of a mob stopped in this process, lifted with the
/// recipient's own readiness step held at its bound: what the rows of a
/// peer's message to such a member act on.
struct BoundAtLift {
    fixture: LiftFixture,
    sender: AgentIdentity,
    recipient: AgentIdentity,
    /// The recipient's session.
    session: SessionId,
    /// Lets the recipient's held step go.
    hold: tokio::sync::watch::Sender<bool>,
}

impl BoundAtLift {
    /// The lift rebuilds both members (the host names another binding while
    /// the mob is stopped). The recipient's own readiness step is held at
    /// `point` past its bound; the sender's passes. Answers once the lift
    /// answered and the bound's outcome for the recipient is applied. The
    /// mob's owed wake retry does not fire within a row, so the recipient is
    /// seen as the bound left it.
    async fn new(label: &str, point: crate::runtime::actor::BoundedReadinessHoldPoint) -> Self {
        Self::with_restore_policy(label, point, None).await
    }

    /// [`Self::new`], with the mob's member restore policy named. It does
    /// not change the lift this builds, whose members were live before the
    /// stop. It decides what a LATER lift does with the recipient the bound
    /// left dormant: under `Eager` that lift's plan selects every dormant
    /// member, and under the default it leaves a dormant member that has no
    /// work to its first delivery.
    async fn with_restore_policy(
        label: &str,
        point: crate::runtime::actor::BoundedReadinessHoldPoint,
        policy: Option<crate::runtime::MemberRestorePolicy>,
    ) -> Self {
        let fixture = LiftFixture::with_builder(label, |builder| {
            let builder = builder
                .with_member_wake_retry_backoff(Duration::from_mins(10), Duration::from_mins(10));
            match policy {
                Some(policy) => builder.with_member_restore_policy(policy),
                None => builder,
            }
        })
        .await;
        let sender = fixture.spawn(&format!("{label}-sender")).await;
        let recipient = fixture.spawn(&format!("{label}-recipient")).await;
        tokio::time::timeout(WAIT, fixture.handle.wire(sender.clone(), recipient.clone()))
            .await
            .expect("the wire answers")
            .expect("wire the members");
        let session = fixture.session(&recipient).await;
        tokio::time::timeout(WAIT, fixture.handle.stop())
            .await
            .expect("the stop answers")
            .expect("stop the mob");
        fixture.customizer.name_binding(configured_openai_binding());

        let mob_id = fixture.handle.mob_id().clone();
        let hold = crate::runtime::actor::hold_bounded_member_readiness_for_test(
            &mob_id, &recipient, 0, point,
        );
        fixture.lift().await;
        let key = mob_dsl::AgentIdentity::from_domain(&recipient);
        tokio::time::timeout(WAIT, async {
            loop {
                let wakeable =
                    crate::runtime::actor::readiness_bound_wakeable_for_test(&mob_id, &recipient);
                let broken = fixture
                    .handle
                    .machine_state_watch_rx
                    .borrow()
                    .member_restore_failures
                    .contains_key(&key);
                if wakeable > 0 || broken {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the recipient's readiness step ends at its bound and its outcome is applied");
        fixture.wait_live(&sender).await;
        Self {
            fixture,
            sender,
            recipient,
            session,
            hold,
        }
    }

    fn residency(&self, identity: &AgentIdentity) -> Option<mob_dsl::MemberMaterializationPhase> {
        self.fixture
            .handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&mob_dsl::AgentIdentity::from_domain(identity))
            .copied()
    }

    async fn comms(&self, identity: &AgentIdentity) -> Arc<dyn CoreCommsRuntime> {
        let session = self.fixture.session(identity).await;
        self.fixture
            .service
            .comms_runtime(&session)
            .await
            .expect("a live session's comms runtime")
    }

    /// A raw peer message from the sender's own comms runtime to the
    /// recipient: what a member's own send is to the registry.
    async fn peer_send(&self, body: &str) -> Result<SendReceipt, SendError> {
        let comms = self.comms(&self.sender).await;
        let name = super::actor::render_member_comms_name(
            self.fixture.handle.mob_id().as_str(),
            "worker",
            self.recipient.as_str(),
        )
        .expect("member comms name");
        let route = test_peer_route(&*comms, &name).await;
        tokio::time::timeout(
            WAIT,
            CoreCommsRuntime::send(
                &*comms,
                CommsCommand::PeerMessage {
                    objective_id: None,
                    content_taint: None,
                    to: route,
                    body: body.to_string(),
                    blocks: None,
                    handling_mode: HandlingMode::Queue,
                    in_reply_to: None,
                },
            ),
        )
        .await
        .expect("the send answers")
    }

    /// The recipient's durable transcript, as JSON text.
    async fn transcript(&self) -> String {
        let page = SessionServiceHistoryExt::read_history(
            self.fixture.service.as_ref(),
            &self.session,
            meerkat_core::service::SessionHistoryQuery {
                offset: 0,
                limit: None,
            },
        )
        .await
        .expect("read the transcript");
        serde_json::to_string(&page.messages).expect("transcript json")
    }

    /// Wait until the recipient's durable transcript holds `token`, then
    /// answer how many times it holds it.
    async fn delivered_count(&self, token: &str) -> usize {
        tokio::time::timeout(WAIT, async {
            loop {
                if self.transcript().await.contains(token) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the message reaches the recipient's transcript");
        self.transcript().await.matches(token).count()
    }
}

/// A peer's message to a member the readiness bound left dormant. The lift
/// rebuilt the member and its own readiness step outlasted the bound: the
/// member is dormant, not broken, and its session is live. A peer's send
/// does not reach that session's inbox behind the machine's back: it finds
/// no live route, asks the mob to wake the member, and is handed off once
/// the wake has bound the session the lift built. The message is delivered
/// once and runs one turn, and the member's comms runtime is the one the
/// lift built: nothing was built again.
async fn a_peer_message_to_a_member_the_readiness_bound_left_dormant(
    label: &str,
    point: crate::runtime::actor::BoundedReadinessHoldPoint,
) {
    let left = BoundAtLift::new(label, point).await;
    let status = left
        .fixture
        .handle
        .member_status(&left.recipient)
        .await
        .expect("the recipient's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a readiness step that outlasts its bound never breaks the member: {status:?}"
    );
    assert_eq!(
        left.residency(&left.recipient),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the bound left the recipient dormant"
    );
    assert!(
        MobSessionService::live_session_actor_registered(&*left.fixture.service, &left.session)
            .await
            .unwrap_or(false),
        "the session the lift built for the recipient stays live"
    );
    let built = left.comms(&left.recipient).await;
    assert!(
        inproc_route_closed(&built),
        "the recipient's inproc route is closed while the machine holds it dormant: a peer's \
         send does not reach its inbox"
    );
    let asked_before = left.fixture.client.requests().len();

    // The slow step would finish now. A peer writes to the member.
    let _ = left.hold.send(true);
    let body = format!("{label}-token-{}", Uuid::new_v4().simple());
    let receipt = left
        .peer_send(&body)
        .await
        .expect("the peer's send wakes the dormant member and is handed off, not refused");
    assert!(
        matches!(receipt, SendReceipt::PeerMessageSent { .. }),
        "the sender is answered that its message was sent: {receipt:?}"
    );
    assert_eq!(
        left.delivered_count(&body).await,
        1,
        "the peer's message is delivered once"
    );
    left.fixture.wait_live(&left.recipient).await;
    let bound = left.comms(&left.recipient).await;
    assert!(
        Arc::ptr_eq(&built, &bound),
        "the wake bound the session the lift built: its comms runtime is the same one"
    );
    assert!(
        inproc_route_open(&bound),
        "the route is open again once the wake has made the member live"
    );
    left.fixture.wait_requests(asked_before + 1).await;

    // A second message meets a live member: delivered once too.
    let second = format!("{label}-second-token-{}", Uuid::new_v4().simple());
    left.peer_send(&second)
        .await
        .expect("a later send reaches the live member");
    assert_eq!(left.delivered_count(&second).await, 1);
    left.fixture.wait_requests(asked_before + 2).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        left.delivered_count(&body).await,
        1,
        "the first message is still in the transcript once"
    );
    let asked = left.fixture.client.requests().len();
    assert_eq!(
        asked,
        asked_before + 2,
        "each message ran one turn, and nothing ran twice"
    );
    left.fixture.finish().await;
}

/// Whether `comms`' inproc route is closed for peer ingress: a closed route
/// can be reopened, and is closed again here.
fn inproc_route_closed(comms: &Arc<dyn CoreCommsRuntime>) -> bool {
    if !comms.reopen_inproc_route() {
        return false;
    }
    assert!(comms.close_inproc_route(), "the route closes again");
    true
}

/// Whether `comms`' inproc route is open: an open route can be closed, and
/// is reopened here.
fn inproc_route_open(comms: &Arc<dyn CoreCommsRuntime>) -> bool {
    if !comms.close_inproc_route() {
        return false;
    }
    assert!(comms.reopen_inproc_route(), "the route opens again");
    true
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_to_a_member_the_readiness_bound_left_dormant_wakes_it_and_is_delivered_once()
 {
    a_peer_message_to_a_member_the_readiness_bound_left_dormant(
        "lift-peer-bound",
        crate::runtime::actor::BoundedReadinessHoldPoint::BeforeWork,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_to_a_member_whose_finished_readiness_was_cut_at_its_bound_wakes_it_and_is_delivered_once()
 {
    a_peer_message_to_a_member_the_readiness_bound_left_dormant(
        "lift-peer-bound-after-work",
        crate::runtime::actor::BoundedReadinessHoldPoint::AfterWork,
    )
    .await;
}

/// If no wake comes first: the mob is stopped and lifted again with the
/// member still dormant and its session kept. Under the default restore
/// policy the lift's plan selects no dormant member that has no work, so
/// the member is dormant after the lift as it was before the stop. Neither
/// the stop nor the lift touched its closed route: both walk live members
/// only. A peer's message then wakes it and is delivered once, not refused,
/// and the wake opens the route again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_after_a_stop_and_lift_wakes_a_member_the_readiness_bound_left_dormant() {
    let label = "lift-peer-bound-then-stop";
    let left = BoundAtLift::new(
        label,
        crate::runtime::actor::BoundedReadinessHoldPoint::BeforeWork,
    )
    .await;
    assert_eq!(
        left.residency(&left.recipient),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the bound left the recipient dormant"
    );
    assert!(
        !left
            .fixture
            .handle
            .machine_state_watch_rx
            .borrow()
            .member_boot_obligation_owed
            .contains_key(&mob_dsl::AgentIdentity::from_domain(&left.recipient)),
        "a member that was live before the stop and that the lift rebuilt owes no boot work: \
         nothing retries its wake, and its next delivery wakes it"
    );
    let built = left.comms(&left.recipient).await;
    // The slow step would finish now, and no later step is held.
    let _ = left.hold.send(true);
    tokio::time::timeout(WAIT, left.fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("stop the mob");
    left.fixture.lift().await;
    left.fixture.wait_live(&left.sender).await;

    let status = left
        .fixture
        .handle
        .member_status(&left.recipient)
        .await
        .expect("the recipient's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "the stop and the lift did not break the dormant member: {status:?}"
    );
    assert_eq!(
        left.residency(&left.recipient),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the lift's plan left the dormant member, which has no work, to its first delivery: \
         {status:?}"
    );
    assert!(
        inproc_route_closed(&built),
        "neither the stop nor the lift opened the dormant member's route"
    );

    let asked_before = left.fixture.client.requests().len();
    let body = format!("{label}-token-{}", Uuid::new_v4().simple());
    let receipt = left
        .peer_send(&body)
        .await
        .expect("the peer's send wakes the dormant member and is handed off, not refused");
    assert!(
        matches!(receipt, SendReceipt::PeerMessageSent { .. }),
        "the sender is answered that its message was sent: {receipt:?}"
    );
    assert_eq!(
        left.delivered_count(&body).await,
        1,
        "the peer's message is delivered once"
    );
    left.fixture.wait_live(&left.recipient).await;
    let bound = left.comms(&left.recipient).await;
    assert!(
        Arc::ptr_eq(&built, &bound),
        "the wake bound the session the first lift built: its comms runtime is the same one"
    );
    assert!(
        inproc_route_open(&bound),
        "the route is open again once the wake has made the member live"
    );
    left.fixture.wait_requests(asked_before + 1).await;
    left.fixture.finish().await;
}

/// The same under the eager restore policy: the lift's plan selects the
/// dormant member, the lift holds it for its readiness as it holds every
/// member it materializes, and that readiness makes the member live on the
/// session it kept. That end opens the route again too: a peer's message
/// reaches the live member and is delivered once, not refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_reaches_a_member_the_readiness_bound_left_dormant_once_a_lift_made_it_live()
{
    let label = "lift-peer-bound-then-eager-lift";
    let left = BoundAtLift::with_restore_policy(
        label,
        crate::runtime::actor::BoundedReadinessHoldPoint::BeforeWork,
        Some(crate::runtime::MemberRestorePolicy::Eager),
    )
    .await;
    assert_eq!(
        left.residency(&left.recipient),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the bound left the recipient dormant"
    );
    let built = left.comms(&left.recipient).await;
    assert!(
        inproc_route_closed(&built),
        "the recipient's inproc route is closed while the machine holds it dormant"
    );
    // The slow step would finish now, and no later step is held.
    let _ = left.hold.send(true);
    tokio::time::timeout(WAIT, left.fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("stop the mob");
    left.fixture.lift().await;
    left.fixture.wait_live(&left.recipient).await;
    left.fixture.wait_live(&left.sender).await;
    let bound = left.comms(&left.recipient).await;
    assert!(
        Arc::ptr_eq(&built, &bound),
        "the lift bound the session the first lift built: its comms runtime is the same one"
    );
    assert!(
        inproc_route_open(&bound),
        "the end that made the held member live opened its route again"
    );

    let asked_before = left.fixture.client.requests().len();
    let body = format!("{label}-token-{}", Uuid::new_v4().simple());
    let receipt = left
        .peer_send(&body)
        .await
        .expect("a peer's send reaches the member the lift made live, not refused");
    assert!(
        matches!(receipt, SendReceipt::PeerMessageSent { .. }),
        "the sender is answered that its message was sent: {receipt:?}"
    );
    assert_eq!(
        left.delivered_count(&body).await,
        1,
        "the peer's message is delivered once"
    );
    left.fixture.wait_requests(asked_before + 1).await;
    left.fixture.finish().await;
}

/// A lift that keeps one member's live actor and rebuilds another (the host
/// names another binding for that one alone): after its durable Resume it
/// runs the readiness of every live member, each step under the readiness
/// bound. What the rows of a live member's step in that pass act on: the
/// stopped mob, the kept member and its session.
struct KeptThroughLift {
    fixture: LiftFixture,
    kept: AgentIdentity,
    session: SessionId,
    mob_id: MobId,
}

impl KeptThroughLift {
    async fn stopped(label: &str) -> Self {
        let fixture = LiftFixture::with_builder(label, |builder| {
            builder.with_member_wake_retry_backoff(Duration::from_mins(10), Duration::from_mins(10))
        })
        .await;
        let kept = fixture.spawn(&format!("{label}-kept")).await;
        let rebuilt = fixture.spawn(&format!("{label}-rebuilt")).await;
        let session = fixture.session(&kept).await;
        tokio::time::timeout(WAIT, fixture.handle.stop())
            .await
            .expect("the stop answers")
            .expect("stop the mob");
        fixture
            .customizer
            .name_binding_for(&rebuilt, configured_openai_binding());
        let mob_id = fixture.handle.mob_id().clone();
        Self {
            fixture,
            kept,
            session,
            mob_id,
        }
    }

    fn left_wakeable(&self) -> u64 {
        crate::runtime::actor::readiness_bound_wakeable_for_test(&self.mob_id, &self.kept)
    }

    fn broken(&self) -> bool {
        self.fixture
            .handle
            .machine_state_watch_rx
            .borrow()
            .member_restore_failures
            .contains_key(&mob_dsl::AgentIdentity::from_domain(&self.kept))
    }

    /// Lift the mob and wait until the outcome of the kept member's step in
    /// the lift's pass is applied: it was left wakeable, or recorded broken.
    async fn lift_and_settle(&self) {
        self.fixture.lift().await;
        tokio::time::timeout(WAIT, async {
            while self.left_wakeable() == 0 && !self.broken() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the kept member's step in the lift's pass ends and its outcome is applied");
    }
}

/// A live member whose step in a lift's readiness pass outlasts the bound is
/// not broken: it is woken again, as a live member whose comms runtime is
/// gone is, and that wake binds its live session. Nothing is built: its
/// comms runtime is the one it had before the lift, and it runs a turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_member_whose_readiness_outlasts_its_bound_in_a_lifts_pass_is_woken_again_on_its_session()
 {
    let left = KeptThroughLift::stopped("lift-pass-bound").await;
    let before = left
        .fixture
        .service
        .comms_runtime(&left.session)
        .await
        .expect("the kept member's comms runtime");
    let hold = crate::runtime::actor::hold_bounded_member_readiness_for_test(
        &left.mob_id,
        &left.kept,
        0,
        crate::runtime::actor::BoundedReadinessHoldPoint::BeforeWork,
    );
    left.lift_and_settle().await;
    assert!(
        !left.broken(),
        "a readiness step that outlasts its bound never breaks the member"
    );
    assert_eq!(
        left.left_wakeable(),
        1,
        "the member's step in the pass outlasted its bound once"
    );

    // The slow step would finish now. The pass woke the member again: the
    // row asks for no wake.
    let _ = hold.send(true);
    left.fixture.wait_live(&left.kept).await;
    let after = left
        .fixture
        .service
        .comms_runtime(&left.session)
        .await
        .expect("the kept member's comms runtime");
    assert!(
        Arc::ptr_eq(&before, &after),
        "the wake bound the member's live session: its comms runtime is the same one"
    );
    left.fixture.deliver(&left.kept, "after the pass").await;
    left.fixture.finish().await;
}

/// The other half: a live member whose step in a lift's readiness pass
/// fails for a reason of its own (not the bound, and not a lost comms
/// runtime) is recorded broken, as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_live_member_whose_readiness_fails_in_a_lifts_pass_is_recorded_broken() {
    let left = KeptThroughLift::stopped("lift-pass-fault").await;
    crate::runtime::actor::fail_bounded_member_readiness_for_test(&left.mob_id, &left.kept, 0);
    left.lift_and_settle().await;
    assert!(
        left.broken(),
        "a readiness failure that is not the bound is the member's recorded failure"
    );
    assert_eq!(
        left.left_wakeable(),
        0,
        "the member was not left wakeable for it"
    );
    let status = left
        .fixture
        .handle
        .member_status(&left.kept)
        .await
        .expect("the member's status");
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|error| error.contains("injected member readiness failure")),
        "the record carries the step's own failure: {status:?}"
    );
    left.fixture.finish().await;
}
