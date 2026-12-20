#![cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
//! Member wake rows: a seated member that is not materialized in its process
//! (dormant) is woken by its first delivery, through MobMachine's wake
//! verdict and the cold restore recipe, and every refusal is typed.
//!
//! Every test runs real turn-driven members with real in-process comms over a
//! real factory, a real SQLite session store and a real head-canonical
//! SQLite runtime store. A member is made dormant inside the process with
//! `MobHandle::release_member`, so the rows do not depend on how a start
//! plans its members. The member's residency is read from the machine state
//! the actor publishes; a recording `MemberBuildPreparer` counts the builds
//! (one call per wake), and the model double records every request.

use super::*;
use crate::machines::mob_machine as mob_dsl;
use crate::runtime::{
    MemberBuildPreparation, MemberBuildPreparationRefusal, MemberBuildPrepared,
    MemberBuildPreparer, MemberBuildReport,
};

mod operation_owner_resume_rows;
mod socket_listener_rows;
mod survivor_kept_without_restart;
mod waking_endpoint_rows;

const WAIT: Duration = Duration::from_secs(30);
/// How long a test waits for a step the row says must happen soon (a stop
/// landing while a wake is held).
const STEP: Duration = Duration::from_secs(5);
/// The wake retry backoff of the build preparation retry rows: long enough
/// that a row's steps run while the retry stands, short enough to wait for
/// its timer.
const PREPARATION_RETRY: Duration = Duration::from_secs(5);

type Service = meerkat_session::PersistentSessionService<meerkat::FactoryAgentBuilder>;

/// Records every model request and holds each reply until released.
#[derive(Clone)]
struct ScriptedClient {
    requests: Arc<Mutex<Vec<meerkat_client::LlmRequest>>>,
    released: tokio::sync::watch::Sender<bool>,
    started: tokio::sync::watch::Sender<usize>,
}

impl ScriptedClient {
    fn new() -> Self {
        let (released, _) = tokio::sync::watch::channel(true);
        let (started, _) = tokio::sync::watch::channel(0);
        Self {
            requests: Arc::new(Mutex::new(Vec::new())),
            released,
            started,
        }
    }

    fn block(&self) {
        self.released.send_replace(false);
    }

    fn release(&self) {
        self.released.send_replace(true);
    }

    fn started_count(&self) -> usize {
        *self.started.borrow()
    }

    /// Wait until `count` model requests have started.
    async fn wait_started(&self, count: usize) {
        let mut started = self.started.subscribe();
        tokio::time::timeout(WAIT, started.wait_for(|seen| *seen >= count))
            .await
            .expect("the model request starts")
            .expect("started channel open");
    }

    /// The tools, in request order, of the first recorded model request
    /// that mentions `token`.
    fn tools_of_request_mentioning(&self, token: &str) -> Vec<String> {
        self.requests
            .lock()
            .expect("recorded requests")
            .iter()
            .find(|request| format!("{:?}", request.messages).contains(token))
            .map(|request| {
                request
                    .tools
                    .iter()
                    .map(|tool| tool.name.as_str().to_string())
                    .collect()
            })
            .expect("a model request mentions the token")
    }

    /// How many recorded model requests mention every token of `tokens`.
    fn requests_mentioning_all(&self, tokens: &[&str]) -> usize {
        self.requests
            .lock()
            .expect("recorded requests")
            .iter()
            .filter(|request| {
                let messages = format!("{:?}", request.messages);
                tokens.iter().all(|token| messages.contains(token))
            })
            .count()
    }

    /// How many recorded model requests mention `token` anywhere.
    fn requests_mentioning(&self, token: &str) -> usize {
        self.requests
            .lock()
            .expect("recorded requests")
            .iter()
            .filter(|request| format!("{:?}", request.messages).contains(token))
            .count()
    }
}

#[async_trait]
impl meerkat_client::LlmClient for ScriptedClient {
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
        let sequence = {
            let mut requests = self.requests.lock().expect("record actual request");
            requests.push(request.clone());
            requests.len()
        };
        self.started.send_replace(sequence);
        let mut released = self.released.subscribe();
        Box::pin(async_stream::try_stream! {
            while !*released.borrow_and_update() {
                if released.changed().await.is_err() {
                    break;
                }
            }
            yield meerkat_client::LlmEvent::TextDelta {
                delta: format!("answer-{sequence}"),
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

/// What the recording preparer answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreparerAnswer {
    Prepared,
    Retryable,
    Final,
    /// Read the member's identity management through the handle Core hands
    /// the preparer, as a host that checks who manages an identity before it
    /// builds it: prepared once the read answers, retryable when it is
    /// refused.
    ReadsIdentityManagement,
}

/// One `prepare_member_build` call, as the preparer saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PreparedBuild {
    identity: AgentIdentity,
    session_id: SessionId,
    wired_peers: BTreeSet<AgentIdentity>,
}

/// Records every build preparation and build report; can hold a build at
/// its preparation until the test opens the gate.
struct RecordingPreparer {
    answer: Mutex<PreparerAnswer>,
    prepared: Mutex<Vec<PreparedBuild>>,
    built: Mutex<Vec<MemberBuildReport>>,
    /// Each identity management read a preparation made, as it answered.
    management_reads: Mutex<Vec<Result<crate::MemberIdentityManagement, String>>>,
    /// Open (`true`) lets a preparation answer; closed holds it.
    gate: tokio::sync::watch::Sender<bool>,
    /// Preparations that reached the gate.
    entered: tokio::sync::watch::Sender<usize>,
    /// While set, every preparation that passed the gate waits for one step
    /// ([`Self::let_one_preparation_go`]).
    stepping: std::sync::atomic::AtomicBool,
    /// One permit lets one stepped preparation go on.
    steps: tokio::sync::Semaphore,
}

impl RecordingPreparer {
    fn new() -> Self {
        let (gate, _) = tokio::sync::watch::channel(true);
        let (entered, _) = tokio::sync::watch::channel(0);
        Self {
            answer: Mutex::new(PreparerAnswer::Prepared),
            prepared: Mutex::new(Vec::new()),
            built: Mutex::new(Vec::new()),
            management_reads: Mutex::new(Vec::new()),
            gate,
            entered,
            stepping: std::sync::atomic::AtomicBool::new(false),
            steps: tokio::sync::Semaphore::new(0),
        }
    }

    fn answer_with(&self, answer: PreparerAnswer) {
        *self.answer.lock().expect("preparer answer") = answer;
    }

    fn prepared(&self) -> Vec<PreparedBuild> {
        self.prepared.lock().expect("preparations").clone()
    }

    fn prepared_count(&self) -> usize {
        self.prepared.lock().expect("preparations").len()
    }

    fn built(&self) -> Vec<MemberBuildReport> {
        self.built.lock().expect("build reports").clone()
    }

    fn management_reads(&self) -> Vec<Result<crate::MemberIdentityManagement, String>> {
        self.management_reads
            .lock()
            .expect("identity management reads")
            .clone()
    }

    fn close_gate(&self) {
        self.gate.send_replace(false);
    }

    fn open_gate(&self) {
        self.gate.send_replace(true);
    }

    /// Hold every build preparation, once it is asked, until the test lets
    /// it go with [`Self::let_one_preparation_go`].
    fn step_preparations(&self) {
        self.stepping.store(true, Ordering::SeqCst);
    }

    /// Let one held preparation go on.
    fn let_one_preparation_go(&self) {
        self.steps.add_permits(1);
    }

    /// Stop holding preparations. None is held when a row calls this.
    fn stop_stepping(&self) {
        self.stepping.store(false, Ordering::SeqCst);
    }

    /// How many preparations were asked so far.
    fn entered_count(&self) -> usize {
        *self.entered.borrow()
    }

    async fn wait_entered(&self, count: usize) {
        let mut entered = self.entered.subscribe();
        tokio::time::timeout(WAIT, entered.wait_for(|seen| *seen >= count))
            .await
            .expect("the build preparation is asked")
            .expect("entered channel open");
    }

    /// Wait until `count` build reports arrived (they are delivered off the
    /// actor after the wake answered).
    async fn wait_built(&self, count: usize) {
        tokio::time::timeout(WAIT, async {
            while self.built.lock().expect("build reports").len() < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the build is reported");
    }
}

#[async_trait]
impl MemberBuildPreparer for RecordingPreparer {
    async fn prepare_member_build(
        &self,
        request: MemberBuildPreparation,
    ) -> Result<MemberBuildPrepared, MemberBuildPreparationRefusal> {
        self.prepared
            .lock()
            .expect("preparations")
            .push(PreparedBuild {
                identity: request.agent_identity.clone(),
                session_id: request.session_id.clone(),
                wired_peers: request.wired_peers.clone(),
            });
        self.entered.send_modify(|entered| *entered += 1);
        let mut gate = self.gate.subscribe();
        while !*gate.borrow_and_update() {
            if gate.changed().await.is_err() {
                break;
            }
        }
        if self.stepping.load(Ordering::SeqCst)
            && let Ok(step) = self.steps.acquire().await
        {
            step.forget();
        }
        let answer = *self.answer.lock().expect("preparer answer");
        match answer {
            PreparerAnswer::Prepared => Ok(MemberBuildPrepared::Prepared),
            PreparerAnswer::Retryable => Err(MemberBuildPreparationRefusal::Retryable {
                reason: "the host is not ready for this member yet".to_string(),
            }),
            PreparerAnswer::Final => Err(MemberBuildPreparationRefusal::Final {
                reason: "the host refuses to build this member".to_string(),
            }),
            PreparerAnswer::ReadsIdentityManagement => {
                let read = request
                    .handle
                    .identity_management(&request.agent_identity)
                    .await
                    .map_err(|error| error.to_string());
                self.management_reads
                    .lock()
                    .expect("identity management reads")
                    .push(read.clone());
                match read {
                    Ok(_) => Ok(MemberBuildPrepared::Prepared),
                    Err(error) => Err(MemberBuildPreparationRefusal::Retryable {
                        reason: format!(
                            "the member's identity management could not be read: {error}"
                        ),
                    }),
                }
            }
        }
    }

    async fn member_built(&self, report: MemberBuildReport) {
        self.built.lock().expect("build reports").push(report);
    }
}

/// A customizer whose resume answer is versioned: every resume records the
/// version it customized the member with. With overlay tools set, every
/// answer carries them as the member's external tools, each answer in
/// another order, as a host may return them.
struct VersionedCustomizer {
    version: AtomicU64,
    resumes: Mutex<Vec<(AgentIdentity, SessionId, u64)>>,
    overlay_tools: Mutex<Vec<&'static str>>,
    overlay_answers: AtomicU64,
    /// The auth binding every answer names, when set.
    auth_binding: Mutex<Option<meerkat_core::AuthBindingRef>>,
}

impl VersionedCustomizer {
    fn new() -> Self {
        Self {
            version: AtomicU64::new(1),
            resumes: Mutex::new(Vec::new()),
            overlay_tools: Mutex::new(Vec::new()),
            overlay_answers: AtomicU64::new(0),
            auth_binding: Mutex::new(None),
        }
    }

    fn set_auth_binding(&self, binding: meerkat_core::AuthBindingRef) {
        *self.auth_binding.lock().expect("auth binding") = Some(binding);
    }

    fn set_overlay_tools(&self, names: &[&'static str]) {
        *self.overlay_tools.lock().expect("overlay tools") = names.to_vec();
    }

    fn set_version(&self, version: u64) {
        self.version.store(version, Ordering::SeqCst);
    }

    fn resumes(&self) -> Vec<(AgentIdentity, SessionId, u64)> {
        self.resumes.lock().expect("resumes").clone()
    }
}

impl SpawnMemberCustomizer for VersionedCustomizer {
    fn customize_spawn(
        &self,
        _ctx: &SpawnCustomizationContext,
        spec: &mut SpawnMemberSpec,
    ) -> Result<(), MobError> {
        if let Some(binding) = self.auth_binding.lock().expect("auth binding").clone() {
            spec.auth_binding = Some(binding);
        }
        let mut names = self.overlay_tools.lock().expect("overlay tools").clone();
        if !names.is_empty() {
            let answer = self.overlay_answers.fetch_add(1, Ordering::SeqCst);
            let shift = usize::try_from(answer).unwrap_or(0) % names.len();
            names.rotate_left(shift);
            spec.external_tools = Some(Arc::new(FixedOverlayTools(names)));
        }
        Ok(())
    }

    fn customize_resume(
        &self,
        ctx: &SpawnCustomizationContext,
        durable: &ResumedMemberView,
        spec: &mut SpawnMemberSpec,
    ) -> Result<(), MobError> {
        self.resumes.lock().expect("resumes").push((
            spec.identity.clone(),
            durable.session_id.clone(),
            self.version.load(Ordering::SeqCst),
        ));
        self.customize_spawn(ctx, spec)
    }
}

fn wake_rows_definition(label: &str) -> MobDefinition {
    let mut definition = with_unique_mob_id(sample_definition(), label);
    let worker = definition
        .profiles
        .get_mut(&ProfileName::from("worker"))
        .and_then(ProfileBinding::as_inline_mut)
        .expect("inline worker");
    worker.model = "gpt-5.5".to_string();
    worker.runtime_mode = crate::MobRuntimeMode::TurnDriven;
    worker.tools = ToolConfig {
        comms: true,
        ..ToolConfig::default()
    };
    definition
}

struct WakeFixture {
    _root: tempfile::TempDir,
    handle: MobHandle,
    service: Arc<Service>,
    client: ScriptedClient,
    preparer: Arc<RecordingPreparer>,
    customizer: Arc<VersionedCustomizer>,
}

impl WakeFixture {
    async fn new(label: &str) -> Self {
        Self::new_with_config(label, |_| {}).await
    }

    /// [`Self::new`], with `configure` applied to the factory's config.
    async fn new_with_config(label: &str, configure: impl FnOnce(&mut meerkat::Config)) -> Self {
        Self::new_with(label, configure, |_| {}).await
    }

    /// [`Self::new_with_config`], with `edit` applied to the mob's definition.
    async fn new_with(
        label: &str,
        configure: impl FnOnce(&mut meerkat::Config),
        edit: impl FnOnce(&mut MobDefinition),
    ) -> Self {
        Self::build(label, configure, edit, false).await
    }

    /// [`Self::new`], for a mob that seats members Dormant (the declared
    /// apply, `seat_dormant_members`): it reads its members' comms identities
    /// under the factory's own session comms identity root.
    async fn with_member_seats(label: &str) -> Self {
        Self::build(label, |_| {}, |_| {}, true).await
    }

    /// [`Self::new`], with the mob's wake retry backoff (the owed-boot retry
    /// and the build preparation retry) at `initial`, doubling up to `max`.
    async fn with_wake_retry_backoff(label: &str, initial: Duration, max: Duration) -> Self {
        Self::build_with_backoff(label, |_| {}, |_| {}, false, Some((initial, max))).await
    }

    async fn build(
        label: &str,
        configure: impl FnOnce(&mut meerkat::Config),
        edit: impl FnOnce(&mut MobDefinition),
        member_seats: bool,
    ) -> Self {
        Self::build_with_backoff(label, configure, edit, member_seats, None).await
    }

    async fn build_with_backoff(
        label: &str,
        configure: impl FnOnce(&mut meerkat::Config),
        edit: impl FnOnce(&mut MobDefinition),
        member_seats: bool,
        wake_retry_backoff: Option<(Duration, Duration)>,
    ) -> Self {
        Self::build_with_storage(
            label,
            configure,
            edit,
            member_seats,
            wake_retry_backoff,
            MobStorage::in_memory(),
        )
        .await
    }

    /// [`Self::build_with_backoff`], over `storage` (a row that injects a
    /// journal fault brings its own event store).
    async fn build_with_storage(
        label: &str,
        configure: impl FnOnce(&mut meerkat::Config),
        edit: impl FnOnce(&mut MobDefinition),
        member_seats: bool,
        wake_retry_backoff: Option<(Duration, Duration)>,
        storage: MobStorage,
    ) -> Self {
        Self::build_with_runtime_store(
            label,
            configure,
            edit,
            member_seats,
            wake_retry_backoff,
            storage,
            |store| store,
        )
        .await
    }

    /// [`Self::new`], for a mob whose workers have the WorkGraph tools of
    /// the mob's realm in `host_workgraph`'s store, with the mob's wake
    /// retry backoff when one is given.
    async fn with_workgraph(
        label: &str,
        host_workgraph: meerkat::WorkGraphService,
        wake_retry_backoff: Option<(Duration, Duration)>,
    ) -> Self {
        Self::build_with_storage_and_workgraph(
            label,
            |_| {},
            |definition| {
                definition
                    .profiles
                    .get_mut(&ProfileName::from("worker"))
                    .and_then(ProfileBinding::as_inline_mut)
                    .expect("inline worker")
                    .tools
                    .workgraph = true;
            },
            false,
            wake_retry_backoff,
            MobStorage::in_memory(),
            Some(host_workgraph),
            |store| store,
            |builder| builder,
        )
        .await
    }

    /// [`Self::build_with_storage`], with the realm's runtime store passed
    /// through `wrap` (a row that injects a runtime store fault wraps it and
    /// keeps the wrapper).
    async fn build_with_runtime_store(
        label: &str,
        configure: impl FnOnce(&mut meerkat::Config),
        edit: impl FnOnce(&mut MobDefinition),
        member_seats: bool,
        wake_retry_backoff: Option<(Duration, Duration)>,
        storage: MobStorage,
        wrap: impl FnOnce(
            Arc<dyn meerkat_runtime::RuntimeStore>,
        ) -> Arc<dyn meerkat_runtime::RuntimeStore>,
    ) -> Self {
        Self::build_with_storage_and_workgraph(
            label,
            configure,
            edit,
            member_seats,
            wake_retry_backoff,
            storage,
            None,
            wrap,
            |builder| builder,
        )
        .await
    }

    /// [`Self::build_with_runtime_store`], with the host's WorkGraph service
    /// the mob is given (none: the mob has no WorkGraph).
    #[allow(clippy::too_many_arguments)]
    async fn build_with_storage_and_workgraph(
        label: &str,
        configure: impl FnOnce(&mut meerkat::Config),
        edit: impl FnOnce(&mut MobDefinition),
        member_seats: bool,
        wake_retry_backoff: Option<(Duration, Duration)>,
        storage: MobStorage,
        host_workgraph: Option<meerkat::WorkGraphService>,
        wrap: impl FnOnce(
            Arc<dyn meerkat_runtime::RuntimeStore>,
        ) -> Arc<dyn meerkat_runtime::RuntimeStore>,
        configure_mob: impl FnOnce(MobBuilder) -> MobBuilder,
    ) -> Self {
        let root = tempfile::Builder::new()
            .prefix("meerkat-member-wake-")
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
        configure(&mut config);
        let client = ScriptedClient::new();
        let mut builder = meerkat::FactoryAgentBuilder::new(factory, config);
        builder.default_llm_client = Some(Arc::new(client.clone()));
        let db = root_path.join("realm.db");
        let session_store =
            Arc::new(meerkat_store::SqliteSessionStore::open(&db).expect("session store"));
        builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
            session_store.clone(),
        )));
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = wrap(Arc::new(
            meerkat_runtime::SqliteRuntimeStore::new_head_canonical(&db)
                .expect("head-canonical runtime store"),
        ));
        let service = Arc::new(Service::new(
            builder,
            16,
            session_store,
            runtime_store,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        ));
        let preparer = Arc::new(RecordingPreparer::new());
        let customizer = Arc::new(VersionedCustomizer::new());
        let mut definition = wake_rows_definition(label);
        edit(&mut definition);
        let mut mob = MobBuilder::new(definition, storage)
            .with_session_service(service.clone())
            .with_default_llm_client(Arc::new(client.clone()))
            .with_member_build_preparer(preparer.clone())
            .with_spawn_member_customizer(customizer.clone())
            .with_workgraph_service(host_workgraph);
        if let Some((initial, max)) = wake_retry_backoff {
            mob = mob.with_member_wake_retry_backoff(initial, max);
        }
        if member_seats {
            mob = mob.with_member_comms_identity_root(
                meerkat::canonical_session_comms_identity_root(Some(&root_path.join("config")))
                    .expect("the factory's session comms identity root"),
            );
        }
        let handle = configure_mob(mob).create().await.expect("create the mob");
        Self {
            _root: root,
            handle,
            service,
            client,
            preparer,
            customizer,
        }
    }

    /// Spawn one durable turn-driven worker. Identities are unique per test:
    /// comms routes are process-wide.
    /// The member returned is Live and its registration's binding landed
    /// (MobMachine recorded the registration's epoch), so it can be released.
    async fn spawn(&self, label: &str) -> AgentIdentity {
        let identity = AgentIdentity::from(format!("{label}-{}", Uuid::new_v4().simple()));
        let identity = self.spawn_as(identity).await;
        self.wait_binding_landed(&identity).await;
        identity
    }

    /// Wait until MobMachine recorded the epoch of `identity`'s registration
    /// (the routed binding landed).
    async fn wait_binding_landed(&self, identity: &AgentIdentity) {
        let key = mob_dsl::AgentIdentity::from_domain(identity);
        let mut state = self.handle.machine_state_watch_rx.clone();
        let landed = tokio::time::timeout(
            WAIT,
            state.wait_for(|state| {
                state
                    .member_materialization_epoch
                    .get(&key)
                    .is_some_and(Option::is_some)
            }),
        )
        .await;
        assert!(
            matches!(landed, Ok(Ok(_))),
            "the binding of member {identity}'s registration never landed"
        );
    }

    /// Spawn `identity` and wait until it is Live (its binding may still be
    /// in flight).
    async fn spawn_as(&self, identity: AgentIdentity) -> AgentIdentity {
        let mut spec = SpawnMemberSpec::new("worker", identity.clone());
        spec.continuity_intent = SpawnContinuityIntent::DurableIdentity {
            continuity_key: identity.to_string(),
        };
        tokio::time::timeout(WAIT, self.handle.spawn_spec(spec))
            .await
            .expect("the spawn answers")
            .expect("spawn the worker");
        self.wait_residency(&identity, Some(mob_dsl::MemberMaterializationPhase::Live))
            .await;
        identity
    }

    async fn wire(&self, a: &AgentIdentity, b: &AgentIdentity) {
        tokio::time::timeout(WAIT, self.handle.wire(a.clone(), b.clone()))
            .await
            .expect("the wire answers")
            .expect("wire the members");
    }

    fn residency(&self, identity: &AgentIdentity) -> Option<mob_dsl::MemberMaterializationPhase> {
        self.handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&mob_dsl::AgentIdentity::from_domain(identity))
            .copied()
    }

    /// The host preparation MobMachine records `identity` owing.
    fn host_preparation(&self, identity: &AgentIdentity) -> Option<mob_dsl::HostPreparationCause> {
        self.handle
            .machine_state_watch_rx
            .borrow()
            .member_host_preparation_causes
            .get(&mob_dsl::AgentIdentity::from_domain(identity))
            .copied()
    }

    /// Wait until MobMachine records `identity` owing `expected`.
    async fn wait_host_preparation(
        &self,
        identity: &AgentIdentity,
        expected: Option<mob_dsl::HostPreparationCause>,
    ) {
        let key = mob_dsl::AgentIdentity::from_domain(identity);
        let mut state = self.handle.machine_state_watch_rx.clone();
        let reached = tokio::time::timeout(
            WAIT,
            state.wait_for(|state| {
                state.member_host_preparation_causes.get(&key).copied() == expected
            }),
        )
        .await;
        assert!(
            matches!(reached, Ok(Ok(_))),
            "member {identity} never owed host preparation {expected:?}; it owes {:?}",
            self.host_preparation(identity)
        );
    }

    async fn wait_residency(
        &self,
        identity: &AgentIdentity,
        expected: Option<mob_dsl::MemberMaterializationPhase>,
    ) {
        let key = mob_dsl::AgentIdentity::from_domain(identity);
        let mut state = self.handle.machine_state_watch_rx.clone();
        let reached = tokio::time::timeout(
            WAIT,
            state.wait_for(|state| state.member_materialization.get(&key).copied() == expected),
        )
        .await;
        assert!(
            matches!(reached, Ok(Ok(_))),
            "member {identity} never reached residency {expected:?}; it is {:?}",
            self.residency(identity)
        );
    }

    async fn session(&self, identity: &AgentIdentity) -> SessionId {
        self.handle
            .resolve_bridge_session_id(identity)
            .await
            .expect("a session-bound member")
    }

    async fn entry(&self, identity: &AgentIdentity) -> RosterEntry {
        self.handle
            .get_member(identity)
            .await
            .expect("roster read")
            .expect("a seated member")
    }

    /// Release a quiescent member and wait until MobMachine holds it
    /// Dormant (the runtime's unregister reaches the mob through the
    /// composition release).
    async fn release(&self, identity: &AgentIdentity) {
        tokio::time::timeout(WAIT, self.handle.release_member(identity))
            .await
            .expect("the release answers")
            .expect("release a quiescent member");
        self.wait_residency(identity, Some(mob_dsl::MemberMaterializationPhase::Dormant))
            .await;
        let session = self.session(identity).await;
        assert!(
            !MobSessionService::live_session_actor_registered(&*self.service, &session)
                .await
                .unwrap_or(false),
            "a released member keeps no live session actor"
        );
    }

    async fn ensure_live(&self, identity: &AgentIdentity) -> Result<(), MobError> {
        tokio::time::timeout(WAIT, self.handle.ensure_member_live(identity))
            .await
            .expect("the wake answers")
    }

    async fn comms(&self, identity: &AgentIdentity) -> Arc<dyn CoreCommsRuntime> {
        let session = self.session(identity).await;
        self.service
            .comms_runtime(&session)
            .await
            .expect("a live member's comms runtime")
    }

    fn comms_name(&self, identity: &AgentIdentity) -> String {
        super::actor::render_member_comms_name(
            self.handle.mob_id().as_str(),
            "worker",
            identity.as_str(),
        )
        .expect("member comms name")
    }

    /// Whether `from`'s own comms runtime lists `to` among its peers: the
    /// wire from `from` to `to` is realized on `from`'s side.
    async fn lists_peer(&self, from: &AgentIdentity, to: &AgentIdentity) -> bool {
        let name = self.comms_name(to);
        self.comms(from)
            .await
            .peers()
            .await
            .iter()
            .any(|entry| entry.name.as_str() == name)
    }

    /// A raw peer message from `from`'s own comms runtime to `to`, outside
    /// the mob's peer-message API (which refuses a broken or stopped
    /// recipient itself before any send).
    async fn raw_peer_send(
        &self,
        from: &AgentIdentity,
        to: &AgentIdentity,
        body: &str,
    ) -> Result<SendReceipt, SendError> {
        let comms = self.comms(from).await;
        let route = test_peer_route(&*comms, &self.comms_name(to)).await;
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

    async fn transcript(&self, session: &SessionId) -> String {
        let page = SessionServiceHistoryExt::read_history(
            self.service.as_ref(),
            session,
            meerkat_core::service::SessionHistoryQuery {
                offset: 0,
                limit: None,
            },
        )
        .await
        .expect("read the transcript");
        serde_json::to_string(&page.messages).expect("transcript json")
    }

    /// Wait until `identity`'s durable transcript holds `token`, then
    /// answer how many times it holds it.
    async fn delivered_count(&self, identity: &AgentIdentity, token: &str) -> usize {
        let session = self.session(identity).await;
        tokio::time::timeout(WAIT, async {
            loop {
                if self.transcript(&session).await.contains(token) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the message reaches the member's transcript");
        self.transcript(&session).await.matches(token).count()
    }

    /// Run one host turn on `identity` with `handling_mode` and wait for it.
    async fn host_turn(&self, identity: &AgentIdentity, text: &str, handling_mode: HandlingMode) {
        let entry = self.entry(identity).await;
        let turn = tokio::time::timeout(
            WAIT,
            self.handle.start_work_with_mode(
                entry.agent_runtime_id,
                entry.fence_token,
                WorkRef::new(),
                WorkSpec::new(text, WorkOrigin::Internal),
                handling_mode,
            ),
        )
        .await
        .expect("the delivery is admitted in time")
        .expect("the delivery is admitted");
        tokio::time::timeout(WAIT, turn.wait())
            .await
            .expect("the turn finishes")
            .expect("the turn succeeds");
    }

    async fn finish(self) {
        self.client.release();
        self.preparer.open_gate();
        let _ = tokio::time::timeout(WAIT, self.handle.shutdown()).await;
    }
}

/// Whether `woken` is the typed wake refusal for a build preparation the
/// host asked to retry ([`crate::MemberWakeRefusal::BuildPreparationRetry`]),
/// whose token on the wire is `host_preparation_pending`.
pub(super) fn refused_for_build_preparation_retry(woken: &Result<(), MobError>) -> bool {
    matches!(
        woken,
        Err(MobError::MemberWakeRefused {
            refusal: refusal @ crate::MemberWakeRefusal::BuildPreparationRetry,
            ..
        }) if refusal.as_str() == "host_preparation_pending"
    )
}

fn token(label: &str) -> String {
    format!("{label}-token-{}", Uuid::new_v4().simple())
}

/// A peer message to a released member wakes it once and is delivered once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_wakes_a_released_member_once_and_is_delivered_once() {
    let fixture = WakeFixture::new("wake-r1").await;
    let sender = fixture.spawn("r1-sender").await;
    let recipient = fixture.spawn("r1-recipient").await;
    fixture.wire(&sender, &recipient).await;
    fixture.release(&recipient).await;

    let body = token("r1");
    let receipt = tokio::time::timeout(
        WAIT,
        fixture.handle.send_peer_message(
            sender.clone(),
            recipient.clone(),
            body.as_str(),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the send answers")
    .expect("the dormant recipient is woken and the message handed off");
    assert_eq!(receipt.to, recipient);

    assert_eq!(fixture.delivered_count(&recipient, &body).await, 1);
    fixture
        .wait_residency(&recipient, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    assert_eq!(
        fixture.preparer.prepared_count(),
        1,
        "one wake builds the member once"
    );
    fixture.finish().await;
}

/// A same-session successor (`respawn_member` with no wake) is seated
/// Dormant on the member's own session with the member's edges kept: a peer
/// message over the kept edge wakes it once and is delivered into its
/// session once, and the woken successor's reply over the same edge is
/// delivered into the peer's session once.
///
/// RED: let the same-session terminal drop the member's edges (or publish
/// no wake route for its successor): the peer's message to the Dormant
/// successor is refused, or never reaches its session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_wakes_a_same_session_successor_over_its_kept_edge() {
    let fixture = WakeFixture::new("wake-same-session-successor").await;
    let peer = fixture.spawn("successor-peer").await;
    let member = fixture.spawn("successor-member").await;
    fixture.wire(&peer, &member).await;
    let session = fixture.session(&member).await;
    let generation = fixture.entry(&member).await.generation;
    let receipt = tokio::time::timeout(
        WAIT,
        fixture
            .handle
            .respawn_member(member.clone(), crate::runtime::MemberRespawn::new()),
    )
    .await
    .expect("the respawn answers")
    .expect("the member is respawned on its own session");
    assert_eq!(receipt.identity, member);
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Dormant))
        .await;
    assert_eq!(
        fixture.session(&member).await,
        session,
        "the successor keeps the member's session"
    );
    assert_ne!(
        fixture.entry(&member).await.generation,
        generation,
        "the successor is the member's next incarnation"
    );
    let prepared_before = fixture.preparer.prepared_count();

    let body = token("to-successor");
    tokio::time::timeout(
        WAIT,
        fixture.handle.send_peer_message(
            peer.clone(),
            member.clone(),
            body.as_str(),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the send answers")
    .expect("the kept edge carries the message to the Dormant successor");
    assert_eq!(fixture.delivered_count(&member, &body).await, 1);
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    assert_eq!(
        fixture.preparer.prepared_count(),
        prepared_before + 1,
        "one wake builds the successor once"
    );

    let reply = token("from-successor");
    tokio::time::timeout(
        WAIT,
        fixture
            .handle
            .send_peer_message(member, peer.clone(), reply.as_str(), HandlingMode::Queue),
    )
    .await
    .expect("the send answers")
    .expect("the kept edge carries the successor's reply");
    assert_eq!(fixture.delivered_count(&peer, &reply).await, 1);
    fixture.finish().await;
}

/// Two peers messaging one released member share one wake.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_peers_messaging_one_released_member_share_one_wake() {
    let fixture = WakeFixture::new("wake-r2").await;
    let first = fixture.spawn("r2-first").await;
    let second = fixture.spawn("r2-second").await;
    let recipient = fixture.spawn("r2-recipient").await;
    fixture.wire(&first, &recipient).await;
    fixture.wire(&second, &recipient).await;
    fixture.release(&recipient).await;

    let first_body = token("r2-first");
    let second_body = token("r2-second");
    let (first_sent, second_sent) = tokio::join!(
        fixture.handle.send_peer_message(
            first.clone(),
            recipient.clone(),
            first_body.as_str(),
            HandlingMode::Queue,
        ),
        fixture.handle.send_peer_message(
            second.clone(),
            recipient.clone(),
            second_body.as_str(),
            HandlingMode::Queue,
        ),
    );
    first_sent.expect("the first sender gets its receipt");
    second_sent.expect("the second sender gets its receipt");

    assert_eq!(fixture.delivered_count(&recipient, &first_body).await, 1);
    assert_eq!(fixture.delivered_count(&recipient, &second_body).await, 1);
    assert_eq!(
        fixture.preparer.prepared_count(),
        1,
        "concurrent senders join one wake"
    );
    fixture.finish().await;
}

/// A peer message to a fresh seat wakes it once and is delivered once. A
/// fresh seat (`seat_dormant_members`) is a member seated Dormant on a
/// session no build has created, never materialized: its seat recorded its
/// endpoint from the key pair its first build loads and published its wake
/// route under that key, and the live peer wired to it trusts that
/// endpoint. A message through the mob's peer-message API, and one from the
/// peer's own comms runtime addressed by the seat's comms name (as the
/// peer's comms tools address it), each wakes its seat once (the wake
/// creates the seat's session) and is delivered into it once; neither is
/// answered `PeerNotFound`.
///
/// RED: publish no inproc wake route (drop the `publish_wake_route` call in
/// `MobActor::publish_member_wake_route`): both sends find no route and are
/// refused `PeerNotFound`, and the seats stay Dormant.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_wakes_a_fresh_seat_once_and_is_delivered_once() {
    let fixture = WakeFixture::with_member_seats("wake-fresh-seat").await;
    let sender = fixture.spawn("fresh-seat-sender").await;
    let seats = ["fresh-seat-api", "fresh-seat-comms"]
        .map(|label| AgentIdentity::from(format!("{label}-{}", Uuid::new_v4().simple())));
    let outcomes = tokio::time::timeout(
        WAIT,
        fixture.handle.seat_dormant_members(
            seats
                .iter()
                .map(|seat| SpawnMemberSpec::new("worker", seat.clone()))
                .collect(),
        ),
    )
    .await
    .expect("the seat answers")
    .expect("the seat commits");
    assert!(
        outcomes
            .iter()
            .all(|outcome| matches!(outcome, crate::runtime::DormantSeatOutcome::Seated { .. })),
        "every spec is seated: {outcomes:?}"
    );
    for seat in &seats {
        fixture.wire(&sender, seat).await;
        assert_eq!(
            fixture.residency(seat),
            Some(mob_dsl::MemberMaterializationPhase::Dormant),
            "{seat} stays Dormant until its first delivery"
        );
        assert!(
            crate::runtime::boot_plan::domain_member_seat_session_unborn(
                &fixture.handle.machine_state_watch_rx.borrow(),
                seat,
            ),
            "{seat} was never materialized: its session is unborn"
        );
    }
    let [through_api, through_comms] = &seats;

    let api_body = token("fresh-seat-api");
    let receipt = tokio::time::timeout(
        WAIT,
        fixture.handle.send_peer_message(
            sender.clone(),
            through_api.clone(),
            api_body.as_str(),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the send answers")
    .expect("the fresh seat is woken and the message handed off");
    assert_eq!(&receipt.to, through_api);

    let comms_body = token("fresh-seat-comms");
    let sent = fixture
        .raw_peer_send(&sender, through_comms, &comms_body)
        .await;
    assert!(
        matches!(sent, Ok(SendReceipt::PeerMessageSent { .. })),
        "the peer's own send wakes the fresh seat and hands the message off, never \
         PeerNotFound: {sent:?}"
    );

    for (seat, body) in [(through_api, &api_body), (through_comms, &comms_body)] {
        assert_eq!(fixture.delivered_count(seat, body).await, 1, "{seat}");
        fixture
            .wait_residency(seat, Some(mob_dsl::MemberMaterializationPhase::Live))
            .await;
        let builds = fixture
            .preparer
            .prepared()
            .into_iter()
            .filter(|build| &build.identity == seat)
            .count();
        assert_eq!(builds, 1, "one wake builds {seat} once");
    }
    fixture.finish().await;
}

/// A final build preparation refusal breaks the member, and a broken member
/// answers peers typed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_final_preparation_refusal_breaks_the_member_and_peers_get_member_broken() {
    let fixture = WakeFixture::new("wake-r4").await;
    let sender = fixture.spawn("r4-sender").await;
    let recipient = fixture.spawn("r4-recipient").await;
    fixture.wire(&sender, &recipient).await;
    fixture.release(&recipient).await;

    fixture.preparer.answer_with(PreparerAnswer::Final);
    let refused = fixture.ensure_live(&recipient).await;
    assert!(
        matches!(refused, Err(MobError::MemberRestoreFailed { ref member_id, .. }) if member_id == &recipient),
        "a final refusal records the member broken, typed: {refused:?}"
    );
    assert_eq!(
        fixture.residency(&recipient),
        None,
        "a broken member holds no residency phase"
    );
    assert!(
        fixture
            .handle
            .get_member(&recipient)
            .await
            .expect("roster read")
            .is_some(),
        "a broken member stays seated"
    );

    let sent = fixture
        .raw_peer_send(&sender, &recipient, &token("r4"))
        .await;
    assert!(
        matches!(
            sent,
            Err(SendError::PeerWakeRefused {
                refusal: meerkat_core::comms::PeerWakeRefusal::MemberBroken { .. },
                ..
            })
        ),
        "a peer message to a broken member is refused member_broken, never PeerNotFound: {sent:?}"
    );
    fixture.finish().await;
}

/// Reads of a released member never wake it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reads_of_a_released_member_never_wake_it() {
    let fixture = WakeFixture::new("wake-r26").await;
    let member = fixture.spawn("r26-member").await;
    fixture.release(&member).await;

    let _ = fixture.handle.list_members().await;
    let _ = fixture.handle.roster().await;
    let _ = fixture.entry(&member).await;
    let _ = fixture.handle.member_status(&member).await;
    let _ = fixture.session(&member).await;

    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "reads leave the member dormant"
    );
    assert_eq!(fixture.preparer.prepared_count(), 0, "no read builds it");
    fixture.finish().await;
}

/// `MobHandle::member_unmaterialized` reads the member's residency from the
/// machine state the actor publishes, with no command: a released member
/// reads unmaterialized. A subscription to its agent events opens meanwhile
/// with nothing to attach to yet (no actor, no epoch); neither the read nor
/// the subscription wakes it. While its wake is held at the build
/// preparer's gate the member is Waking, still reads unmaterialized, and the
/// subscription has delivered nothing. The end of the wake changes the
/// machine state, after which the member reads materialized and the
/// subscription attaches to the woken actor from its first retained event,
/// so the turn it then runs is read from its `RunStarted`, and the
/// subscription names the woken actor's sequence space. A subscription made
/// after the wake replays the same turn. An identity the mob does not seat
/// reads materialized: there is no wake to wait for.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_released_member_reads_unmaterialized_until_its_wake_and_a_subscription_attaches_at_it() {
    let fixture = WakeFixture::new("wake-unmaterialized").await;
    let member = fixture.spawn("unmaterialized-member").await;
    assert!(
        !fixture.handle.member_unmaterialized(&member),
        "a live member"
    );
    fixture.release(&member).await;
    assert!(
        fixture.handle.member_unmaterialized(&member),
        "a released member"
    );
    let early = fixture
        .handle
        .subscribe_agent_events_from(&member, meerkat_core::comms::SessionEventCursor::Earliest)
        .await
        .expect("a released member's agent events subscribe");
    assert!(
        early.actor.is_none() && early.epoch.is_none(),
        "nothing is attached before the wake"
    );
    let attached_epoch = early
        .attached_epoch
        .clone()
        .expect("the subscription names the woken actor's epoch once attached");
    assert!(attached_epoch.get().is_none(), "not attached yet");
    let mut early = early.stream;
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "neither the read nor the subscription woke the member"
    );
    assert!(
        !fixture
            .handle
            .member_unmaterialized(&AgentIdentity::from("never-seated")),
        "an identity the mob does not seat"
    );

    let mut changes = fixture.handle.machine_state_changes();
    fixture.preparer.close_gate();
    let wake = tokio::spawn({
        let handle = fixture.handle.clone();
        let member = member.clone();
        async move { handle.ensure_member_live(&member).await }
    });
    fixture.preparer.wait_entered(1).await;
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;
    assert!(
        fixture.handle.member_unmaterialized(&member),
        "a waking member"
    );
    assert!(
        futures::FutureExt::now_or_never(futures::StreamExt::next(&mut early)).is_none(),
        "nothing is delivered before the wake ends"
    );
    fixture.preparer.open_gate();
    tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task")
        .expect("the wake ends live");
    tokio::time::timeout(WAIT, changes.changed())
        .await
        .expect("the wake changes the machine state")
        .expect("the mob runs");
    assert!(
        !fixture.handle.member_unmaterialized(&member),
        "the woken member"
    );
    let body = token("unmaterialized");
    fixture.host_turn(&member, &body, HandlingMode::Queue).await;
    tokio::time::timeout(WAIT, async {
        loop {
            let event = futures::StreamExt::next(&mut early)
                .await
                .expect("the early subscription attaches at the wake");
            if matches!(event.payload, AgentEvent::RunStarted { .. }) {
                break;
            }
        }
    })
    .await
    .expect("the early subscription carries the turn from its start");
    assert!(
        matches!(attached_epoch.get(), Some(Some(_))),
        "the attached subscription names the woken actor's epoch"
    );
    let mut events = fixture
        .handle
        .subscribe_agent_events_from(&member, meerkat_core::comms::SessionEventCursor::Earliest)
        .await
        .expect("the woken member's agent events subscribe")
        .stream;
    tokio::time::timeout(WAIT, async {
        loop {
            let event = futures::StreamExt::next(&mut events)
                .await
                .expect("the replay reaches the turn's start");
            if matches!(event.payload, AgentEvent::RunStarted { .. }) {
                break;
            }
        }
    })
    .await
    .expect("the replay holds the turn the woken member ran");
    fixture.finish().await;
}

/// A host waits out a member's lifecycle operation in flight on the machine
/// state the actor publishes (`MobHandle::wait_member_lifecycle_settled`): with
/// nothing in flight it answers at once; while a wake is held at its build
/// preparation the operation is still in flight when the wait's timeout runs
/// out; and a wait that began while the wake was held answers settled once the
/// wake ends, woken by the state the wake's end publishes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lifecycle_wait_answers_once_the_wake_in_flight_ends() {
    let fixture = WakeFixture::new("wake-lifecycle-wait").await;
    let member = fixture.spawn("lifecycle-wait-member").await;
    assert_eq!(
        fixture
            .handle
            .wait_member_lifecycle_settled(&member, STEP)
            .await
            .expect("the wait answers"),
        crate::runtime::MemberLifecycleSettlement::NothingInFlight,
        "a live member with nothing in flight"
    );
    fixture.release(&member).await;
    fixture.preparer.close_gate();
    let wake = tokio::spawn({
        let handle = fixture.handle.clone();
        let member = member.clone();
        async move { handle.ensure_member_live(&member).await }
    });
    fixture.preparer.wait_entered(1).await;
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;
    assert_eq!(
        fixture
            .handle
            .wait_member_lifecycle_settled(&member, Duration::from_millis(200))
            .await
            .expect("the wait answers"),
        crate::runtime::MemberLifecycleSettlement::StillInFlight,
        "the held wake is in flight when the timeout runs out"
    );
    {
        let settled = fixture.handle.wait_member_lifecycle_settled(&member, WAIT);
        tokio::pin!(settled);
        assert!(
            futures::poll!(settled.as_mut()).is_pending(),
            "the wait began while the wake is held"
        );
        fixture.preparer.open_gate();
        assert_eq!(
            settled.await.expect("the wait answers"),
            crate::runtime::MemberLifecycleSettlement::Settled,
            "the wake's end settles the wait"
        );
    }
    tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task")
        .expect("the wake ends live");
    assert_eq!(
        fixture
            .handle
            .wait_member_lifecycle_settled(&member, STEP)
            .await
            .expect("the wait answers"),
        crate::runtime::MemberLifecycleSettlement::NothingInFlight,
        "the woken member has nothing in flight"
    );
    fixture.finish().await;
}

/// A host that subscribes to a released member's agent events and then
/// sends to it receives the run its send starts, from `RunStarted`: the
/// subscription opens without waking the member and attaches at the wake
/// the send causes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_subscription_before_a_released_members_wake_receives_the_run_its_send_starts() {
    let fixture = WakeFixture::new("wake-subscribe-first").await;
    let member = fixture.spawn("subscribe-first-member").await;
    fixture.release(&member).await;

    let mut events = fixture
        .handle
        .subscribe_agent_events(&member)
        .await
        .expect("a released member's agent events subscribe");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the subscription wakes nothing"
    );

    let body = token("subscribe-first");
    fixture.host_turn(&member, &body, HandlingMode::Queue).await;
    tokio::time::timeout(WAIT, async {
        loop {
            let event = futures::StreamExt::next(&mut events)
                .await
                .expect("the subscription attaches at the wake");
            if matches!(event.payload, AgentEvent::RunStarted { .. }) {
                break;
            }
        }
    })
    .await
    .expect("the run the send started arrives from its start");
    fixture.finish().await;
}

/// A subscription to every member's agent events opens while members are
/// dormant, without waking any of them, and carries a member's events from
/// its wake; the members it does not wake stay dormant.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_all_members_subscription_carries_a_dormant_member_from_its_wake() {
    let fixture = WakeFixture::new("wake-subscribe-all").await;
    let woken = fixture.spawn("subscribe-all-woken").await;
    let dormant = fixture.spawn("subscribe-all-dormant").await;
    fixture.release(&woken).await;
    fixture.release(&dormant).await;

    let streams = fixture
        .handle
        .subscribe_all_agent_events()
        .await
        .expect("the subscription opens with dormant members");
    assert!(
        streams.iter().any(|(identity, _)| identity == &dormant),
        "the dormant member has its stream"
    );
    let mut events = streams
        .into_iter()
        .find_map(|(identity, stream)| (identity == woken).then_some(stream))
        .expect("the member to wake has its stream");
    for identity in [&woken, &dormant] {
        assert_eq!(
            fixture.residency(identity),
            Some(mob_dsl::MemberMaterializationPhase::Dormant),
            "the subscription wakes nothing"
        );
    }

    let body = token("subscribe-all");
    fixture.host_turn(&woken, &body, HandlingMode::Queue).await;
    tokio::time::timeout(WAIT, async {
        loop {
            let event = futures::StreamExt::next(&mut events)
                .await
                .expect("the member's stream attaches at its wake");
            if matches!(event.payload, AgentEvent::RunStarted { .. }) {
                break;
            }
        }
    })
    .await
    .expect("the woken member's run arrives from its start");
    assert_eq!(
        fixture.residency(&dormant),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the member nothing woke stays dormant"
    );
    fixture.finish().await;
}

/// A steer to a released member wakes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_steer_to_a_released_member_wakes_it() {
    let fixture = WakeFixture::new("wake-r30").await;
    let member = fixture.spawn("r30-member").await;
    fixture.release(&member).await;

    let body = token("r30");
    fixture.host_turn(&member, &body, HandlingMode::Steer).await;

    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(fixture.preparer.prepared_count(), 1);
    assert!(
        fixture.client.requests_mentioning(&body) >= 1,
        "the steered content reaches the woken member's model"
    );
    fixture.finish().await;
}

/// A host turn to a released member wakes it and runs once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_turn_to_a_released_member_wakes_it_and_runs_once() {
    let fixture = WakeFixture::new("wake-r50").await;
    let member = fixture.spawn("r50-member").await;
    fixture.release(&member).await;

    let body = token("r50");
    fixture.host_turn(&member, &body, HandlingMode::Queue).await;

    assert_eq!(fixture.delivered_count(&member, &body).await, 1);
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(fixture.preparer.prepared_count(), 1);
    fixture.finish().await;
}

/// A member whose runtime has no comms (its session builder makes none) has
/// no peer endpoint and owes none, and needs no comms drain as an unwired
/// turn-driven member: once released, a host turn wakes it like any member
/// and it serves the turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_comms_less_member_wakes_and_serves() {
    let handle = create_test_mob_with_persistent_service(with_unique_mob_id(
        sample_definition(),
        "wake-comms-less",
    ))
    .await;
    let member = AgentIdentity::from(format!("comms-less-{}", Uuid::new_v4().simple()));
    let key = mob_dsl::AgentIdentity::from_domain(&member);
    let wait_residency = |expected: mob_dsl::MemberMaterializationPhase| {
        let mut state = handle.machine_state_watch_rx.clone();
        let key = key.clone();
        async move {
            tokio::time::timeout(
                WAIT,
                state.wait_for(|state| state.member_materialization.get(&key) == Some(&expected)),
            )
            .await
            .expect("the member reaches the residency in time")
            .expect("the machine state stays published");
        }
    };
    tokio::time::timeout(
        WAIT,
        handle.spawn_with_options(
            ProfileName::from("worker"),
            member.clone(),
            None,
            Some(crate::MobRuntimeMode::TurnDriven),
            None,
        ),
    )
    .await
    .expect("the spawn answers")
    .expect("spawn a member whose runtime has no comms");
    wait_residency(mob_dsl::MemberMaterializationPhase::Live).await;
    assert!(
        !handle
            .machine_state_watch_rx
            .borrow()
            .member_peer_endpoints
            .contains_key(&key),
        "a member whose runtime has no comms has no peer endpoint"
    );
    // The release needs the registration's binding to have landed.
    let mut state = handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        WAIT,
        state.wait_for(|state| {
            state
                .member_materialization_epoch
                .get(&key)
                .is_some_and(Option::is_some)
        }),
    )
    .await
    .expect("the member's binding lands in time")
    .expect("the machine state stays published");

    tokio::time::timeout(WAIT, handle.release_member(&member))
        .await
        .expect("the release answers")
        .expect("release the quiescent member");
    wait_residency(mob_dsl::MemberMaterializationPhase::Dormant).await;

    let entry = handle
        .get_member(&member)
        .await
        .expect("roster read")
        .expect("a seated member");
    let turn = tokio::time::timeout(
        WAIT,
        handle.start_work_with_mode(
            entry.agent_runtime_id,
            entry.fence_token,
            WorkRef::new(),
            WorkSpec::new("serve this turn", WorkOrigin::Internal),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the delivery is admitted in time")
    .expect("the delivery wakes the member and is admitted");
    tokio::time::timeout(WAIT, turn.wait())
        .await
        .expect("the turn finishes")
        .expect("the woken member serves the turn");
    assert_eq!(
        handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&key),
        Some(&mob_dsl::MemberMaterializationPhase::Live)
    );
    let _ = tokio::time::timeout(WAIT, handle.shutdown()).await;
}

/// An operator wake, and the attempt-keyed waiters: concurrent callers share
/// one wake.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ensure_member_live_wakes_a_released_member_once_for_concurrent_callers() {
    let fixture = WakeFixture::new("wake-ensure").await;
    let member = fixture.spawn("ensure-member").await;
    fixture.release(&member).await;

    let (first, second) = tokio::join!(fixture.ensure_live(&member), fixture.ensure_live(&member));
    first.expect("the first caller sees the member ready");
    second.expect("the second caller joins the same wake");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(fixture.preparer.prepared_count(), 1, "one wake, one build");
    fixture.finish().await;
}

/// A release keeps the member seated, and its wake restores the same
/// incarnation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn release_keeps_the_seat_and_the_wake_restores_the_same_incarnation() {
    let fixture = WakeFixture::new("wake-r65").await;
    let member = fixture.spawn("r65-member").await;
    let before = fixture.entry(&member).await;
    let session_before = fixture.session(&member).await;

    fixture.release(&member).await;
    let seated = fixture.entry(&member).await;
    assert_eq!(
        seated.generation, before.generation,
        "the seat keeps its generation"
    );
    assert_eq!(
        seated.fence_token, before.fence_token,
        "the seat keeps its fence"
    );

    fixture
        .ensure_live(&member)
        .await
        .expect("the released member wakes");
    let after = fixture.entry(&member).await;
    assert_eq!(after.generation, before.generation);
    assert_eq!(after.fence_token, before.fence_token);
    assert_eq!(after.agent_runtime_id, before.agent_runtime_id);
    assert_eq!(
        fixture.session(&member).await,
        session_before,
        "the wake restores the same session"
    );
    fixture.finish().await;
}

/// Wake `member` with its routed binding request held, and read what stands
/// while the request is with the runtime: whether the roster's and the
/// retained overlays' locks were free (the facts that carry the claim), and
/// whether a member list read through the handle answered and named the
/// member. The read waits the fixture's long bound, so a loaded host does
/// not fail it with no guard held. The request is released before this
/// returns, and the wake's answer is returned with the readings.
async fn readings_while_the_wakes_binding_request_is_held(
    fixture: &WakeFixture,
    member: &AgentIdentity,
) -> (Option<bool>, bool, bool, Result<(), MobError>) {
    let held = crate::runtime::composition::routed_binding_test_hold::hold(member.as_str());
    let wake = {
        let handle = fixture.handle.clone();
        let member = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&member).await })
    };
    let mut entered = held.entered.clone();
    tokio::time::timeout(WAIT, entered.wait_for(|entered| *entered))
        .await
        .expect("the wake reaches its routed binding request in time")
        .expect("the hold stays installed");
    let residency = fixture.residency(member);

    let roster_free = fixture.handle.roster.try_write().is_ok();
    let overlays_free = fixture.handle.per_spawn_external_tools.try_write().is_ok();
    let listed = tokio::time::timeout(WAIT, fixture.handle.list_members())
        .await
        .ok()
        .map(|listed| listed.iter().any(|entry| &entry.agent_identity == member));
    // Release before judging, so a reading that fails leaves no wake held
    // behind it.
    held.release
        .send(true)
        .expect("release the held binding request");
    assert_eq!(
        residency,
        Some(mob_dsl::MemberMaterializationPhase::Waking),
        "the member is Waking while its binding request is held"
    );
    let woken = tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task ends");
    (listed, roster_free, overlays_free, woken)
}

/// A wake holds no guard of the mob's roster or of its retained overlays
/// while its routed binding request is with the runtime: a member list read
/// through the handle (the read a console polls) answers while the request
/// is held and names the waking member, and both locks are free. The wake
/// then ends Live on the same session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_list_read_answers_while_a_wakes_routed_binding_is_with_the_runtime() {
    let fixture = WakeFixture::new("wake-roster-read").await;
    let member = fixture.spawn("roster-read-member").await;
    let session_before = fixture.session(&member).await;
    fixture.release(&member).await;

    let (listed, roster_free, overlays_free, woken) =
        readings_while_the_wakes_binding_request_is_held(&fixture, &member).await;
    assert_eq!(
        listed,
        Some(true),
        "a member list read answers while a wake's routed binding request is with the runtime, \
         and names the waking member (None: it did not answer)"
    );
    assert!(
        roster_free,
        "the wake holds no guard of the roster across its routed binding request"
    );
    assert!(
        overlays_free,
        "the wake holds no guard of the retained overlays across its routed binding request"
    );
    woken.expect("the released member wakes");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(
        fixture.session(&member).await,
        session_before,
        "the wake restores the same session"
    );
    fixture.finish().await;
}

/// The same for the first wake of a member the mob holds Dormant on a
/// session no build has created (`seat_dormant_members`), whose binding
/// request follows the creation of that session: the born row is written to
/// the roster and its guard is gone before the request, so the read answers
/// and both locks are free while the request is held. The wake then ends
/// Live and the session is born.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_list_read_answers_while_an_unborn_members_routed_binding_is_with_the_runtime() {
    let fixture = WakeFixture::with_member_seats("wake-unborn-roster-read").await;
    let member = AgentIdentity::from(format!("unborn-roster-read-{}", Uuid::new_v4().simple()));
    let outcomes = tokio::time::timeout(
        WAIT,
        fixture
            .handle
            .seat_dormant_members(vec![SpawnMemberSpec::new("worker", member.clone())]),
    )
    .await
    .expect("the apply answers")
    .expect("the apply commits");
    assert!(
        outcomes
            .iter()
            .all(|outcome| matches!(outcome, crate::runtime::DormantSeatOutcome::Seated { .. })),
        "the spec is seated: {outcomes:?}"
    );
    assert!(
        crate::runtime::boot_plan::domain_member_seat_session_unborn(
            &fixture.handle.machine_state_watch_rx.borrow(),
            &member,
        ),
        "{member} was never materialized: its session is unborn"
    );

    let (listed, roster_free, overlays_free, woken) =
        readings_while_the_wakes_binding_request_is_held(&fixture, &member).await;
    assert_eq!(
        listed,
        Some(true),
        "a member list read answers while a never built member's routed binding request is with \
         the runtime, and names the waking member (None: it did not answer)"
    );
    assert!(
        roster_free,
        "the wake holds no guard of the roster across its routed binding request"
    );
    assert!(
        overlays_free,
        "the wake holds no guard of the retained overlays across its routed binding request"
    );
    woken.expect("the never built member wakes");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert!(
        !crate::runtime::boot_plan::domain_member_seat_session_unborn(
            &fixture.handle.machine_state_watch_rx.borrow(),
            &member,
        ),
        "the wake created the member's session"
    );
    fixture.finish().await;
}

/// What the shipped source says about guards of the roster and of the
/// retained overlays in a member restore's turn, read with a lexer pass
/// (comments and literals blanked, test-only items removed): the wake's
/// plan application takes no lock itself and hands the turn the published
/// forms; the commit holds its roster and overlays only in the two forms;
/// every await of the forms' writes is the write's own lock acquisition,
/// and its guard is a temporary of the expression that took it; and six
/// functions of the turn take no lock but the restore diagnostics', for one
/// statement: the three that dispatch a routed effect (the bound step of a
/// restored runtime, the creation of a never built member's session, the
/// recreated session of a service that keeps no durable sessions) and the
/// three that call them (the bound step's choice between the first two,
/// the successor search, the plan's application). A guard taken in a
/// function this row does not name, or through an alias of a lock, is
/// outside it; the two rows above read the locks themselves while a
/// request is held.
#[test]
fn a_member_restores_turn_takes_no_roster_or_overlay_guard_around_a_routed_dispatch() {
    use super::fail_stop_cause::{brace_group_end, function_body, shipped_code, whole_identifier};

    let runtime = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    )
    .join("src")
    .join("runtime");
    let read = |file: &str| {
        let source = std::fs::read_to_string(runtime.join(file))
            .unwrap_or_else(|error| panic!("read {file}: {error}"));
        shipped_code(&source)
    };
    let dense = |code: &str| {
        code.chars()
            .filter(|character| !character.is_whitespace())
            .collect::<String>()
    };
    let names = |code: &str, name: &str| {
        code.match_indices(name)
            .any(|(offset, found)| whole_identifier(code, offset, found))
    };

    let wake = read("actor/member_wake_turn.rs");
    let apply = function_body(&wake, "async fn apply_member_wake_plan(")
        .map(|body| &wake[body])
        .expect("member_wake_turn.rs has a shipped `async fn apply_member_wake_plan(`");
    for lock in ["write", "read", "try_write", "try_read"] {
        assert!(
            !names(apply, lock),
            "the wake's plan application takes a lock itself (`{lock}`)"
        );
    }
    let apply = dense(apply);
    for form in [
        "roster:RestoreRoster::Published(&self.roster)",
        "per_spawn_external_tools_seed:RestoreOverlays::Published(&self.per_spawn_external_tools",
    ] {
        assert!(
            apply.contains(form),
            "the wake's plan application does not hand its turn `{form}`"
        );
    }

    let builder = read("builder.rs");
    let item = |opening: &str| {
        let at = builder
            .find(opening)
            .unwrap_or_else(|| panic!("builder.rs has no shipped `{opening}`"));
        let open = at
            + builder[at..]
                .find('{')
                .unwrap_or_else(|| panic!("`{opening}` has no body"));
        dense(&builder[open..brace_group_end(&builder, open)])
    };
    let commit = item("pub(super) struct MemberRestoreCommit<'a>");
    for member in [
        "roster:RestoreRoster<'a>,",
        "per_spawn_external_tools_seed:RestoreOverlays<'a>,",
    ] {
        assert!(
            commit.contains(member),
            "the member restore commit does not hold `{member}`"
        );
    }
    for (definition, published) in [
        (
            "pub(super) enum RestoreRoster<'a>",
            "Published(&'aRwLock<RosterAuthority>)",
        ),
        (
            "pub(super) enum RestoreOverlays<'a>",
            "Published(&'aRwLock<super::fork_build::RetainedOverlays>)",
        ),
    ] {
        assert!(
            item(definition).contains(published),
            "`{definition}` does not hold the published lock itself"
        );
    }
    for forms in ["impl RestoreRoster<'_>", "impl RestoreOverlays<'_>"] {
        let writes = item(forms);
        assert_eq!(
            writes.matches(".await").count(),
            writes.matches(".write().await").count(),
            "`{forms}` awaits something other than its own lock: a guard could stand across it"
        );
        assert_eq!(
            writes.matches(".write().await").count(),
            writes.matches(".write().await.").count() + writes.matches(".write().await)").count(),
            "`{forms}` keeps a guard beyond the expression that took it"
        );
        assert!(
            !names(&writes, "dispatch_routed_effect"),
            "`{forms}` dispatches a routed effect"
        );
    }
    // (the function, whether it dispatches a routed effect itself). A
    // function whose body is built in a frame of its own is named by the
    // function that holds the body.
    for (signature, dispatches) in [
        (
            "async fn resolve_seeded_member_runtime_restoration_body(",
            true,
        ),
        ("async fn resolve_member_seat_session_created_body(", true),
        ("async fn apply_member_restore_provision(", true),
        ("async fn resolve_restored_member_bound(", false),
        ("async fn restore_member_on_successor(", false),
        ("async fn apply_member_restore_plan_body(", false),
    ] {
        let body = function_body(&builder, signature)
            .map(|body| &builder[body])
            .unwrap_or_else(|| panic!("builder.rs has no shipped `{signature}`"));
        assert!(
            !dispatches || names(body, "dispatch_routed_effect"),
            "`{signature}` no longer dispatches a routed effect: pin the function that does"
        );
        let body = dense(body);
        let locks = body.matches(".write()").count()
            + body.matches(".read()").count()
            + body.matches(".try_write()").count()
            + body.matches(".try_read()").count();
        assert_eq!(
            locks,
            body.matches(".restore_diagnostics.write().await.remove(")
                .count(),
            "`{signature}` takes a lock other than the restore diagnostics' for one statement"
        );
    }
}

/// A release has nothing to release on a dormant member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_of_a_dormant_member_changes_nothing() {
    let fixture = WakeFixture::new("wake-release-twice").await;
    let member = fixture.spawn("release-twice").await;
    fixture.release(&member).await;

    tokio::time::timeout(WAIT, fixture.handle.release_member(&member))
        .await
        .expect("the release answers")
        .expect("releasing a dormant member is a no-op");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant)
    );
    assert_eq!(fixture.preparer.prepared_count(), 0);
    fixture.finish().await;
}

/// A release never interrupts work.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_with_a_run_in_flight_is_refused_retryably() {
    let fixture = WakeFixture::new("wake-release-busy").await;
    let member = fixture.spawn("release-busy").await;
    fixture.client.block();
    let started_before = fixture.client.started_count();
    let entry = fixture.entry(&member).await;
    let turn = fixture
        .handle
        .start_work_with_mode(
            entry.agent_runtime_id,
            entry.fence_token,
            WorkRef::new(),
            WorkSpec::new(token("busy"), WorkOrigin::Internal),
            HandlingMode::Queue,
        )
        .await
        .expect("the turn is admitted");
    fixture.client.wait_started(started_before + 1).await;

    let refused = tokio::time::timeout(WAIT, fixture.handle.release_member(&member))
        .await
        .expect("the release answers");
    assert!(
        matches!(refused, Err(MobError::LifecycleOperationPending { .. })),
        "a release with work in flight is refused retryably: {refused:?}"
    );

    fixture.client.release();
    tokio::time::timeout(WAIT, turn.wait())
        .await
        .expect("the turn finishes")
        .expect("the turn succeeds");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "the refused release changed nothing"
    );
    fixture.finish().await;
}

/// A stopped mob refuses peer messages to dormant and live members alike.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_mob_refuses_peer_messages_to_dormant_and_live_members_alike() {
    let fixture = WakeFixture::new("wake-r98").await;
    let sender = fixture.spawn("r98-sender").await;
    let live = fixture.spawn("r98-live").await;
    let dormant = fixture.spawn("r98-dormant").await;
    fixture.wire(&sender, &live).await;
    fixture.wire(&sender, &dormant).await;
    fixture.release(&dormant).await;

    tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("stop the mob");

    for recipient in [&dormant, &live] {
        let sent = fixture
            .raw_peer_send(&sender, recipient, &token("r98-stopped"))
            .await;
        assert!(
            matches!(
                sent,
                Err(SendError::PeerWakeRefused {
                    refusal: meerkat_core::comms::PeerWakeRefusal::MobNotRunning,
                    ..
                })
            ),
            "a stopped mob refuses {recipient} mob_not_running: {sent:?}"
        );
    }

    tokio::time::timeout(WAIT, fixture.handle.resume())
        .await
        .expect("the resume answers")
        .expect("resume the mob");
    for recipient in [&dormant, &live] {
        let body = token("r98-resumed");
        fixture
            .raw_peer_send(&sender, recipient, &body)
            .await
            .expect("after the resume the message is delivered");
        assert_eq!(fixture.delivered_count(recipient, &body).await, 1);
    }
    fixture.finish().await;
}

/// A wake asks the host to prepare the member build once and reports it
/// built.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_prepares_the_member_build_once_and_reports_it_built() {
    let fixture = WakeFixture::new("wake-r109").await;
    let peer = fixture.spawn("r109-peer").await;
    let member = fixture.spawn("r109-member").await;
    fixture.wire(&peer, &member).await;
    assert_eq!(
        fixture.preparer.prepared_count(),
        0,
        "a spawn is no wake: the preparer is asked for wakes and restores"
    );
    // A spawn is a build all the same: each is reported once its activation
    // committed, with the tools its member sees.
    fixture.preparer.wait_built(2).await;
    let spawned = fixture.preparer.built();
    assert_eq!(spawned.len(), 2, "one build report per spawn: {spawned:?}");
    for identity in [&peer, &member] {
        assert!(
            spawned.iter().any(
                |report| &report.agent_identity == identity && !report.visible_tools.is_empty()
            ),
            "the spawn of {identity} is reported with its visible tools: {spawned:?}"
        );
    }
    fixture.release(&member).await;
    let session = fixture.session(&member).await;

    fixture
        .ensure_live(&member)
        .await
        .expect("the released member wakes");

    let prepared = fixture.preparer.prepared();
    assert_eq!(
        prepared,
        vec![PreparedBuild {
            identity: member.clone(),
            session_id: session.clone(),
            wired_peers: BTreeSet::from([peer.clone()]),
        }],
        "one preparation, with the member, its session and its wired peers"
    );
    fixture.preparer.wait_built(3).await;
    let built = fixture.preparer.built();
    assert_eq!(built.len(), 3, "one build report per build");
    assert_eq!(built[2].agent_identity, member);
    assert_eq!(built[2].session_id, session);
    fixture.finish().await;
}

/// A retryable build preparation refusal is the typed
/// `BuildPreparationRetry` wake refusal, and MobMachine records it
/// (`HostPreparationCause::BuildPreparationRetry`): the member stays Dormant
/// and its wakes meanwhile are refused for it without asking the host
/// again. The retry timer ends the cause at the wake retry backoff and
/// wakes nothing, since the member owes no work; the next delivery asks the
/// host again and wakes the member.
///
/// RED before MobMachine recorded the retry: the refusal was
/// `HostPreparationPending`, typed from the wake's own answer, and the next
/// delivery asked the host again at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retryable_preparation_refusal_holds_the_members_wakes_until_its_retry() {
    let fixture =
        WakeFixture::with_wake_retry_backoff("wake-r112", PREPARATION_RETRY, PREPARATION_RETRY)
            .await;
    let member = fixture.spawn("r112-member").await;
    fixture.release(&member).await;

    fixture.preparer.answer_with(PreparerAnswer::Retryable);
    let refused = fixture.ensure_live(&member).await;
    assert!(
        refused_for_build_preparation_retry(&refused),
        "a retryable refusal is the typed build preparation retry: {refused:?}"
    );
    fixture
        .wait_host_preparation(
            &member,
            Some(mob_dsl::HostPreparationCause::BuildPreparationRetry),
        )
        .await;
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant)
    );

    // The host would prepare the build now; the retry still stands.
    fixture.preparer.answer_with(PreparerAnswer::Prepared);
    let held = fixture.ensure_live(&member).await;
    assert!(
        refused_for_build_preparation_retry(&held),
        "a wake while the retry stands is refused for it: {held:?}"
    );
    assert_eq!(
        fixture.preparer.prepared_count(),
        1,
        "the host is not asked again while the retry stands"
    );

    // The retry timer ends the cause and wakes nothing: no work is owed.
    fixture.wait_host_preparation(&member, None).await;
    fixture.handle.status().await.expect("the mob answers");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the retry wakes no member that is owed no work"
    );
    assert_eq!(fixture.preparer.prepared_count(), 1);

    fixture
        .ensure_live(&member)
        .await
        .expect("the next delivery wakes the member");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(fixture.preparer.prepared_count(), 2);
    fixture.finish().await;
}

/// A member reached only by peer messages, whose host asked to retry its
/// build preparation: MobMachine records the retry and refuses the member's
/// wakes for it, so a sender's message meanwhile is refused
/// `host_preparation_pending` and the host is not asked again. The retry
/// timer ends the cause at the wake retry backoff and wakes nothing (a
/// refused message is the sender's, no work the member owes); once the
/// host's preparation succeeds, the sender's retry wakes the member and is
/// delivered once.
///
/// RED before MobMachine recorded the retry: no cause was recorded, and the
/// next message asked the host again at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_only_member_whose_host_asked_to_retry_its_build_is_delivered_after_the_retry() {
    let fixture = WakeFixture::with_wake_retry_backoff(
        "wake-preparation-retry-peer",
        PREPARATION_RETRY,
        PREPARATION_RETRY,
    )
    .await;
    let sender = fixture.spawn("preparation-retry-sender").await;
    let recipient = fixture.spawn("preparation-retry-recipient").await;
    fixture.wire(&sender, &recipient).await;
    fixture.release(&recipient).await;

    fixture.preparer.answer_with(PreparerAnswer::Retryable);
    let first = fixture
        .raw_peer_send(&sender, &recipient, &token("preparation-retry-first"))
        .await;
    assert!(
        matches!(
            first,
            Err(SendError::PeerWakeRefused {
                refusal: meerkat_core::comms::PeerWakeRefusal::HostPreparationPending,
                ..
            })
        ),
        "the host asked to retry: the message is refused host_preparation_pending: {first:?}"
    );
    fixture
        .wait_host_preparation(
            &recipient,
            Some(mob_dsl::HostPreparationCause::BuildPreparationRetry),
        )
        .await;
    assert_eq!(fixture.preparer.prepared_count(), 1);

    // The host would prepare the build now; the retry still stands.
    fixture.preparer.answer_with(PreparerAnswer::Prepared);
    let second = fixture
        .raw_peer_send(&sender, &recipient, &token("preparation-retry-second"))
        .await;
    assert!(
        matches!(
            second,
            Err(SendError::PeerWakeRefused {
                refusal: meerkat_core::comms::PeerWakeRefusal::HostPreparationPending,
                ..
            })
        ),
        "a message while the retry stands is refused for it: {second:?}"
    );
    assert_eq!(
        fixture.preparer.prepared_count(),
        1,
        "the host is not asked again while the retry stands"
    );

    // The retry timer ends the cause and wakes nothing: no work is owed.
    fixture.wait_host_preparation(&recipient, None).await;
    fixture.handle.status().await.expect("the mob answers");
    assert_eq!(
        fixture.residency(&recipient),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the retry wakes no member that is owed no work"
    );
    assert_eq!(fixture.preparer.prepared_count(), 1);

    let body = token("preparation-retry-retried");
    fixture
        .raw_peer_send(&sender, &recipient, &body)
        .await
        .expect("the sender's retry is delivered");
    assert_eq!(fixture.delivered_count(&recipient, &body).await, 1);
    assert_eq!(fixture.preparer.prepared_count(), 2);
    fixture.finish().await;
}

/// A wake whose build preparation the host carries out records no build
/// preparation retry and arms no retry timer: MobMachine records no cause
/// for the member, and long past the wake retry backoff nothing asks the
/// host again or moves the member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_healthy_wake_records_no_build_preparation_retry() {
    let backoff = Duration::from_millis(20);
    let fixture =
        WakeFixture::with_wake_retry_backoff("wake-preparation-healthy", backoff, backoff).await;
    let member = fixture.spawn("preparation-healthy").await;
    fixture.release(&member).await;

    fixture
        .ensure_live(&member)
        .await
        .expect("the member wakes");
    assert_eq!(fixture.host_preparation(&member), None);
    tokio::time::sleep(backoff * 20).await;
    fixture.handle.status().await.expect("the mob answers");
    assert_eq!(
        fixture.preparer.prepared_count(),
        1,
        "nothing asks the host again"
    );
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(fixture.host_preparation(&member), None);
    fixture.finish().await;
}

/// The host's build preparer reads through the mob's own read-only view on
/// a wake, as on a boot restore: the authority the mob's launch minted (the
/// owner's), never the agent lane of the member tools the wake builds. A
/// preparer that reads who manages the member's identity before it builds
/// the member is answered, so the member's on-demand wake goes ahead. On the
/// agent lane that read is refused (it needs the List scope), the preparer
/// answers retryable, and every wake of the member is refused
/// `BuildPreparationRetry` again: the member never wakes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_hands_the_build_preparer_the_mobs_own_read_view() {
    let fixture = WakeFixture::new("wake-preparer-read-view").await;
    let member = fixture.spawn("preparer-read-view").await;
    fixture.release(&member).await;
    fixture
        .preparer
        .answer_with(PreparerAnswer::ReadsIdentityManagement);

    let woken = fixture.ensure_live(&member).await;
    let reads = fixture.preparer.management_reads();
    assert!(
        woken.is_ok(),
        "the wake goes ahead once its preparer could read the member's identity \
         management: {woken:?}, reads {reads:?}"
    );
    assert_eq!(
        reads,
        vec![Ok(crate::MemberIdentityManagement::CommandDriven)],
        "one preparation, whose read of the member's identity management was answered"
    );
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    // The member tools' lane is unchanged: on the agent lane the same read
    // is still refused for want of the List scope.
    let agent_lane_read = fixture
        .handle
        .clone()
        .with_command_authority(crate::control_policy::CommandAuthority::agent_lane())
        .read_handle()
        .identity_management(&member)
        .await;
    assert!(
        matches!(
            &agent_lane_read,
            Err(MobError::ScopeDenied(denial))
                if denial.required == crate::ControlScope::List && denial.presented.is_empty()
        ),
        "the member tools' lane still cannot read the member's identity management: \
         {agent_lane_read:?}"
    );
    fixture.finish().await;
}

/// A stop during a wake abandons the wake without a fail-stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_during_a_wake_abandons_the_wake_without_fail_stop() {
    stop_during_a_wake("wake-r113", false).await;
}

/// The same, with the abandoned wake's step held past the resume call's
/// patience window (`EXPLICIT_RESUME_PROGRESS_TIMEOUT` of the test build): the
/// first resume answers the typed stalled error, the row joins the lift that
/// call left running, and the second resume answers Ok. The row above takes
/// that path only on a starved host; this one always does, and fails if the
/// first answer is anything else.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_resume_stalled_behind_an_abandoned_wakes_step_joins_the_lift_it_left_running() {
    stop_during_a_wake("wake-r113-held", true).await;
}

async fn stop_during_a_wake(label: &str, hold_the_step_across_the_resume: bool) {
    let fixture = WakeFixture::new(label).await;
    let member = fixture.spawn("r113-member").await;
    fixture.release(&member).await;

    fixture.preparer.close_gate();
    let handle = fixture.handle.clone();
    let woken = member.clone();
    let wake = tokio::spawn(async move { handle.ensure_member_live(&woken).await });
    fixture.preparer.wait_entered(1).await;
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;

    let handle = fixture.handle.clone();
    let stop = tokio::spawn(async move { handle.stop().await });
    let stopped = tokio::time::timeout(STEP, async {
        loop {
            if matches!(fixture.handle.status().await, Ok(MobState::Stopped)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    if !hold_the_step_across_the_resume {
        fixture.preparer.open_gate();
    }
    assert!(
        stopped.is_ok(),
        "the stop lands while the wake is held, not after it"
    );

    let answer = tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task joins");
    assert!(
        matches!(
            answer,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::MobNotRunning,
                ..
            })
        ),
        "the abandoned wake answers mob_not_running: {answer:?}"
    );
    tokio::time::timeout(WAIT, stop)
        .await
        .expect("the stop answers")
        .expect("the stop task joins")
        .expect("the stop succeeds: no fail-stop");
    if !hold_the_step_across_the_resume {
        assert_eq!(
            fixture.residency(&member),
            Some(mob_dsl::MemberMaterializationPhase::Dormant),
            "nothing was materialized"
        );
    }

    // As in the wake-after-resume row: the resume call answers Ok once its
    // lift ended. On a starved runner the call's patience window
    // (`EXPLICIT_RESUME_PROGRESS_TIMEOUT` of the test build) can run out
    // while the lift waits at its topology stage; the call then answers the
    // typed stalled error, the mob keeps the lift and ends it on its own, and
    // the same call again joins it. The row then waits for the lift's own end
    // (a lift that never ends fails it there) and asks again; any other error
    // fails the row.
    if hold_the_step_across_the_resume {
        // Held for longer than the resume call's patience window, then let
        // go, so the lift the call leaves running can end. The hold follows
        // the window's value in this build.
        let hold = crate::runtime::provisioner::EXPLICIT_RESUME_PROGRESS_TIMEOUT
            + Duration::from_millis(600);
        let preparer = fixture.preparer.clone();
        tokio::spawn(async move {
            tokio::time::sleep(hold).await;
            preparer.open_gate();
        });
    }
    let resumed = tokio::time::timeout(WAIT, fixture.handle.resume())
        .await
        .expect("the resume answers");
    if matches!(
        &resumed,
        Err(MobError::LifecycleOperationProgressStalled { intent, stage, .. })
            if intent == "explicit_resume" && *stage == "resume_topology_reconciliation"
    ) {
        let mut state = fixture.handle.machine_state_watch_rx.clone();
        let ended = tokio::time::timeout(
            WAIT,
            state.wait_for(|state| state.explicit_resume_attempt.is_none()),
        )
        .await
        .is_ok_and(|ended| ended.is_ok());
        assert!(
            ended,
            "the lift the stalled resume call left running did not end within {WAIT:?}"
        );
        tokio::time::timeout(WAIT, fixture.handle.resume())
            .await
            .expect("the resume answers again")
            .expect("the lift the stalled resume call left running resumed the mob");
    } else {
        assert!(
            !hold_the_step_across_the_resume,
            "with the step held the resume call answers the typed stalled error, not {resumed:?}"
        );
        resumed.expect("the mob resumes normally");
    }
    fixture
        .ensure_live(&member)
        .await
        .expect("the next delivery wakes the member");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    fixture.finish().await;
}

/// A destroy during a wake waits for the wake's in-flight step: it tears
/// down the storage and runtime that step works on, so it does not preempt
/// it as a stop does. Once the held wake finishes, the destroy runs and
/// leaves no session behind: no live session actor, and no resumable
/// durable session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destroy_during_a_wake_waits_for_it_and_leaves_no_session_behind() {
    let fixture = WakeFixture::new("wake-destroy").await;
    let member = fixture.spawn("destroy-member").await;
    let session = fixture.session(&member).await;
    fixture.release(&member).await;

    fixture.preparer.close_gate();
    let entered = fixture.preparer.prepared_count();
    let wake = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    fixture.preparer.wait_entered(entered + 1).await;
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;

    let mut destroy = fixture
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::Destroy { reply_tx })
        .await
        .expect("enqueue the destroy");
    // The actor reads its commands in order: a status read sent after the
    // destroy is answered Running only if the destroy was deferred (an
    // admitted destroy runs first and leaves the mob Destroyed).
    let status = tokio::time::timeout(STEP, fixture.handle.status())
        .await
        .expect("the status answers while the destroy waits")
        .expect("read the mob's status");
    assert_eq!(
        status,
        MobState::Running,
        "the destroy waits for the held wake"
    );
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Waking),
        "the wake's attempt is still open"
    );
    assert!(
        matches!(
            destroy.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ),
        "the destroy has not answered while the wake is held"
    );

    fixture.preparer.open_gate();
    tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task joins")
        .expect("the wake the destroy waited for completes");
    tokio::time::timeout(WAIT, destroy)
        .await
        .expect("the destroy answers once the wake settled")
        .expect("the destroy's reply")
        .expect("the mob is destroyed");
    assert!(
        !MobSessionService::live_session_actor_registered(&*fixture.service, &session)
            .await
            .unwrap_or(false),
        "the destroy leaves no live session actor"
    );
    let authority =
        MobSessionService::observe_session_resume_authority(&*fixture.service, &session)
            .await
            .expect("read the session's durable authority");
    let lifecycle = authority.lifecycle();
    assert!(
        !matches!(
            lifecycle,
            crate::runtime::session_service::SessionResumeLifecycle::Active { .. }
        ),
        "the destroy leaves no resumable session: {lifecycle:?}"
    );
    fixture.finish().await;
}

/// A wake that starts while a stop left an earlier wake's step in flight
/// waits for that step: one effect of a member at a time. The earlier step
/// returns after the resume, fails its attempt fence and rolls back; only
/// then does the new wake restore the member, which ends Live on that one
/// restore (one build report after the spawn's own) with its session actor
/// kept.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_after_a_stop_and_resume_waits_for_the_preempted_wakes_step() {
    let fixture = WakeFixture::new("wake-after-preempted-step").await;
    let member = fixture.spawn("preempted-step-member").await;
    // The spawn is a build of its own, reported off the actor: wait for its
    // report so the wakes' reports are counted from it.
    fixture.preparer.wait_built(1).await;
    let session = fixture.session(&member).await;
    fixture.release(&member).await;

    fixture.preparer.close_gate();
    let entered = fixture.preparer.prepared_count();
    let first = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    fixture.preparer.wait_entered(entered + 1).await;
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;
    tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("the stop lands while the first wake is held");
    let first = tokio::time::timeout(WAIT, first)
        .await
        .expect("the first wake answers")
        .expect("the first wake task joins");
    assert!(
        matches!(
            first,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::MobNotRunning,
                ..
            })
        ),
        "the stop ended the first wake: {first:?}"
    );

    // The resume finishes once the member lane is empty; the mob runs again
    // before that.
    let resume = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.resume().await })
    };
    tokio::time::timeout(STEP, async {
        while !matches!(fixture.handle.status().await, Ok(MobState::Running)) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the mob runs again");
    let built_before = fixture.preparer.built().len();
    let second = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;
    // The second wake's restore does not start beside the first wake's step.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        fixture.preparer.prepared_count(),
        entered + 1,
        "the second wake's restore waits for the first wake's step"
    );

    fixture.preparer.open_gate();
    tokio::time::timeout(WAIT, second)
        .await
        .expect("the second wake answers")
        .expect("the second wake task joins")
        .expect("the second wake makes the member live");
    // The resume call answers Ok once its lift ended. A lift that made no
    // observable progress for the call's patience window
    // (`EXPLICIT_RESUME_PROGRESS_TIMEOUT` of the test build) is answered with
    // the typed stalled error instead: the mob keeps the lift and ends it on
    // its own, and the same call again joins it. This lift waits at its
    // topology stage behind the wake steps the row holds, so on a starved
    // runner the window can run out first. The row then waits for the lift's
    // own end (a lift that never ends fails it there), and the same call
    // again answers the lift's own result.
    let resumed = tokio::time::timeout(WAIT, resume)
        .await
        .expect("the resume answers")
        .expect("the resume task joins");
    if matches!(
        &resumed,
        Err(MobError::LifecycleOperationProgressStalled { intent, stage, .. })
            if intent == "explicit_resume" && *stage == "resume_topology_reconciliation"
    ) {
        let mut state = fixture.handle.machine_state_watch_rx.clone();
        let ended = tokio::time::timeout(
            WAIT,
            state.wait_for(|state| state.explicit_resume_attempt.is_none()),
        )
        .await
        .is_ok_and(|ended| ended.is_ok());
        assert!(
            ended,
            "the lift the stalled resume call left running did not end within {WAIT:?}"
        );
        tokio::time::timeout(WAIT, fixture.handle.resume())
            .await
            .expect("the resume answers again")
            .expect("the lift the stalled resume call left running resumed the mob");
    } else {
        resumed.expect("the mob resumes");
    }
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert!(
        MobSessionService::live_session_actor_registered(&*fixture.service, &session)
            .await
            .expect("live session read"),
        "the member keeps the session actor its wake built"
    );
    fixture.preparer.wait_built(built_before + 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let built = fixture.preparer.built();
    assert_eq!(
        built.len(),
        built_before + 1,
        "one restore materialized the member and reported its build: {built:?}"
    );
    assert_eq!(built[built_before].agent_identity, member);
    assert_eq!(built[built_before].session_id, session);
    fixture.finish().await;
}

/// A stop after a cold wake's Bound step (its plan applied, its readiness
/// held) closes the attempt: the readiness step's late commit fails its
/// attempt fence and rolls the provision back. The mob stops without a
/// fail-stop, the member is Dormant, and no live session actor is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_after_a_cold_wakes_bound_step_rolls_its_provision_back() {
    let fixture = WakeFixture::new("wake-stop-after-bound").await;
    let member = fixture.spawn("stop-after-bound-member").await;
    let session = fixture.session(&member).await;
    fixture.release(&member).await;

    let release = crate::runtime::actor::member_wake_turn::hold_wake_readiness_for_test(&member);
    let wake = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    // The plan applied: the member's binding is requested (Bound).
    let key = mob_dsl::AgentIdentity::from_domain(&member);
    let mut state = fixture.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        WAIT,
        state.wait_for(|state| state.member_wake_bound.contains(&key)),
    )
    .await
    .expect("the wake reaches its Bound step")
    .expect("the machine state stays published");

    let stop = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.stop().await })
    };
    tokio::time::timeout(STEP, async {
        while !matches!(fixture.handle.status().await, Ok(MobState::Stopped)) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the stop lands while the wake's readiness is held");
    let _ = release.send(true);
    let woken = tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task joins");
    assert!(
        matches!(
            woken,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::MobNotRunning,
                ..
            })
        ),
        "the stop ended the wake: {woken:?}"
    );
    tokio::time::timeout(WAIT, stop)
        .await
        .expect("the stop answers")
        .expect("the stop task joins")
        .expect("the stop succeeds: no fail-stop");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the stop left the member dormant"
    );
    tokio::time::timeout(WAIT, async {
        while MobSessionService::live_session_actor_registered(&*fixture.service, &session)
            .await
            .unwrap_or(false)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the wake's provision is rolled back: no live session actor is left");
    fixture.finish().await;
}

/// A complete during a wake is admitted at once: it retires the waking
/// member, whose retirement start closes the wake (its callers are answered
/// as retiring, or as a mob that is not running) and whose own steps wait
/// for the held wake step, which rolls back. The complete then finishes,
/// and no live session actor is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_complete_during_a_wake_retires_the_member_after_its_wake_step() {
    let fixture = WakeFixture::new("wake-complete").await;
    let member = fixture.spawn("complete-member").await;
    let session = fixture.session(&member).await;
    fixture.release(&member).await;

    fixture.preparer.close_gate();
    let entered = fixture.preparer.prepared_count();
    let wake = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    fixture.preparer.wait_entered(entered + 1).await;
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;

    let complete = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.complete().await })
    };
    let woken = tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake's callers are answered while its step is held")
        .expect("the wake task joins");
    assert!(
        matches!(
            &woken,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::Retiring
                    | crate::MemberWakeRefusal::MobNotRunning,
                ..
            })
        ),
        "the complete ended the wake: {woken:?}"
    );

    fixture.preparer.open_gate();
    tokio::time::timeout(WAIT, complete)
        .await
        .expect("the complete answers once the wake step settled")
        .expect("the complete task joins")
        .expect("the mob completes");
    assert_eq!(
        fixture.handle.status().await.expect("mob status"),
        MobState::Completed
    );
    assert!(
        !MobSessionService::live_session_actor_registered(&*fixture.service, &session)
            .await
            .unwrap_or(false),
        "the complete leaves no live session actor"
    );
    fixture.finish().await;
}

/// A wake rebuilds the member through the customizer's resume hook,
/// with what the customizer answers now, never a previous build's spec.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_asks_the_customizer_again_with_its_current_answer() {
    let fixture = WakeFixture::new("wake-r123").await;
    let member = fixture.spawn("r123-member").await;
    fixture.release(&member).await;
    let session = fixture.session(&member).await;
    let resumes_before = fixture.customizer.resumes().len();

    fixture.customizer.set_version(2);
    fixture
        .ensure_live(&member)
        .await
        .expect("the released member wakes");

    let resumes = fixture.customizer.resumes();
    assert_eq!(
        resumes.len(),
        resumes_before + 1,
        "the wake asks the customizer's resume hook exactly once"
    );
    assert_eq!(
        resumes.last(),
        Some(&(member.clone(), session, 2)),
        "the member is rebuilt with the customizer's current answer"
    );
    fixture.finish().await;
}

/// An external wire or unwire whose trust row belongs to a member that is
/// being woken waits for the wake, then lands on the woken member's runtime
/// (the command is parked while the member's wake attempt is open).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_external_wire_during_a_wake_waits_for_it_and_installs_on_the_woken_member() {
    let fixture = WakeFixture::new("wake-external-wire").await;
    let member = fixture.spawn("ext-wire-member").await;
    let external_name = format!("external-peer-{}", Uuid::new_v4().simple());
    let external =
        test_trusted_peer_descriptor(&external_name, &format!("inproc://{external_name}"));
    let trusts_external = |peers: &[meerkat_core::comms::PeerDirectoryEntry]| {
        peers
            .iter()
            .any(|peer| peer.name.as_str() == external_name.as_str())
    };

    // A wire while the member's wake is held.
    fixture.release(&member).await;
    fixture.preparer.close_gate();
    let entered = fixture.preparer.prepared_count();
    let wake = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    fixture.preparer.wait_entered(entered + 1).await;
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;
    let wire = {
        let handle = fixture.handle.clone();
        let local = member.clone();
        let target = PeerTarget::External(external.clone());
        tokio::spawn(async move { handle.wire(local, target).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !wire.is_finished(),
        "the wire waits for the member's wake while it is held"
    );
    fixture.preparer.open_gate();
    tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task joins")
        .expect("the member wakes");
    tokio::time::timeout(WAIT, wire)
        .await
        .expect("the wire answers after the wake")
        .expect("the wire task joins")
        .expect("the external wire lands");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert!(
        trusts_external(&fixture.comms(&member).await.peers().await),
        "the woken member's runtime trusts the external peer"
    );
    let wired_events = fixture
        .handle
        .poll_events(0, 100_000)
        .await
        .expect("read the journal")
        .into_iter()
        .filter(|event| {
            matches!(
                &event.kind,
                crate::event::MobEventKind::ExternalPeerWired { local, spec }
                    if local == &member && spec.name == external.name
            )
        })
        .count();
    assert_eq!(wired_events, 1, "the journal holds one ExternalPeerWired");

    // The mirror: an unwire while the member's wake is held.
    fixture.release(&member).await;
    fixture.preparer.close_gate();
    let entered = fixture.preparer.prepared_count();
    let wake = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    fixture.preparer.wait_entered(entered + 1).await;
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;
    let unwire = {
        let handle = fixture.handle.clone();
        let local = member.clone();
        let target = PeerTarget::External(external.clone());
        tokio::spawn(async move { handle.unwire(local, target).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !unwire.is_finished(),
        "the unwire waits for the member's wake while it is held"
    );
    fixture.preparer.open_gate();
    tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task joins")
        .expect("the member wakes");
    tokio::time::timeout(WAIT, unwire)
        .await
        .expect("the unwire answers after the wake")
        .expect("the unwire task joins")
        .expect("the external unwire lands");
    assert!(
        !trusts_external(&fixture.comms(&member).await.peers().await),
        "the woken member's runtime no longer trusts the external peer"
    );
    fixture.finish().await;
}

/// A background completion on an idle member is an empty resume: the wake
/// finds no pending boundary. A mob member's registration is
/// composition-owned, so MeerkatMachine keeps it serving
/// (`ResolveEmptyResumeRetirement` answers `KeepServing`). Nothing is
/// unregistered or released, the member's other background operation keeps
/// running, and a peer message reaches the same materialization, with no wake
/// and no rebuild.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_background_completion_on_an_idle_member_keeps_it_loaded() {
    use meerkat_core::ops_lifecycle::{
        CompletionCursorConsumer, OperationId, OperationKind, OperationResult, OperationSpec,
        OperationStatus, OpsLifecycleRegistry as _, OpsOwnerAdmission,
    };

    let fixture = WakeFixture::new("wake-keep-serving").await;
    let sender = fixture.spawn("keep-sender").await;
    let member = fixture.spawn("keep-member").await;
    fixture.wire(&sender, &member).await;
    // The member is idle on a finished turn: nothing is pending.
    fixture
        .host_turn(&member, &token("keep-warm"), HandlingMode::Queue)
        .await;

    let session = fixture.session(&member).await;
    let machine = MobSessionService::acquire_runtime_adapter(&*fixture.service, None)
        .expect("the service's runtime")
        .expect("a runtime-backed service");
    let registration = machine
        .current_session_registration_witness(&session)
        .await
        .expect("the live member is registered");
    let registry = machine
        .ops_lifecycle_registry(&session)
        .await
        .expect("the member's operation registry");
    let background = |name: &str| OperationSpec {
        id: OperationId::new(),
        kind: OperationKind::BackgroundToolOp,
        owner_session_id: session.clone(),
        display_name: name.to_string(),
        source_label: "member-wake-rows".to_string(),
        operation_source: None,
        child_session_id: None,
        expect_peer_channel: false,
    };
    let finished = background("finished-job");
    let running = background("still-running-job");
    let finished_id = finished.id.clone();
    let running_id = running.id.clone();
    for spec in [finished, running] {
        let id = spec.id.clone();
        registry
            .register_operation(spec)
            .expect("register a background operation");
        registry
            .provisioning_succeeded(&id)
            .expect("the background operation runs");
    }
    let injected_cursor = || {
        registry
            .completion_cursor(CompletionCursorConsumer::RuntimeInjected)
            .expect("the runtime's injected cursor")
            .unwrap_or(0)
    };
    let injected_before = injected_cursor();
    let builds_before = fixture.preparer.prepared_count();

    registry
        .complete_operation(
            &finished_id,
            OperationResult {
                id: finished_id.clone(),
                content: "done".to_string(),
                is_error: false,
                duration_ms: 1,
                tokens_used: 0,
            },
        )
        .expect("the first background operation completes");

    // The runtime injects the completion wake and applies it: an empty
    // resume of the idle session.
    tokio::time::timeout(WAIT, async {
        loop {
            if injected_cursor() > injected_before
                && !machine.session_has_active_inputs(&session).await
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the completion wake is injected and its empty resume applied");

    // A retiring registration would release the member to Dormant: give a
    // teardown the time it takes, and see the member stay Live.
    let key = mob_dsl::AgentIdentity::from_domain(&member);
    let mut machine_state = fixture.handle.machine_state_watch_rx.clone();
    let left_live = tokio::time::timeout(
        STEP,
        machine_state.wait_for(|current| {
            current.member_materialization.get(&key).copied()
                != Some(mob_dsl::MemberMaterializationPhase::Live)
        }),
    )
    .await
    .is_ok();
    assert!(
        !left_live,
        "the member stays Live after the empty resume; it is {:?}",
        fixture.residency(&member)
    );
    let after = machine
        .current_session_registration_witness(&session)
        .await
        .expect("the member's registration is still current");
    assert_eq!(
        after.epoch_id(),
        registration.epoch_id(),
        "the same registration keeps serving: nothing was unregistered"
    );
    assert_eq!(
        registry
            .snapshot(&running_id)
            .expect("read the second operation")
            .map(|operation| operation.status),
        Some(OperationStatus::Running),
        "the member's other background operation keeps running"
    );
    assert_eq!(registry.owner_admission(), Ok(OpsOwnerAdmission::Open));

    let body = token("keep");
    tokio::time::timeout(
        WAIT,
        fixture.handle.send_peer_message(
            sender.clone(),
            member.clone(),
            body.as_str(),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the send answers")
    .expect("the loaded member takes the message");
    assert_eq!(fixture.delivered_count(&member, &body).await, 1);
    assert_eq!(
        fixture.preparer.prepared_count(),
        builds_before,
        "nothing woke or rebuilt the member"
    );
    assert_eq!(
        machine
            .current_session_registration_witness(&session)
            .await
            .map(|current| current.epoch_id().clone()),
        Some(registration.epoch_id().clone()),
        "the message ran on the registration the completion left serving"
    );
    fixture.finish().await;
}

/// A customizer may return a member's external tools in any order, and a
/// wake asks it again. The member lists them in name order, so the woken
/// member's first request carries the tools array it sent before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_lists_the_customizers_tools_in_the_order_it_listed_them_before() {
    let fixture = WakeFixture::new("wake-tool-order").await;
    fixture
        .customizer
        .set_overlay_tools(&["zeta_overlay", "alpha_overlay", "mid_overlay"]);
    let member = fixture.spawn("tool-order-member").await;

    let before_body = token("tool-order-before");
    fixture
        .host_turn(&member, &before_body, HandlingMode::Queue)
        .await;
    let before = fixture.client.tools_of_request_mentioning(&before_body);
    let overlay_before: Vec<&str> = before
        .iter()
        .map(String::as_str)
        .filter(|name| name.ends_with("_overlay"))
        .collect();
    assert_eq!(
        overlay_before,
        ["alpha_overlay", "mid_overlay", "zeta_overlay"],
        "the customizer's tools are listed in name order: {before:?}"
    );

    fixture.release(&member).await;
    let after_body = token("tool-order-after");
    fixture
        .host_turn(&member, &after_body, HandlingMode::Queue)
        .await;
    assert!(
        fixture.customizer.overlay_answers.load(Ordering::SeqCst) >= 2,
        "the wake asked the customizer again, which answered in another order"
    );
    assert_eq!(
        fixture.client.tools_of_request_mentioning(&after_body),
        before,
        "the woken member's first request carries the tools array it sent before"
    );
    fixture.finish().await;
}

/// A member rebuilt on another auth binding (here a wake whose customizer
/// now names one) has that binding persisted as its session's recorded
/// binding before it serves: a read right after the wake, before any turn,
/// sees the new binding, so a follow-up attach or ensure that checks the
/// recorded binding never sees the old one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rebuilt_members_binding_is_recorded_before_it_serves() {
    let fixture = WakeFixture::new_with_config("wake-binding-recorded", |config| {
        config.realm.insert(
            "global".to_string(),
            meerkat_core::RealmConfigSection::from_inline_api_keys(&[("openai", "test-key")]),
        );
    })
    .await;
    let member = fixture.spawn("binding-member").await;
    let session = fixture.session(&member).await;
    let recorded = |metadata: Option<meerkat_core::PersistedSessionMetadataView>| {
        metadata
            .and_then(|view| view.session_metadata)
            .and_then(|metadata| metadata.auth_binding)
    };
    let binding = meerkat_core::AuthBindingRef {
        realm: meerkat_core::RealmId::global(),
        binding: meerkat_core::BindingId::parse("default_openai").expect("binding id"),
        profile: None,
        origin: meerkat_core::BindingOrigin::Configured,
    };
    assert_ne!(
        recorded(
            MobSessionService::load_persisted_session_metadata(&*fixture.service, &session)
                .await
                .expect("read the recorded metadata")
        ),
        Some(binding.clone()),
        "precondition: the member was not built on the binding its wake names"
    );
    fixture.customizer.set_auth_binding(binding.clone());
    fixture.release(&member).await;
    fixture
        .ensure_live(&member)
        .await
        .expect("the released member wakes on the new binding");

    assert_eq!(
        recorded(
            MobSessionService::load_persisted_session_metadata(&*fixture.service, &session)
                .await
                .expect("read the recorded metadata")
        ),
        Some(binding),
        "the woken member's binding is recorded before it runs any turn"
    );
    fixture.finish().await;
}

/// A retirement that starts while its member is being woken closes the wake,
/// and the wake's callers are told the member is retiring (not a fenced
/// lifecycle origin): the retire start removes the member's phase, and its
/// retiring marker is the answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_during_a_wake_answers_its_callers_member_retiring() {
    let fixture = WakeFixture::new("wake-retiring").await;
    let member = fixture.spawn("retiring-member").await;
    fixture.release(&member).await;

    fixture.preparer.close_gate();
    let entered = fixture.preparer.prepared_count();
    let wake = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    fixture.preparer.wait_entered(entered + 1).await;
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Waking))
        .await;

    let retire = {
        let handle = fixture.handle.clone();
        let retired = member.clone();
        tokio::spawn(async move { handle.retire(retired).await })
    };
    let woken = tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake's callers are answered at the retire start")
        .expect("the wake task joins");
    assert!(
        matches!(
            &woken,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::Retiring,
                ..
            })
        ),
        "a wake a retirement closes answers member_retiring: {woken:?}"
    );

    fixture.preparer.open_gate();
    // The retire answers within its own budget (`MEMBER_RETIRE_TOTAL_TIMEOUT`
    // of the test build), and
    // the stages after the wake's provision rolls back can outlast it under
    // load. A retirement still running then answers that it is in progress
    // (or, not yet admitted at the budget, that its admission is pending)
    // and stays owned by the mob, which settles it on its own. Either way it
    // must end `Retired`, and a retire after that answers at once.
    let retired = tokio::time::timeout(WAIT, retire)
        .await
        .expect("the retire answers once the wake's provision rolls back")
        .expect("the retire task joins");
    if let Err(error) = retired {
        assert!(
            matches!(
                error,
                MobError::MemberRetirementInProgress { .. }
                    | MobError::MemberRetirementAdmissionPending { .. }
            ),
            "the member retires: {error:?}"
        );
        let mut settlement = fixture
            .handle
            .retirement_settlement(&member)
            .expect("the owned retirement publishes its settlement");
        let settled = tokio::time::timeout(WAIT, settlement.settled())
            .await
            .expect("the owned retirement settles");
        assert!(
            matches!(settled, Some(crate::runtime::RetirementSettlement::Retired)),
            "the member retires: {settled:?}"
        );
        tokio::time::timeout(WAIT, fixture.handle.retire(member.clone()))
            .await
            .expect("a retire of the retired member answers")
            .expect("a retire of the retired member answers Ok");
    }
    fixture.finish().await;
}

/// The composition carries each registration's epoch on both signals, the
/// binding's (`RuntimeBound`) and the release's
/// (`RuntimeRegistrationReleased`), through the mob's projection. A member
/// registered, released and woken again holds a fresh epoch, and a release
/// that states the earlier registration's epoch, with the same runtime id
/// and fence, is refused at the mob: the member stays Live on its new
/// registration. Were the epoch dropped on both signals, the two absent
/// epochs would match and that stale release would demote the member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_stating_an_earlier_registrations_epoch_is_refused_at_the_mob() {
    let fixture = WakeFixture::new("wake-epoch-aba").await;
    let member = fixture.spawn("epoch-aba-member").await;
    let key = mob_dsl::AgentIdentity::from_domain(&member);
    let epoch = || {
        fixture
            .handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization_epoch
            .get(&key)
            .cloned()
            .flatten()
    };
    let first = epoch().expect("the first registration's epoch reached the mob with its binding");
    let seated = fixture.entry(&member).await;

    // The release demotes the member only when it states the epoch the mob
    // recorded, so the release signal carried it.
    fixture.release(&member).await;
    fixture
        .ensure_live(&member)
        .await
        .expect("a delivery wakes the released member");
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    // The woken registration's binding lands with a fresh epoch.
    let mut state = fixture.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        WAIT,
        state.wait_for(|state| {
            state
                .member_materialization_epoch
                .get(&key)
                .is_some_and(|recorded| recorded.as_ref().is_some_and(|epoch| *epoch != first))
        }),
    )
    .await
    .expect("the new registration's epoch reaches the mob with its binding")
    .expect("the machine state stays published");
    let second = epoch().expect("the new registration's epoch is recorded");
    assert_ne!(first, second, "a new registration has a fresh epoch");
    let woken = fixture.entry(&member).await;
    assert_eq!(
        (&woken.agent_runtime_id, woken.fence_token),
        (&seated.agent_runtime_id, seated.fence_token),
        "the wake restores the same incarnation, so only the epoch tells the registrations apart"
    );

    // The earlier registration's release, routed to the mob the way the
    // runtime routes a final unregister.
    let session = fixture.session(&member).await;
    let machine = MobSessionService::acquire_runtime_adapter(&*fixture.service, None)
        .expect("the service's runtime")
        .expect("a runtime-backed service");
    let dispatcher = machine
        .session_composition_signal_dispatcher_for_test(&session)
        .await
        .expect("the member's registration routes its signals to the mob");
    meerkat_runtime::meerkat_machine::composition::dispatch_routed_signal(
        &dispatcher,
        meerkat_runtime::meerkat_machine::composition::MeerkatSeamSignal::RuntimeRegistrationReleased {
            agent_runtime_id: Some(meerkat_runtime::meerkat_machine::dsl::AgentRuntimeId::from(
                mob_dsl::AgentRuntimeId::from_domain(&seated.agent_runtime_id).0,
            )),
            fence_token: Some(meerkat_runtime::meerkat_machine::dsl::FenceToken::from(
                seated.fence_token.get(),
            )),
            runtime_epoch_id: Some(meerkat_runtime::meerkat_machine::dsl::RuntimeEpochId(
                first.0.clone(),
            )),
        },
    )
    .await
    .expect("the stale release reaches the mob");
    // The actor handles its commands in order: a poll answered after the
    // signal was queued was handled after it.
    fixture
        .handle
        .poll_events(0, 1)
        .await
        .expect("an actor round trip after the signal");

    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "a release stating an earlier registration's epoch demotes nothing"
    );
    assert_eq!(
        epoch(),
        Some(second),
        "the mob keeps the new registration's epoch"
    );
    fixture.finish().await;
}

/// A release in the window after a member's spawn committed it Live and
/// before the routed binding recorded its registration's epoch keeps the
/// member's session: MobMachine answers that the member is not yet
/// releasable, the release is refused retryably and nothing is closed. Once
/// the binding landed, the same release makes the member dormant.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_before_the_binding_lands_keeps_the_session_and_a_retry_releases_it() {
    let fixture = WakeFixture::new("wake-release-window").await;
    let member = AgentIdentity::from(format!("release-window-{}", Uuid::new_v4().simple()));
    let binding = crate::runtime::composition::ready_signal_test_hold::hold(member.as_str());
    let member = fixture.spawn_as(member).await;
    let key = mob_dsl::AgentIdentity::from_domain(&member);
    let epoch_recorded = |state: &mob_dsl::MobMachineState| {
        state
            .member_materialization_epoch
            .get(&key)
            .is_some_and(Option::is_some)
    };
    assert!(
        !epoch_recorded(&fixture.handle.machine_state_watch_rx.borrow()),
        "the held binding has not recorded the registration's epoch"
    );

    let refused = tokio::time::timeout(WAIT, fixture.handle.release_member(&member))
        .await
        .expect("the release answers");
    assert!(
        matches!(&refused, Err(MobError::LifecycleOperationPending { .. })),
        "a release before the binding lands is refused retryably: {refused:?}"
    );
    let session = fixture.session(&member).await;
    assert!(
        MobSessionService::live_session_actor_registered(&*fixture.service, &session)
            .await
            .expect("live session read"),
        "the refused release closed nothing"
    );
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );

    binding.send(true).expect("release the held binding");
    let mut state = fixture.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(WAIT, state.wait_for(epoch_recorded))
        .await
        .expect("the binding records the registration's epoch in time")
        .expect("the machine state stays published");

    fixture.release(&member).await;
    fixture.finish().await;
}

/// A routed binding refusal of an abandoned wake attempt that lands while a
/// newer wake of the member is in flight is answered stale: the routed flush
/// drops it, the newer wake keeps its attempt and finishes, and the mob
/// stays up. Before the attempt fence, the late refusal broke the member
/// and closed the newer wake's attempt; with the fence but no stale handling
/// in the flush, the mob actor would exit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_late_binding_refusal_of_an_abandoned_attempt_leaves_the_newer_wake_running() {
    let fixture = WakeFixture::new("wake-late-refusal").await;
    let member = fixture.spawn("late-refusal-member").await;
    let seated = fixture.entry(&member).await;
    let session = fixture.session(&member).await;
    fixture.release(&member).await;
    let key = mob_dsl::AgentIdentity::from_domain(&member);
    let open_attempt = || {
        fixture
            .handle
            .machine_state_watch_rx
            .borrow()
            .member_wake_attempts
            .get(&key)
            .copied()
    };
    let wake_in_background = || {
        let handle = fixture.handle.clone();
        let member = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&member).await })
    };

    // The first wake is held in its build preparation, then refused
    // retryably: its attempt is abandoned and the member is Dormant again.
    fixture.preparer.close_gate();
    fixture.preparer.answer_with(PreparerAnswer::Retryable);
    let first_wake = wake_in_background();
    fixture.preparer.wait_entered(1).await;
    let abandoned = open_attempt().expect("the first wake's attempt is open");
    fixture.preparer.open_gate();
    let _ = tokio::time::timeout(WAIT, first_wake)
        .await
        .expect("the first wake answers")
        .expect("the first wake task joins");
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Dormant))
        .await;
    // MobMachine holds the member's wakes for the build preparation its
    // host asked to retry; the host retries it, so the newer wake asks
    // again.
    fixture
        .handle
        .resolve_member_build_preparation(&member)
        .await
        .expect("the host retries the build preparation");

    // The newer wake is held in its build preparation.
    fixture.preparer.close_gate();
    fixture.preparer.answer_with(PreparerAnswer::Prepared);
    let newer_wake = wake_in_background();
    fixture.preparer.wait_entered(2).await;
    let current = open_attempt().expect("the newer wake's attempt is open");
    assert_ne!(current, abandoned, "each wake has its own attempt");

    // The abandoned attempt's binding request reaches the runtime late. The
    // member's session has no registration while the newer wake is held,
    // so the runtime refuses it.
    let late = crate::runtime::composition::MobSeamEffect::routed(
        mob_dsl::MobMachineEffect::RequestRuntimeBinding {
            agent_identity: key.clone(),
            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(&seated.agent_runtime_id),
            fence_token: mob_dsl::FenceToken(seated.fence_token.get()),
            generation: Some(mob_dsl::Generation(seated.generation.get())),
            session_id: mob_dsl::SessionId::from_domain(&session),
            attempt: Some(abandoned),
        },
    )
    .expect("a binding request is a routed effect");
    fixture
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::QueueRoutedEffectForTest {
            effect: late,
            reply_tx,
        })
        .await
        .expect("queue the late binding request")
        .await
        .expect("the actor answers the queue command")
        .expect("the actor queues the late binding request");
    // The boundary flush after the queue command dispatched it; a poll
    // answered after that flush proves the actor is still running.
    fixture
        .handle
        .poll_events(0, 1)
        .await
        .expect("the mob actor survives the late refusal");
    assert_eq!(
        open_attempt(),
        Some(current),
        "the newer wake keeps its attempt"
    );
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Waking)
    );

    fixture.preparer.open_gate();
    tokio::time::timeout(WAIT, newer_wake)
        .await
        .expect("the newer wake answers")
        .expect("the newer wake task joins")
        .expect("the newer wake finishes");
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(
        fixture.handle.status().await.expect("mob status"),
        MobState::Running
    );
    fixture.finish().await;
}

/// A wake queued from a member-effect completion, not from a command,
/// starts with no further command: the actor starts the materializations
/// MobMachine handed off on every loop pass, not only after a command, so a
/// first touch never waits for an unrelated command.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_queued_from_a_member_effect_completion_starts_with_no_further_command() {
    let fixture = WakeFixture::new("wake-from-effect").await;
    let member = fixture.spawn("from-effect-member").await;
    fixture.release(&member).await;

    fixture
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::WakeMemberFromEffectForTest {
            agent_identity: member.clone(),
            reply_tx,
        })
        .await
        .expect("send the effect-completion wake")
        .await
        .expect("the actor answers")
        .expect("the actor dispatched the effect");

    // No further command is sent: the member is woken all the same.
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    fixture.finish().await;
}

/// Every path that keeps a member's live actor instead of rebuilding it (a
/// Resume-mode spawn, a restore that keeps the actor or a live successor, a
/// wake's live successor, a restore or a warm reload whose build found the
/// member's session already live, and the explicit resume of a mob stopped
/// in this process, at its preparation and at its already-live observation)
/// calls the one shared binding check, so none of them keeps an
/// actor that runs another binding than the member's spec. Where a restore,
/// a wake or a reload records the member broken on a conflict, it also
/// retires the live actor, so no surface reaches the old binding. Read from
/// the shipped source with a lexer pass (comments and literals blanked,
/// test-only items removed), never a text search.
#[test]
fn every_live_actor_reuse_path_calls_the_shared_binding_check() {
    use super::fail_stop_cause::{function_body, shipped_code, whole_identifier};

    const CHECK: &str = "verify_live_actor_auth_binding";
    // A path that records the member broken on a conflict retires its live
    // actor through either shared retire.
    const RETIRES: [&str; 2] = [
        "refuse_conflicting_live_actor",
        "retire_conflicting_live_actor",
    ];
    let runtime = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    )
    .join("src")
    .join("runtime");
    // (file, the item the function is declared in, its signature, whether a
    // conflict there retires the live actor)
    let paths = [
        (
            "actor.rs",
            None,
            "async fn enqueue_spawn_with_origin(",
            false,
        ),
        (
            "actor.rs",
            Some("impl ExplicitResumePreparationContext"),
            "async fn prepare(",
            false,
        ),
        (
            "actor.rs",
            None,
            "fn spawn_explicit_resume_member_observation(",
            true,
        ),
        // The two restore functions below are named by the functions that
        // hold their bodies (each is built in a frame of its own).
        (
            "builder.rs",
            None,
            "async fn restore_resumed_member_body(",
            true,
        ),
        (
            "builder.rs",
            None,
            "async fn provision_durable_member_restore_body(",
            true,
        ),
        (
            "builder.rs",
            None,
            "async fn restore_member_on_successor(",
            true,
        ),
        (
            "actor/member_wake_turn.rs",
            None,
            "async fn plan_member_wake(",
            true,
        ),
        (
            "actor/reload_revival.rs",
            None,
            "async fn commit_warm_revival(",
            true,
        ),
    ];
    for (file, within, signature, retires) in paths {
        let source = std::fs::read_to_string(runtime.join(file))
            .unwrap_or_else(|error| panic!("read {file}: {error}"));
        let code = shipped_code(&source);
        let from = within.map_or(0, |item| {
            code.find(item)
                .unwrap_or_else(|| panic!("{file} has no shipped `{item}`"))
        });
        let body = function_body(&code[from..], signature)
            .map(|body| from + body.start..from + body.end)
            .unwrap_or_else(|| panic!("{file} has no shipped `{signature}`"));
        let calls = |name: &str| {
            code[body.clone()]
                .match_indices(name)
                .any(|(offset, found)| whole_identifier(&code, body.start + offset, found))
        };
        assert!(
            calls(CHECK),
            "{file} `{signature}` keeps a live actor without calling {CHECK}"
        );
        if retires {
            assert!(
                RETIRES.iter().any(|retire| calls(retire)),
                "{file} `{signature}` records a binding conflict without retiring the live actor"
            );
        }
    }
}

/// A transient failure of one of a woken member's wiring edges never breaks
/// or un-wakes the member: the wake closes Live and the member serves, the
/// edge is owed a repair in MobMachine, and the repair timer re-realizes it,
/// after which the owed repair is cleared and the member reaches its peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_transient_edge_failure_at_a_wake_is_repaired_and_the_member_keeps_serving() {
    let fixture = WakeFixture::new("wake-edge-repair").await;
    let member = fixture.spawn("edge-repair-member").await;
    let peer = fixture.spawn("edge-repair-peer").await;
    fixture.wire(&member, &peer).await;
    fixture.release(&member).await;
    let edge = mob_dsl::WiringEdge::new(
        mob_dsl::AgentIdentity::from_domain(&member),
        mob_dsl::AgentIdentity::from_domain(&peer),
    );

    crate::runtime::actor::member_wake_turn::fail_next_wake_edge_for_test(&member);
    fixture
        .ensure_live(&member)
        .await
        .expect("the wake closes Live although one of its edges failed");
    let mut state = fixture.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        STEP,
        state.wait_for(|state| state.owed_edge_repairs.contains(&edge)),
    )
    .await
    .expect("the failed edge is owed a repair")
    .expect("the machine state stays published");

    let body = token("edge-repair-turn");
    fixture.host_turn(&member, &body, HandlingMode::Queue).await;
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "the member serves while its edge is owed"
    );

    tokio::time::timeout(
        WAIT,
        state.wait_for(|state| !state.owed_edge_repairs.contains(&edge)),
    )
    .await
    .expect("the repair timer realizes the edge")
    .expect("the machine state stays published");
    let peer_body = token("edge-repair-peer-message");
    fixture
        .raw_peer_send(&member, &peer, &peer_body)
        .await
        .expect("the repaired edge carries the member's message");
    assert_eq!(fixture.delivered_count(&peer, &peer_body).await, 1);
    fixture.finish().await;
}

/// Write one operator instruction for every member at `revision`, and wait
/// until the mob has recorded it in `member`'s stored session: the member's
/// session is written by it, whether the member is dormant or being woken.
async fn record_operator_instruction_in(
    fixture: &WakeFixture,
    member: &AgentIdentity,
    revision: u64,
) {
    use crate::operator_instruction::{
        OperatorInstructionStatusQuery, OperatorInstructionTarget, OperatorInstructionWrite,
    };

    let receipt = tokio::time::timeout(
        WAIT,
        fixture
            .handle
            .set_operator_instruction(OperatorInstructionWrite {
                slot: meerkat_core::InstructionSlot {
                    namespace: meerkat_core::InstructionNamespace::new("app.example")
                        .expect("namespace"),
                    key: meerkat_core::InstructionKey::new("tone").expect("key"),
                },
                revision: meerkat_core::InstructionRevision::new(revision).expect("revision"),
                body: format!("Answer formally (revision {revision})."),
                content_sha256: None,
                target: OperatorInstructionTarget::Mob,
            }),
    )
    .await
    .expect("the instruction write answers")
    .expect("the instruction write commits");
    tokio::time::timeout(WAIT, async {
        loop {
            let recorded = fixture
                .handle
                .operator_instruction_status(OperatorInstructionStatusQuery {
                    agent_identity: Some(member.clone()),
                    ..Default::default()
                })
                .await
                .expect("the status read answers")
                .members
                .into_iter()
                .find(|status| &status.agent_identity == member)
                .and_then(|status| status.delivery.recorded_generation);
            if recorded == Some(receipt.generation) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the mob records the instruction in the member's stored session");
}

/// A member whose stored session is written under every resume verdict of
/// its wake is refused for a retry, not broken, and the mob's wiring toward
/// it stands. Here the mob records an operator instruction in the member's
/// session each time the host's build preparation is asked, which is after
/// the wake's verdict and before its provision. The wake ends with the
/// retryable refusal and the member is dormant. Its peer then wakes with no
/// edge repair owed toward it, and the peer's own message over the wire they
/// share wakes the member, now that its session rests, and reaches it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_refused_for_a_session_written_at_every_verdict_keeps_its_wiring() {
    let fixture = WakeFixture::new("wake-written-session-wiring").await;
    let member = fixture.spawn("written-session-member").await;
    let peer = fixture.spawn("written-session-peer").await;
    fixture.wire(&member, &peer).await;
    fixture.release(&peer).await;
    fixture.release(&member).await;
    let edge = mob_dsl::WiringEdge::new(
        mob_dsl::AgentIdentity::from_domain(&member),
        mob_dsl::AgentIdentity::from_domain(&peer),
    );

    fixture.preparer.step_preparations();
    let asked_before = fixture.preparer.entered_count();
    let waking = {
        let handle = fixture.handle.clone();
        let member = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&member).await })
    };
    let mut written = 0_usize;
    let woken = loop {
        let held = tokio::time::timeout(WAIT, async {
            loop {
                if waking.is_finished() {
                    return false;
                }
                if fixture.preparer.entered_count() > asked_before + written {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the wake answers or asks for another build preparation");
        if !held {
            break waking.await.expect("the wake's task ends");
        }
        assert!(
            written < 16,
            "the wake takes a bounded number of verdicts: {written} so far"
        );
        written += 1;
        // The session is written under the verdict this build stands on.
        record_operator_instruction_in(&fixture, &member, written as u64).await;
        fixture.preparer.let_one_preparation_go();
    };
    fixture.preparer.stop_stepping();
    let residency_after_the_wake = fixture.residency(&member);

    let peer_woken = fixture.ensure_live(&peer).await;
    let edge_owed = fixture
        .handle
        .machine_state_watch_rx
        .borrow()
        .owed_edge_repairs
        .contains(&edge);
    let peer_lists_the_member = match &peer_woken {
        Ok(()) => fixture.lists_peer(&peer, &member).await,
        Err(_) => false,
    };
    let body = token("written-session-peer-message");
    let sent = if peer_lists_the_member {
        Some(fixture.raw_peer_send(&peer, &member, &body).await)
    } else {
        None
    };
    let delivered = match &sent {
        Some(Ok(SendReceipt::PeerMessageSent { .. })) => {
            Some(fixture.delivered_count(&member, &body).await)
        }
        _ => None,
    };
    let residency_after_the_message = fixture.residency(&member);

    assert!(
        matches!(
            &woken,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::ResumeGateUnavailable,
                ..
            })
        ) && residency_after_the_wake == Some(mob_dsl::MemberMaterializationPhase::Dormant)
            && (2..=8).contains(&written)
            && peer_woken.is_ok()
            && !edge_owed
            && peer_lists_the_member
            && delivered == Some(1)
            && residency_after_the_message == Some(mob_dsl::MemberMaterializationPhase::Live),
        "a member whose session was written under every verdict of its wake lost its wiring: \
         the wake answered {woken:?} after {written} written verdict(s) (the retryable refusal \
         after a bounded number, more than one, expected) and left the member \
         {residency_after_the_wake:?} (Dormant expected); its peer's wake answered \
         {peer_woken:?}; an edge repair toward the member is owed: {edge_owed} (false \
         expected); the woken peer lists the member among its peers: {peer_lists_the_member} \
         (true expected); the peer's message over the wire answered {sent:?} (none: not sent \
         for want of a route) and reached the member {delivered:?} time(s) (once expected), \
         which is then {residency_after_the_message:?} (Live expected)"
    );
    fixture.finish().await;
}

/// A member woken among Dormant neighbours realizes its own side of each
/// edge to them (each Dormant end realizes its side at its own wake), so
/// every edge is reported realized: the member owes no edge repair, no
/// repair timer is armed (only an owed repair arms one), and the neighbours
/// stay Dormant.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_waking_among_dormant_neighbours_owes_no_edge_repairs() {
    let fixture = WakeFixture::new("wake-dormant-neighbours").await;
    let member = fixture.spawn("dormant-neighbours-member").await;
    let first = fixture.spawn("dormant-neighbour-one").await;
    let second = fixture.spawn("dormant-neighbour-two").await;
    fixture.wire(&member, &first).await;
    fixture.wire(&member, &second).await;
    fixture.release(&first).await;
    fixture.release(&second).await;
    fixture.release(&member).await;

    fixture
        .ensure_live(&member)
        .await
        .expect("the member wakes among dormant neighbours");
    {
        let state = fixture.handle.machine_state_watch_rx.borrow();
        assert!(
            state.owed_edge_repairs.is_empty() && state.owed_external_edge_repairs.is_empty(),
            "an edge to a dormant neighbour is realized on the live side, never owed: {:?}",
            state.owed_edge_repairs
        );
    }
    for neighbour in [&first, &second] {
        assert_eq!(
            fixture.residency(neighbour),
            Some(mob_dsl::MemberMaterializationPhase::Dormant),
            "the member's wake leaves its neighbours dormant"
        );
    }
    fixture.finish().await;
}

/// A woken member's edges to Dormant neighbours are realized a chunk at a
/// time, each chunk one machine step: at two edges a chunk, five neighbours
/// take three batches of two, two and one edges, the turn yielding to the
/// actor between them. The woken member then trusts every neighbour's
/// durable endpoint, no edge owes a repair, and the neighbours stay Dormant.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_woken_among_dormant_neighbours_realizes_its_edges_a_chunk_at_a_time() {
    let fixture = WakeFixture::new("wake-topology-chunks").await;
    let member = fixture.spawn("chunked-member").await;
    let mut neighbours = Vec::new();
    for index in 0..5 {
        let neighbour = fixture.spawn(&format!("chunked-neighbour-{index}")).await;
        fixture.wire(&member, &neighbour).await;
        neighbours.push(neighbour);
    }
    for neighbour in &neighbours {
        fixture.release(neighbour).await;
    }
    fixture.release(&member).await;
    crate::runtime::actor::wake_topology::set_wake_topology_chunk_for_test(
        fixture.handle.mob_id(),
        2,
    );

    fixture
        .ensure_live(&member)
        .await
        .expect("the member wakes among dormant neighbours");
    assert_eq!(
        crate::runtime::actor::wake_topology::wake_topology_batches_for_test(
            fixture.handle.mob_id()
        ),
        vec![2, 2, 1],
        "each chunk of the woken member's edges is one machine step"
    );
    let trusted = fixture
        .comms(&member)
        .await
        .peers()
        .await
        .into_iter()
        .map(|peer| peer.peer_id.to_string())
        .collect::<BTreeSet<_>>();
    {
        let state = fixture.handle.machine_state_watch_rx.borrow();
        for neighbour in &neighbours {
            let peer_id = state
                .member_peer_ids
                .get(&mob_dsl::AgentIdentity::from_domain(neighbour))
                .expect("the neighbour's recorded endpoint");
            assert!(
                trusted.contains(&peer_id.0),
                "the woken member trusts {neighbour}'s durable endpoint: {trusted:?}"
            );
        }
        assert!(
            state.owed_edge_repairs.is_empty(),
            "no edge owes a repair: {:?}",
            state.owed_edge_repairs
        );
    }
    for neighbour in &neighbours {
        assert_eq!(
            fixture.residency(neighbour),
            Some(mob_dsl::MemberMaterializationPhase::Dormant),
            "the member's wake leaves its neighbours dormant"
        );
    }
    fixture.finish().await;
}

/// A mob over an in-memory session service (one that keeps no durable
/// sessions), with a real factory and real in-process comms: a member's
/// session exists only while the member is materialized.
struct InMemoryWakeFixture {
    _root: tempfile::TempDir,
    handle: MobHandle,
    client: ScriptedClient,
}

impl InMemoryWakeFixture {
    async fn new(label: &str) -> Self {
        let root = tempfile::Builder::new()
            .prefix("meerkat-member-wake-in-memory-")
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
        let client = ScriptedClient::new();
        let mut builder = meerkat::FactoryAgentBuilder::new(factory, config);
        builder.default_llm_client = Some(Arc::new(client.clone()));
        let service = Arc::new(meerkat_session::EphemeralSessionService::new(builder, 16));
        let handle = MobBuilder::new(wake_rows_definition(label), MobStorage::in_memory())
            .with_session_service(service)
            .allow_ephemeral_sessions(true)
            .with_default_llm_client(Arc::new(client.clone()))
            .create()
            .await
            .expect("create the mob");
        Self {
            _root: root,
            handle,
            client,
        }
    }

    /// Spawn one turn-driven worker and wait until it is Live and its
    /// registration's binding landed, so it can be released.
    async fn spawn(&self, label: &str) -> AgentIdentity {
        let identity = AgentIdentity::from(format!("{label}-{}", Uuid::new_v4().simple()));
        tokio::time::timeout(
            WAIT,
            self.handle
                .spawn_spec(SpawnMemberSpec::new("worker", identity.clone())),
        )
        .await
        .expect("the spawn answers")
        .expect("spawn the worker");
        let key = mob_dsl::AgentIdentity::from_domain(&identity);
        let mut state = self.handle.machine_state_watch_rx.clone();
        let ready = tokio::time::timeout(
            WAIT,
            state.wait_for(|state| {
                state.member_materialization.get(&key).copied()
                    == Some(mob_dsl::MemberMaterializationPhase::Live)
                    && state
                        .member_materialization_epoch
                        .get(&key)
                        .is_some_and(Option::is_some)
            }),
        )
        .await;
        assert!(
            matches!(ready, Ok(Ok(_))),
            "member {identity} never became Live with its binding landed"
        );
        identity
    }

    fn residency(&self, identity: &AgentIdentity) -> Option<mob_dsl::MemberMaterializationPhase> {
        self.handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&mob_dsl::AgentIdentity::from_domain(identity))
            .copied()
    }

    /// The member's durable endpoint and its restore failure, if any.
    fn endpoint_and_failure(
        &self,
        identity: &AgentIdentity,
    ) -> (Option<mob_dsl::MemberPeerEndpoint>, Option<String>) {
        let key = mob_dsl::AgentIdentity::from_domain(identity);
        let state = self.handle.machine_state_watch_rx.borrow();
        (
            state.member_peer_endpoints.get(&key).cloned(),
            state.member_restore_failures.get(&key).cloned(),
        )
    }

    async fn session(&self, identity: &AgentIdentity) -> SessionId {
        self.handle
            .resolve_bridge_session_id(identity)
            .await
            .expect("a session-bound member")
    }

    async fn entry(&self, identity: &AgentIdentity) -> RosterEntry {
        self.handle
            .get_member(identity)
            .await
            .expect("roster read")
            .expect("a seated member")
    }

    /// Admit one host turn on `identity` without waiting for it.
    async fn start_turn(&self, identity: &AgentIdentity, text: &str) -> WorkTurnHandle {
        let entry = self.entry(identity).await;
        tokio::time::timeout(
            WAIT,
            self.handle.start_work_with_mode(
                entry.agent_runtime_id,
                entry.fence_token,
                WorkRef::new(),
                WorkSpec::new(text, WorkOrigin::Internal),
                HandlingMode::Queue,
            ),
        )
        .await
        .expect("the delivery is admitted in time")
        .expect("the delivery is admitted")
    }

    async fn ensure_live(&self, identity: &AgentIdentity) -> Result<(), MobError> {
        tokio::time::timeout(WAIT, self.handle.ensure_member_live(identity))
            .await
            .expect("the wake answers")
    }

    async fn host_turn(&self, identity: &AgentIdentity, text: &str) {
        let turn = self.start_turn(identity, text).await;
        tokio::time::timeout(WAIT, turn.wait())
            .await
            .expect("the turn finishes")
            .expect("the turn succeeds");
    }

    /// Release `identity` once it is quiescent: a release refused retryably
    /// because its last turn's input has not reached its terminal yet is
    /// asked again.
    async fn release_when_quiescent(&self, identity: &AgentIdentity) {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            match tokio::time::timeout(WAIT, self.handle.release_member(identity))
                .await
                .expect("the release answers")
            {
                Ok(()) => return,
                Err(MobError::LifecycleOperationPending { .. })
                    if tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => panic!("release the quiescent member: {error:?}"),
            }
        }
    }

    async fn finish(self) {
        self.client.release();
        let _ = tokio::time::timeout(WAIT, self.handle.shutdown()).await;
    }
}

/// On a session service that keeps no durable sessions, a member's session
/// exists only while the member is materialized. A release keeps such a
/// member materialized and serving: it is refused retryably while the
/// member's turn runs, and otherwise answers with nothing released.
/// The member's next delivery finds it live on the same session, at the same
/// incarnation and endpoint, and its turns continue that session's
/// transcript. Releasing it would have discarded the session, and its next
/// wake could only build a new session whose comms identity its durable
/// endpoint refuses: the member would read Broken.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_without_durable_sessions_keeps_the_member_live_on_its_session() {
    let fixture = InMemoryWakeFixture::new("wake-in-memory-release").await;
    let member = fixture.spawn("in-memory-release").await;
    let before = fixture.entry(&member).await;
    let session = fixture.session(&member).await;
    let (endpoint, failure) = fixture.endpoint_and_failure(&member);
    assert!(
        endpoint.is_some(),
        "a spawned member has a durable endpoint"
    );
    assert_eq!(failure, None);
    let first = token("in-memory-first");
    fixture.host_turn(&member, &first).await;

    // Work in flight: refused retryably, nothing changes.
    fixture.client.block();
    let started_before = fixture.client.started_count();
    let busy = fixture.start_turn(&member, &token("in-memory-busy")).await;
    fixture.client.wait_started(started_before + 1).await;
    let refused = tokio::time::timeout(WAIT, fixture.handle.release_member(&member))
        .await
        .expect("the release answers");
    assert!(
        matches!(refused, Err(MobError::LifecycleOperationPending { .. })),
        "a release with work in flight is refused retryably: {refused:?}"
    );
    fixture.client.release();
    tokio::time::timeout(WAIT, busy.wait())
        .await
        .expect("the turn finishes")
        .expect("the turn succeeds");

    // Quiescent: answered, and nothing is released.
    fixture.release_when_quiescent(&member).await;
    let woken = fixture.ensure_live(&member).await;
    let (endpoint_after, failure_after) = fixture.endpoint_and_failure(&member);
    assert!(
        woken.is_ok() && failure_after.is_none(),
        "the released member's next delivery finds it on its session, not Broken: \
         {woken:?}, restore failure {failure_after:?}"
    );
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "the member stays materialized"
    );
    assert_eq!(
        fixture.session(&member).await,
        session,
        "no new session is minted"
    );
    let after = fixture.entry(&member).await;
    assert_eq!(
        (after.agent_runtime_id, after.generation, after.fence_token),
        (
            before.agent_runtime_id,
            before.generation,
            before.fence_token
        ),
        "the member keeps its incarnation"
    );
    assert_eq!(endpoint_after, endpoint, "the member keeps its endpoint");

    // Its next turn continues the same session's transcript.
    let second = token("in-memory-second");
    fixture.host_turn(&member, &second).await;
    let requests = fixture.client.requests.lock().expect("recorded requests");
    let carrying_second = requests
        .iter()
        .map(|request| format!("{:?}", request.messages))
        .filter(|messages| messages.contains(&second))
        .collect::<Vec<_>>();
    assert!(
        !carrying_second.is_empty()
            && carrying_second
                .iter()
                .all(|messages| messages.contains(&first)),
        "the turn after the release runs on the session that holds the first turn"
    );
    drop(requests);
    fixture.finish().await;
}

/// A kickoff status notice is content: a live member's kickoff notices to a
/// wired Dormant peer wake that peer once and are delivered, never dropped.
/// The notice leaves through the sender's own comms send, and the
/// recipient's wake route wakes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kickoff_notices_to_a_dormant_peer_wake_it_once() {
    let fixture = WakeFixture::new_with(
        "wake-kickoff-notice",
        |_| {},
        |definition| {
            definition.wiring.role_wiring = vec![RoleWiringRule {
                a: ProfileName::from("worker"),
                b: ProfileName::from("worker"),
            }];
        },
    )
    .await;
    let dormant = fixture.spawn("notice-dormant").await;
    fixture.release(&dormant).await;

    // A new autonomous worker is wired to the dormant one by the role rule
    // at its spawn, before its kickoff starts, so its kickoff notices go to
    // the dormant peer.
    let live = AgentIdentity::from(format!("notice-live-{}", Uuid::new_v4().simple()));
    let mut spec = SpawnMemberSpec::new("worker", live.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::AutonomousHost);
    tokio::time::timeout(WAIT, fixture.handle.spawn_spec(spec))
        .await
        .expect("the spawn answers")
        .expect("spawn the live member");
    fixture
        .handle
        .wait_for_members_kickoff_complete(std::slice::from_ref(&live), Some(WAIT))
        .await
        .expect("the live member's kickoff resolves");
    fixture
        .wait_residency(&dormant, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    let builds = fixture
        .preparer
        .prepared()
        .into_iter()
        .filter(|build| build.identity == dormant)
        .count();
    assert_eq!(builds, 1, "the notices woke the dormant peer once");
    fixture.finish().await;
}

/// How long an actor command may take to answer while a kickoff notice is
/// being delivered to a peer that is not live; a stop and a destroy, which
/// do more than one actor step, are held to it too. The bound has two things
/// to tell apart. An actor that is free answers within its own inline step
/// budget (2 s), and on a loaded host its answers have taken up to eight and
/// a half seconds with nothing held (a stop; a destroy, which retires the
/// active members and clears the mob's persisted storage before it answers).
/// A notice awaited on the actor holds it for as long as the notice's send
/// lasts: the sender's whole send budget (30 s) where the peer cannot be
/// woken, and until the row lets the send go where the row holds it, which
/// these rows do only after they have measured. The bound stands between
/// the two, clear of both: no wait can be put in its place, because what
/// these rows assert is the time itself.
const ACTOR_ANSWER_BOUND: Duration = Duration::from_secs(20);
/// The longest a row waits for one actor command before it reports the
/// actor as held.
const ACTOR_HELD_CAP: Duration = Duration::from_mins(2);
/// How long a row waits for a kickoff notice it expects to arrive, or for a
/// notice's send to start. The wait ends as soon as the fact is there. It is
/// shorter than the sender's send budget (30 s), so that a notice which was
/// sent only after an earlier notice of the same member and peer had run
/// that budget out still fails its row. And it is longer than the five
/// seconds these waits had, which a loaded host does not always meet with
/// nothing wrong: a started notice that joined its peer's wake was still
/// absent 5.3 s after the peer was live.
const NOTICE_WAIT: Duration = Duration::from_secs(20);

/// A mob whose workers are wired to each other by role at their spawn, so a
/// new worker's kickoff notices go to every worker seated before it.
async fn kickoff_notice_fixture(label: &str) -> WakeFixture {
    WakeFixture::new_with(
        label,
        |_| {},
        |definition| {
            definition.wiring.role_wiring = vec![RoleWiringRule {
                a: ProfileName::from("worker"),
                b: ProfileName::from("worker"),
            }];
        },
    )
    .await
}

/// Spawn an autonomous worker: its first message is its kickoff, and its
/// kickoff run starts at its spawn.
async fn spawn_kickoff_member(fixture: &WakeFixture, label: &str) -> AgentIdentity {
    let member = AgentIdentity::from(format!("{label}-{}", Uuid::new_v4().simple()));
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::AutonomousHost);
    tokio::time::timeout(WAIT, fixture.handle.spawn_spec(spec))
        .await
        .expect("the spawn answers")
        .expect("spawn the kickoff member");
    member
}

/// A released (Dormant) worker whose next wake holds between its applied
/// plan and its readiness until the returned sender sends `true`: Waking,
/// its comms runtime built, its readiness owed.
async fn peer_held_at_wake_readiness(
    fixture: &WakeFixture,
    label: &str,
) -> (AgentIdentity, tokio::sync::watch::Sender<bool>) {
    let peer = fixture.spawn(label).await;
    fixture.release(&peer).await;
    let readiness = crate::runtime::actor::member_wake_turn::hold_wake_readiness_for_test(&peer);
    (peer, readiness)
}

/// Wait until `peer`'s wake applied its plan (Bound).
async fn wait_wake_bound(fixture: &WakeFixture, peer: &AgentIdentity) {
    let key = mob_dsl::AgentIdentity::from_domain(peer);
    let mut state = fixture.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        WAIT,
        state.wait_for(|state| state.member_wake_bound.contains(&key)),
    )
    .await
    .expect("the peer's wake reaches its Bound step")
    .expect("the machine state stays published");
}

/// Wait until MobMachine holds `member`'s kickoff Started: the transition is
/// committed and published, and its notice is the actor's next act.
async fn wait_kickoff_started(fixture: &WakeFixture, member: &AgentIdentity) {
    let key = mob_dsl::AgentIdentity::from_domain(member);
    let mut state = fixture.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        ACTOR_HELD_CAP,
        state.wait_for(|state| state.member_kickoff_started.contains(&key)),
    )
    .await
    .expect("the member's kickoff resolves Started")
    .expect("the machine state stays published");
}

/// How long one cheap actor command (the mob's phase read) takes to answer;
/// [`ACTOR_HELD_CAP`] when it has not answered by then.
async fn actor_answer_time(fixture: &WakeFixture) -> Duration {
    let asked = Instant::now();
    match tokio::time::timeout(ACTOR_HELD_CAP, fixture.handle.status()).await {
        Ok(_) => asked.elapsed(),
        Err(_) => ACTOR_HELD_CAP,
    }
}

/// The kickoff notices of `from` that `peer`'s transcript holds, by kind and
/// in transcript order, as the visible lifecycle notices its runtime
/// appended.
async fn kickoff_notice_kinds(
    fixture: &WakeFixture,
    peer: &AgentIdentity,
    from: &AgentIdentity,
) -> Vec<String> {
    let session = fixture.session(peer).await;
    let transcript = fixture.transcript(&session).await;
    transcript
        .split("Peer lifecycle notice from ")
        .skip(1)
        .filter_map(|notice| {
            let (sender, rest) = notice.split_once("Kind: ")?;
            if !sender.contains(from.as_str()) {
                return None;
            }
            let kind = rest
                .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '.' || ch == '_'))
                .next()?;
            kind.starts_with("mob.kickoff_").then(|| kind.to_string())
        })
        .collect()
}

/// The starting and started kickoff notices of `from` that `peer`'s
/// transcript holds, in transcript order.
async fn kickoff_notices_received(
    fixture: &WakeFixture,
    peer: &AgentIdentity,
    from: &AgentIdentity,
) -> Vec<String> {
    kickoff_notice_kinds(fixture, peer, from)
        .await
        .into_iter()
        .filter(|kind| {
            matches!(
                kind.as_str(),
                "mob.kickoff_starting" | "mob.kickoff_started"
            )
        })
        .collect()
}

/// The notices every pair of `peers` and `members` holds, once each pair
/// holds its started notice or [`NOTICE_WAIT`] ended. The wait ends as soon
/// as they do. A notice that held the actor shows in the actor's answer
/// time, which the rows measure for themselves.
async fn kickoff_notices_settled(
    fixture: &WakeFixture,
    peers: &[AgentIdentity],
    members: &[AgentIdentity],
) -> Vec<Vec<String>> {
    let read = || async {
        let mut received = Vec::new();
        for peer in peers {
            for member in members {
                received.push(kickoff_notices_received(fixture, peer, member).await);
            }
        }
        received
    };
    let _ = tokio::time::timeout(NOTICE_WAIT, async {
        loop {
            let received = read().await;
            if received
                .iter()
                .all(|notices| notices.iter().any(|kind| kind == "mob.kickoff_started"))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    // A second copy, if one were sent, lands with the first.
    tokio::time::sleep(Duration::from_millis(300)).await;
    read().await
}

/// What a peer holds when it received a member's kickoff notices once each,
/// in the order the member's kickoff went through them.
fn starting_then_started() -> Vec<String> {
    vec![
        "mob.kickoff_starting".to_string(),
        "mob.kickoff_started".to_string(),
    ]
}

/// A kickoff notice to a wired peer that is being woken never holds the
/// actor: the member's kickoff resolves while the peer's wake is between its
/// applied plan and its readiness (Waking, its comms runtime built), the
/// notice of the resolution joins that wake, and the wake's next step needs
/// the actor. The actor answers its next command within its bound, the wake
/// finishes, and the peer receives the member's notices once each, in order.
///
/// RED before the fix: the Started notice was sent on the actor's own step,
/// the send joined the peer's wake through the mob's wake route, and the
/// wake's readiness commit queued behind that step, so the step ended only
/// when the send's budget did (30 s, `wake_timed_out`); every command of the
/// mob waited for it, and the peer was woken with no notice delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kickoff_notice_to_a_waking_peer_leaves_the_actor_free() {
    let fixture = kickoff_notice_fixture("kickoff-notice-waking-peer").await;
    let (peer, readiness) = peer_held_at_wake_readiness(&fixture, "notice-waking-peer").await;

    // The member's kickoff run holds at its model request; its first notices
    // go to the dormant peer and start the peer's wake, which holds Bound.
    fixture.client.block();
    let member = spawn_kickoff_member(&fixture, "notice-kickoff-member").await;
    wait_wake_bound(&fixture, &peer).await;

    // The kickoff resolves: its Started notice is owed to the waking peer.
    // The peer's readiness is let go at the same time, so its wake's next
    // step is a command to the actor, as in an ordinary wake.
    fixture.client.release();
    wait_kickoff_started(&fixture, &member).await;
    let _ = readiness.send(true);
    let answered_after = actor_answer_time(&fixture).await;

    fixture
        .wait_residency(&peer, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    let received = kickoff_notices_settled(
        &fixture,
        std::slice::from_ref(&peer),
        std::slice::from_ref(&member),
    )
    .await;
    assert!(
        answered_after < ACTOR_ANSWER_BOUND && received == [starting_then_started()],
        "a kickoff notice to a waking peer held the actor or was lost: the next actor command \
         answered after {answered_after:?} (bound {ACTOR_ANSWER_BOUND:?}); the woken peer holds \
         the member's notices {received:?} (starting, then started, once each expected)"
    );
    fixture.finish().await;
}

/// Kickoffs that resolve close together, each owing its notice to the same
/// waking peers: no actor command waits behind a notice, and once the peers
/// are woken each holds every member's started notice once.
///
/// RED before the fix: each Started notice to a waking peer was awaited on
/// the actor for the send's whole budget, one kickoff resolution after the
/// other, and the notices were lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn kickoffs_resolving_together_notify_waking_peers_once_without_holding_the_actor() {
    const MEMBERS: usize = 3;
    let fixture = WakeFixture::new("kickoff-notice-together").await;
    let mut peers = Vec::new();
    let mut readiness = Vec::new();
    for label in ["notice-peer-a", "notice-peer-b"] {
        let (peer, release) = peer_held_at_wake_readiness(&fixture, label).await;
        peers.push(peer);
        readiness.push(release);
    }

    // Each member's kickoff run holds at its model request. A member is
    // wired to the dormant peers once its kickoff is running, so its earlier
    // notices went to no peer and nothing has woken one yet.
    fixture.client.block();
    let mut members = Vec::new();
    for index in 0..MEMBERS {
        let member = spawn_kickoff_member(&fixture, &format!("notice-member-{index}")).await;
        fixture.client.wait_started(index + 1).await;
        for peer in &peers {
            fixture.wire(&member, peer).await;
        }
        members.push(member);
    }
    // A host delivery wakes each peer; each wake holds Bound.
    let mut wakes = Vec::new();
    for peer in &peers {
        let handle = fixture.handle.clone();
        let woken = peer.clone();
        wakes.push(tokio::spawn(async move {
            handle.ensure_member_live(&woken).await
        }));
    }
    for peer in &peers {
        wait_wake_bound(&fixture, peer).await;
    }

    // Every kickoff resolves at once; the peers' wakes go on at the same
    // time, each needing the actor for its next step.
    fixture.client.release();
    wait_kickoff_started(&fixture, members.first().expect("a kickoff member")).await;
    for release in &readiness {
        let _ = release.send(true);
    }
    let mut slowest_answer = Duration::ZERO;
    for _ in 0..10 {
        slowest_answer = slowest_answer.max(actor_answer_time(&fixture).await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for member in &members {
        wait_kickoff_started(&fixture, member).await;
    }

    for wake in wakes {
        let woken = tokio::time::timeout(ACTOR_HELD_CAP, wake).await;
        assert!(
            matches!(woken, Ok(Ok(Ok(())))),
            "a peer's own wake did not finish: {woken:?}"
        );
    }
    let received = kickoff_notices_settled(&fixture, &peers, &members).await;
    let started_once = vec!["mob.kickoff_started".to_string()];
    assert!(
        slowest_answer < ACTOR_ANSWER_BOUND
            && received.len() == peers.len() * MEMBERS
            && received.iter().all(|notices| *notices == started_once),
        "kickoff notices to waking peers held the actor or were lost: the slowest actor command \
         answered after {slowest_answer:?} (bound {ACTOR_ANSWER_BOUND:?}); per peer and member \
         the peers hold {received:?} (the started notice, once, expected)"
    );
    fixture.finish().await;
}

/// How many captured records say `member`'s started notice to `peer`, a peer
/// that was not live, was not confirmed, with `refusal` in its error.
fn undelivered_started_notices(
    warnings: &CapturedWarnings,
    member: &AgentIdentity,
    peer: &AgentIdentity,
    refusal: &str,
) -> usize {
    warnings
        .lock()
        .expect("captured warnings lock")
        .iter()
        .filter(|fields| {
            field(fields, "message")
                == Some("a kickoff notice to a peer that was not materialized was not confirmed")
                && field(fields, "from") == Some(member.as_str())
                && field(fields, "to") == Some(peer.as_str())
                && field(fields, "intent") == Some("mob.kickoff_started")
                && field(fields, "error").is_some_and(|error| error.contains(refusal))
        })
        .count()
}

/// A kickoff notice to a peer that cannot be woken inside the send's budget
/// is recorded as not delivered, and nothing waits behind it: the peer's
/// wake holds between its applied plan and its readiness for longer than
/// the sender's whole send budget (30 s). The actor answers its commands
/// throughout, and when the budget ends the notice's failure is recorded
/// with the member, the peer, the notice and `wake_timed_out`. The mob keeps
/// serving, and the peer is woken once its readiness is let go.
///
/// RED before the fix: the notice's send held the actor for that budget.
///
/// A current-thread runtime, so the actor's and the delivery's warnings
/// reach this thread's capture.
#[tokio::test]
async fn a_kickoff_notice_to_a_peer_that_cannot_be_woken_is_recorded_and_holds_nothing() {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = WakeFixture::new("kickoff-notice-unwakeable").await;
    let (peer, readiness) = peer_held_at_wake_readiness(&fixture, "notice-unwakeable-peer").await;

    // The member is wired to the dormant peer once its kickoff is running,
    // so the started notice is the first one owed to the peer. A host
    // delivery wakes the peer; its wake holds Bound and does not finish.
    fixture.client.block();
    let member = spawn_kickoff_member(&fixture, "notice-unwakeable-member").await;
    fixture.client.wait_started(1).await;
    fixture.wire(&member, &peer).await;
    let wake = {
        let handle = fixture.handle.clone();
        let woken = peer.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    wait_wake_bound(&fixture, &peer).await;
    fixture.client.release();
    wait_kickoff_started(&fixture, &member).await;

    // The peer's wake does not finish; the actor answers all the same.
    let answered_after = actor_answer_time(&fixture).await;

    // The send's budget ends: the Started notice is recorded as not
    // delivered, naming the member, the peer, the notice and the refusal.
    let _ = tokio::time::timeout(WAIT + STEP, async {
        while undelivered_started_notices(&warnings, &member, &peer, "wake_timed_out") == 0 {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    let records = undelivered_started_notices(&warnings, &member, &peer, "wake_timed_out");
    let answered_after_failure = actor_answer_time(&fixture).await;

    // The mob keeps serving: the peer is woken once its readiness is let go.
    let _ = readiness.send(true);
    let woken = tokio::time::timeout(WAIT, wake).await;
    assert!(
        matches!(woken, Ok(Ok(Ok(())))),
        "the peer's own wake did not finish: {woken:?}"
    );
    assert!(
        answered_after < ACTOR_ANSWER_BOUND
            && answered_after_failure < ACTOR_ANSWER_BOUND
            && records == 1,
        "a kickoff notice to a peer that could not be woken held the actor or left no record: \
         the actor answered after {answered_after:?} while the notice was pending and after \
         {answered_after_failure:?} once it had failed (bound {ACTOR_ANSWER_BOUND:?}); \
         {records} record(s) of the undelivered started notice (1 expected)"
    );
    fixture.finish().await;
}

/// A stop while a kickoff notice is pending on a waking peer answers at once:
/// the delivery is cancelled with the mob's other pending peer deliveries
/// and recorded as not delivered, and the shutdown after it finds nothing
/// to wait for.
///
/// RED before the fix: the stop queued behind the notice's send on the actor
/// for the send's budget.
///
/// A current-thread runtime, so the delivery's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_stop_with_a_kickoff_notice_pending_cancels_it_and_answers_at_once() {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = kickoff_notice_fixture("kickoff-notice-stop").await;
    let (peer, readiness) = peer_held_at_wake_readiness(&fixture, "notice-stop-peer").await;

    fixture.client.block();
    let member = spawn_kickoff_member(&fixture, "notice-stop-member").await;
    wait_wake_bound(&fixture, &peer).await;
    fixture.client.release();
    wait_kickoff_started(&fixture, &member).await;

    let asked = Instant::now();
    let stopped = tokio::time::timeout(ACTOR_HELD_CAP, fixture.handle.stop())
        .await
        .map(|stopped| stopped.map(|_| ()));
    let stop_answered_after = asked.elapsed();
    let cancelled = undelivered_started_notices(&warnings, &member, &peer, "canceled");
    let _ = readiness.send(true);
    let asked = Instant::now();
    let shut_down = tokio::time::timeout(ACTOR_HELD_CAP, fixture.handle.shutdown()).await;
    let shutdown_answered_after = asked.elapsed();
    assert!(
        matches!(stopped, Ok(Ok(())))
            && stop_answered_after < ACTOR_ANSWER_BOUND
            && cancelled == 1
            && matches!(shut_down, Ok(Ok(())))
            && shutdown_answered_after < ACTOR_ANSWER_BOUND,
        "a stop or a shutdown waited for a pending kickoff notice, or the stop did not cancel \
         it: the stop answered {stopped:?} after {stop_answered_after:?} with {cancelled} \
         record(s) of the cancelled started notice (1 expected), and the shutdown {shut_down:?} \
         after {shutdown_answered_after:?} (bound {ACTOR_ANSWER_BOUND:?} each)"
    );
}

/// A shutdown asked while a kickoff notice is pending on a waking peer does
/// not wait for the notice: the peer's wake goes on at the same time, as in
/// an ordinary wake, and the shutdown answers within the actor's bound.
///
/// RED before the fix: the shutdown queued behind the notice's send on the
/// actor for the send's budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_with_a_kickoff_notice_pending_answers_without_waiting_for_it() {
    let fixture = kickoff_notice_fixture("kickoff-notice-shutdown").await;
    let (peer, readiness) = peer_held_at_wake_readiness(&fixture, "notice-shutdown-peer").await;

    fixture.client.block();
    let member = spawn_kickoff_member(&fixture, "notice-shutdown-member").await;
    wait_wake_bound(&fixture, &peer).await;
    fixture.client.release();
    wait_kickoff_started(&fixture, &member).await;

    let _ = readiness.send(true);
    let asked = Instant::now();
    let shut_down = tokio::time::timeout(ACTOR_HELD_CAP, fixture.handle.shutdown()).await;
    let answered_after = asked.elapsed();
    assert!(
        matches!(shut_down, Ok(Ok(()))) && answered_after < ACTOR_ANSWER_BOUND,
        "a shutdown waited for a pending kickoff notice: it answered {shut_down:?} after \
         {answered_after:?} (bound {ACTOR_ANSWER_BOUND:?})"
    );
}

/// The kickoff notices of one member that are pending for one peer are
/// bounded, and the notice being sent is never the one dropped. With the
/// bound at one, the first notice owed to a waking peer is being sent
/// (pending on the peer's wake); the started notice, owed meanwhile, has no
/// queued notice to replace, so it is the one dropped, on the actor's own
/// step, and recorded as not delivered; nothing waits behind it. The notice
/// being sent is delivered once the peer is woken.
///
/// A current-thread runtime, so the actor's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_kickoff_notice_beyond_the_pending_bound_of_its_peer_is_refused_and_recorded() {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = kickoff_notice_fixture("kickoff-notice-bound").await;
    crate::runtime::actor::kickoff_notice::set_kickoff_notice_pending_limit_for_test(
        fixture.handle.mob_id(),
        1,
    );
    let (peer, readiness) = peer_held_at_wake_readiness(&fixture, "notice-bound-peer").await;

    fixture.client.block();
    let member = spawn_kickoff_member(&fixture, "notice-bound-member").await;
    wait_wake_bound(&fixture, &peer).await;
    fixture.client.release();
    wait_kickoff_started(&fixture, &member).await;
    let answered_after = actor_answer_time(&fixture).await;
    let refused = undelivered_started_notices(&warnings, &member, &peer, "limit=1");

    let _ = readiness.send(true);
    fixture
        .wait_residency(&peer, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    let _ = tokio::time::timeout(WAIT, async {
        while kickoff_notice_kinds(&fixture, &peer, &member)
            .await
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    // A refused notice, if it were sent after all, lands with the first.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let delivered = kickoff_notice_kinds(&fixture, &peer, &member).await;
    assert!(
        answered_after < ACTOR_ANSWER_BOUND
            && refused == 1
            && delivered.len() == 1
            && !delivered.iter().any(|kind| kind == "mob.kickoff_started"),
        "the pending bound did not hold: the actor answered after {answered_after:?} (bound \
         {ACTOR_ANSWER_BOUND:?}); {refused} record(s) of the refused started notice (1 \
         expected); the woken peer holds the member's notices {delivered:?} (the one that was \
         pending, and no started notice, expected)"
    );
    fixture.finish().await;
}

/// Two notices of one member to one peer arrive in the order the member's
/// kickoff went through them, through the whole path: the actor's hand-off,
/// the delivery lane, the member's own comms send and the peer's transcript.
/// While the send of the member's starting notice is held, its started
/// notice, owed meanwhile, is not sent; once the starting notice is let go
/// the peer holds starting, then started, once each.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_members_later_kickoff_notice_waits_for_its_earlier_one_to_the_same_peer() {
    let fixture = kickoff_notice_fixture("kickoff-notice-order").await;
    let starting = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_starting",
    );
    // A live peer: nothing but the held send keeps a notice from it.
    let peer = fixture.spawn("notice-order-peer").await;
    let member = spawn_kickoff_member(&fixture, "notice-order-member").await;
    wait_kickoff_started(&fixture, &member).await;
    // The actor's step that owed the started notice is over once its next
    // command answers: the notice was handed off.
    let answered_after = actor_answer_time(&fixture).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let while_held = kickoff_notices_received(&fixture, &peer, &member).await;

    starting.release();
    let received = kickoff_notices_settled(
        &fixture,
        std::slice::from_ref(&peer),
        std::slice::from_ref(&member),
    )
    .await;
    assert!(
        answered_after < ACTOR_ANSWER_BOUND
            && while_held.is_empty()
            && received == [starting_then_started()],
        "a member's later kickoff notice did not wait for its earlier one: the actor answered \
         after {answered_after:?} (bound {ACTOR_ANSWER_BOUND:?}); while the starting notice was \
         held the peer held {while_held:?} (nothing expected), and afterwards {received:?} \
         (starting, then started, once each expected)"
    );
    fixture.finish().await;
}

/// An unwire of an edge to a peer that is being woken waits for that wake,
/// and the actor answers meanwhile: the unwire is parked while the peer's
/// wake step runs and proceeds once the peer is live. The unwire's lane
/// therefore never meets a Waking peer, neither in its notices nor in the
/// compensating notices its rollback still awaits on the actor.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unwire_of_an_edge_to_a_waking_peer_waits_for_its_wake_and_holds_nothing() {
    let fixture = WakeFixture::new("unwire-waking-peer").await;
    let (peer, readiness) = peer_held_at_wake_readiness(&fixture, "unwire-waking-peer").await;
    let member = fixture.spawn("unwire-waking-member").await;
    fixture.wire(&member, &peer).await;
    let wake = {
        let handle = fixture.handle.clone();
        let woken = peer.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    wait_wake_bound(&fixture, &peer).await;

    let unwire = {
        let handle = fixture.handle.clone();
        let (local, target) = (member.clone(), peer.clone());
        tokio::spawn(async move { handle.unwire(local, target).await })
    };
    let answered_after = actor_answer_time(&fixture).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let parked = !unwire.is_finished();
    let answered_while_parked = actor_answer_time(&fixture).await;

    let _ = readiness.send(true);
    let unwired = tokio::time::timeout(WAIT, unwire).await;
    let woken = tokio::time::timeout(WAIT, wake).await;
    assert!(
        parked
            && answered_after < ACTOR_ANSWER_BOUND
            && answered_while_parked < ACTOR_ANSWER_BOUND
            && matches!(unwired, Ok(Ok(Ok(()))))
            && matches!(woken, Ok(Ok(Ok(())))),
        "an unwire of an edge to a waking peer did not wait for the wake, or held the actor: \
         parked while the wake was held: {parked}; the actor answered after {answered_after:?} \
         and {answered_while_parked:?} (bound {ACTOR_ANSWER_BOUND:?}); after the wake the unwire \
         answered {unwired:?} and the wake {woken:?}"
    );
    fixture.finish().await;
}

/// Realize one kickoff notice of `member` through the actor, as the actor
/// does for MobMachine's `EmitKickoffLifecycleNotice`: the member's wired
/// peers, MobMachine's verdict on each, the recipient's endpoint and the
/// hand-off to the lane are the real ones. It stands in for kickoff phases
/// this fixture's model double cannot reach (a callback pending, a failure).
async fn emit_kickoff_notice(fixture: &WakeFixture, member: &AgentIdentity, intent: &'static str) {
    fixture
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::EmitKickoffNoticeForTest {
            agent_identity: member.clone(),
            intent,
            reply_tx,
        })
        .await
        .expect("the notice command is queued")
        .await
        .expect("the actor answers")
        .expect("the actor realizes the notice");
}

/// The captured records of `member`'s `intent` notice to `peer` that was not
/// delivered.
fn kickoff_notice_records(
    warnings: &CapturedWarnings,
    member: &AgentIdentity,
    peer: &AgentIdentity,
    intent: &str,
) -> Vec<CapturedFields> {
    warnings
        .lock()
        .expect("captured warnings lock")
        .iter()
        .filter(|fields| {
            field(fields, "from") == Some(member.as_str())
                && field(fields, "to") == Some(peer.as_str())
                && field(fields, "intent") == Some(intent)
                && field(fields, "message").is_some_and(|message| message.contains("kickoff"))
        })
        .cloned()
        .collect()
}

/// Wait (up to [`NOTICE_WAIT`]) until `done` holds; whether it did. The
/// wait ends as soon as it does.
async fn reached(done: impl Fn() -> bool) -> bool {
    tokio::time::timeout(NOTICE_WAIT, async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .is_ok()
}

/// The kickoff notices of `from` in `peer`'s transcript once it holds
/// `count` of them or [`NOTICE_WAIT`] ended, read again after a pause in
/// which a further copy would land. The wait ends as soon as the count is
/// there.
async fn kickoff_notice_kinds_settled(
    fixture: &WakeFixture,
    peer: &AgentIdentity,
    from: &AgentIdentity,
    count: usize,
) -> Vec<String> {
    let _ = tokio::time::timeout(NOTICE_WAIT, async {
        while kickoff_notice_kinds(fixture, peer, from).await.len() < count {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    kickoff_notice_kinds(fixture, peer, from).await
}

fn kinds(kinds: &[&str]) -> Vec<String> {
    kinds.iter().map(ToString::to_string).collect()
}

/// The order and the bound of a member's kickoff notices are per peer: a
/// member wired to one peer that cannot be woken and one live peer delivers
/// its notices to the live peer while its notices to the other are still
/// pending on that peer's wake. The peer whose wake is held is not live and
/// holds none of them yet; once its wake is let go it receives its own, in
/// order.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kickoff_notice_to_a_live_peer_does_not_wait_for_the_members_notice_to_an_unwakeable_peer()
 {
    let fixture = kickoff_notice_fixture("kickoff-notice-two-peers").await;
    let (held, readiness) = peer_held_at_wake_readiness(&fixture, "notice-held-peer").await;
    let live = fixture.spawn("notice-live-peer").await;

    // The member's first notices go to both peers: they start the dormant
    // peer's wake, which holds Bound, and reach the live one.
    fixture.client.block();
    let member = spawn_kickoff_member(&fixture, "notice-two-peers-member").await;
    wait_wake_bound(&fixture, &held).await;
    fixture.client.release();
    wait_kickoff_started(&fixture, &member).await;

    // The held peer's wake does not finish. The live peer has the member's
    // notices all the same.
    let live_received = kickoff_notices_settled(
        &fixture,
        std::slice::from_ref(&live),
        std::slice::from_ref(&member),
    )
    .await;
    let held_residency = fixture.residency(&held);
    let held_received_meanwhile = kickoff_notices_received(&fixture, &held, &member).await;

    let _ = readiness.send(true);
    fixture
        .wait_residency(&held, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    let held_received = kickoff_notices_settled(
        &fixture,
        std::slice::from_ref(&held),
        std::slice::from_ref(&member),
    )
    .await;
    assert!(
        live_received == [starting_then_started()]
            && held_residency == Some(mob_dsl::MemberMaterializationPhase::Waking)
            && held_received_meanwhile.is_empty()
            && held_received == [starting_then_started()],
        "a member's notices to a live peer waited for its notices to a peer that could not be \
         woken: while that peer was held ({held_residency:?}, holding {held_received_meanwhile:?}) \
         the live peer held {live_received:?} (starting, then started expected); once woken the \
         held peer held {held_received:?} (starting, then started expected)"
    );
    fixture.finish().await;
}

/// Three notices of one member pending for one peer arrive in the order the
/// member's kickoff went through them (starting, callback pending, failed):
/// one is sent at a time. While the send of the first is held nothing else
/// is sent; while the send of the second is held the third is not sent,
/// though the first has arrived; then the peer holds all three in order,
/// once each.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_kickoff_notices_of_one_member_to_one_peer_arrive_in_order() {
    let fixture = WakeFixture::new("kickoff-notice-three").await;
    let starting = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_starting",
    );
    let callback_pending = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_callback_pending",
    );
    let peer = fixture.spawn("notice-three-peer").await;
    let member = fixture.spawn("notice-three-member").await;
    fixture.wire(&member, &peer).await;

    for intent in [
        "mob.kickoff_starting",
        "mob.kickoff_callback_pending",
        "mob.kickoff_failed",
    ] {
        emit_kickoff_notice(&fixture, &member, intent).await;
    }
    let answered_after = actor_answer_time(&fixture).await;
    let first_in_flight = reached(|| starting.arrived() == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let second_sent_early = callback_pending.arrived();
    let while_first_held = kickoff_notice_kinds(&fixture, &peer, &member).await;

    starting.release();
    let second_in_flight = reached(|| callback_pending.arrived() == 1).await;
    let while_second_held = kickoff_notice_kinds_settled(&fixture, &peer, &member, 1).await;

    callback_pending.release();
    let received = kickoff_notice_kinds_settled(&fixture, &peer, &member, 3).await;
    assert!(
        answered_after < ACTOR_ANSWER_BOUND
            && first_in_flight
            && second_sent_early == 0
            && while_first_held.is_empty()
            && second_in_flight
            && while_second_held == kinds(&["mob.kickoff_starting"])
            && received
                == kinds(&[
                    "mob.kickoff_starting",
                    "mob.kickoff_callback_pending",
                    "mob.kickoff_failed"
                ]),
        "three pending notices of one member to one peer were not sent one at a time in order: \
         the actor answered after {answered_after:?} (bound {ACTOR_ANSWER_BOUND:?}); the first \
         send started: {first_in_flight}; while it was held {second_sent_early} send(s) of the \
         second started (0 expected) and the peer held {while_first_held:?} (nothing expected); \
         the second send started once the first was let go: {second_in_flight}; while it was \
         held the peer held {while_second_held:?} (starting only expected); afterwards \
         {received:?} (starting, callback pending, failed expected)"
    );
    fixture.finish().await;
}

/// Spawn an autonomous worker whose spawn states `kickoff_notices`, as a
/// host's spawn does: its first message is its kickoff, and its kickoff run
/// starts at its spawn.
async fn spawn_kickoff_member_with(
    fixture: &WakeFixture,
    label: &str,
    kickoff_notices: crate::KickoffNotices,
) -> AgentIdentity {
    let member = AgentIdentity::from(format!("{label}-{}", Uuid::new_v4().simple()));
    let mut spec =
        SpawnMemberSpec::new("worker", member.clone()).with_kickoff_notices(kickoff_notices);
    spec.runtime_mode = Some(crate::MobRuntimeMode::AutonomousHost);
    tokio::time::timeout(WAIT, fixture.handle.spawn_spec(spec))
        .await
        .expect("the spawn answers")
        .expect("spawn the kickoff member");
    member
}

/// Seat a turn-driven worker whose spawn states `kickoff_notices` and wait
/// until it is Live with its binding landed. It owes no kickoff: the rows
/// that use it realize kickoff notices for it through the actor.
async fn spawn_worker_with_kickoff_notices(
    fixture: &WakeFixture,
    label: &str,
    kickoff_notices: crate::KickoffNotices,
) -> AgentIdentity {
    let identity = AgentIdentity::from(format!("{label}-{}", Uuid::new_v4().simple()));
    let mut spec =
        SpawnMemberSpec::new("worker", identity.clone()).with_kickoff_notices(kickoff_notices);
    spec.continuity_intent = SpawnContinuityIntent::DurableIdentity {
        continuity_key: identity.to_string(),
    };
    tokio::time::timeout(WAIT, fixture.handle.spawn_spec(spec))
        .await
        .expect("the spawn answers")
        .expect("spawn the worker");
    fixture
        .wait_residency(&identity, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    fixture.wait_binding_landed(&identity).await;
    identity
}

/// Wait until `member`'s kickoff resolved and answer the phase its own
/// status holds.
async fn resolved_kickoff_phase(
    fixture: &WakeFixture,
    member: &AgentIdentity,
) -> Option<crate::MobMemberKickoffPhase> {
    fixture
        .handle
        .wait_for_members_kickoff_complete(std::slice::from_ref(member), Some(WAIT))
        .await
        .expect("the member's kickoff resolves")
        .into_iter()
        .next()
        .and_then(|(_, status)| status.kickoff)
        .map(|kickoff| kickoff.phase)
}

/// Every kind of kickoff notice, in the order these rows realize them.
const EVERY_KICKOFF_NOTICE: [&str; 6] = [
    "mob.kickoff_pending",
    "mob.kickoff_starting",
    "mob.kickoff_callback_pending",
    "mob.kickoff_started",
    "mob.kickoff_failed",
    "mob.kickoff_cancelled",
];

/// The opt-out alone, on a real kickoff: a member whose spawn states
/// `KickoffNotices::Off` runs its kickoff as any member does, its own status
/// holds the phase, and its wired peer is told nothing of it. The control is
/// in the same mob: a member spawned after it that states nothing tells the
/// same peer both phases, once each, in order.
///
/// And nothing of MobMachine changes with the option: what the machine
/// emitted for the two members' kickoffs (the effects of every kickoff input
/// and every notice the actor was handed to realize) is the same list. The
/// choice is read after that, where the notice would be sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_spawned_with_kickoff_notices_off_keeps_its_kickoff_and_tells_no_peer() {
    let fixture = kickoff_notice_fixture("kickoff-notices-off").await;
    let peer = fixture.spawn("notices-off-peer").await;

    let quiet =
        spawn_kickoff_member_with(&fixture, "notices-off-quiet", crate::KickoffNotices::Off).await;
    let quiet_phase = resolved_kickoff_phase(&fixture, &quiet).await;
    let plain = spawn_kickoff_member(&fixture, "notices-off-plain").await;
    let plain_phase = resolved_kickoff_phase(&fixture, &plain).await;

    // The plain member's notices are the row's clock: once the peer holds
    // its started notice, a notice of the quiet member, spawned before it,
    // would be with the peer too.
    let told_of_plain = kickoff_notices_settled(
        &fixture,
        std::slice::from_ref(&peer),
        std::slice::from_ref(&plain),
    )
    .await;
    let told_of_quiet = kickoff_notice_kinds(&fixture, &peer, &quiet).await;
    let mob_id = fixture.handle.mob_id();
    let emitted_for_quiet =
        crate::runtime::actor::kickoff_notice::kickoff_machine_effects_for_test(mob_id, &quiet);
    let emitted_for_plain =
        crate::runtime::actor::kickoff_notice::kickoff_machine_effects_for_test(mob_id, &plain);
    let recorded = (
        fixture.handle.member_kickoff_notices(&quiet).await,
        fixture.handle.member_kickoff_notices(&plain).await,
    );
    let started = Some(crate::MobMemberKickoffPhase::Started);
    assert!(
        quiet_phase == started
            && plain_phase == started
            && told_of_plain == vec![starting_then_started()]
            && told_of_quiet.is_empty()
            && recorded
                == (
                    crate::KickoffNotices::Off,
                    crate::KickoffNotices::WiredPeers
                )
            && emitted_for_quiet == emitted_for_plain
            && emitted_for_quiet
                .iter()
                .any(|emitted| emitted == "notice to realize:mob.kickoff_started"),
        "a member spawned with kickoff notices off: its own status holds {quiet_phase:?} \
         (Started expected, as the plain member's {plain_phase:?}); the peer was told \
         {told_of_quiet:?} of it (nothing expected) and {told_of_plain:?} of the plain member \
         (starting, then started expected); the mob recorded {recorded:?} (off, wired peers \
         expected); MobMachine emitted {emitted_for_quiet:?} for it and {emitted_for_plain:?} \
         for the plain member (the same list expected, with the started notice in it)"
    );
    fixture.finish().await;
}

/// Every kickoff notice kind of a member recorded with kickoff notices off
/// is withheld, and every kind of a member that states the default arrives,
/// once and in order. The notices are realized through the actor, as it
/// does for MobMachine's effect, so the kinds this fixture's model double
/// cannot reach (pending, callback pending, failed, cancelled) are covered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_kickoff_notice_kind_is_withheld_for_a_member_recorded_with_kickoff_notices_off() {
    let fixture = kickoff_notice_fixture("kickoff-notices-off-every-kind").await;
    let peer = fixture.spawn("every-kind-peer").await;
    let quiet =
        spawn_worker_with_kickoff_notices(&fixture, "every-kind-quiet", crate::KickoffNotices::Off)
            .await;
    let plain = spawn_worker_with_kickoff_notices(
        &fixture,
        "every-kind-plain",
        crate::KickoffNotices::WiredPeers,
    )
    .await;

    for intent in EVERY_KICKOFF_NOTICE {
        emit_kickoff_notice(&fixture, &quiet, intent).await;
    }
    for intent in EVERY_KICKOFF_NOTICE {
        emit_kickoff_notice(&fixture, &plain, intent).await;
    }
    let of_plain =
        kickoff_notice_kinds_settled(&fixture, &peer, &plain, EVERY_KICKOFF_NOTICE.len()).await;
    let of_quiet = kickoff_notice_kinds(&fixture, &peer, &quiet).await;
    assert!(
        of_plain == kinds(&EVERY_KICKOFF_NOTICE) && of_quiet.is_empty(),
        "the peer holds {of_plain:?} of the member that tells its peers (every kind, once, in \
         order expected) and {of_quiet:?} of the member recorded with kickoff notices off \
         (nothing expected)"
    );
    fixture.finish().await;
}

/// Only the kickoff notices are withheld. A member spawned with kickoff
/// notices off still reaches its wired peer with an ordinary message: sent
/// after its silent kickoff to a peer that was released meanwhile, the
/// message wakes the peer once and is delivered once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_later_message_of_a_member_spawned_with_kickoff_notices_off_still_wakes_its_peer() {
    let fixture = kickoff_notice_fixture("kickoff-notices-off-later-message").await;
    let peer = fixture.spawn("later-message-peer").await;
    let quiet =
        spawn_kickoff_member_with(&fixture, "later-message-quiet", crate::KickoffNotices::Off)
            .await;
    assert_eq!(
        resolved_kickoff_phase(&fixture, &quiet).await,
        Some(crate::MobMemberKickoffPhase::Started)
    );
    fixture.release(&peer).await;
    let builds_before = fixture.preparer.prepared_count();

    let body = token("later-message");
    let receipt = tokio::time::timeout(
        WAIT,
        fixture.handle.send_peer_message(
            quiet.clone(),
            peer.clone(),
            body.as_str(),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the send answers")
    .expect("the released peer is woken and the message handed off");
    assert_eq!(receipt.to, peer);
    assert_eq!(fixture.delivered_count(&peer, &body).await, 1);
    fixture
        .wait_residency(&peer, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    assert_eq!(
        fixture.preparer.prepared_count(),
        builds_before + 1,
        "the message woke the peer once"
    );
    assert!(
        kickoff_notice_kinds(&fixture, &peer, &quiet)
            .await
            .is_empty(),
        "and the peer holds no kickoff notice of the member"
    );
    fixture.finish().await;
}

/// A successor keeps the choice its member was seated with. Two members
/// spawned with kickoff notices off are replaced, one by a same-session
/// successor (`respawn_member`) and one by a respawn on a new session
/// (`respawn`). The mob still records the choice for each member's new
/// incarnation, and a kickoff notice realized for either reaches no peer.
/// The notice of the member spawned beside them, which states the default,
/// is realized the same way and reaches the peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_successor_keeps_the_kickoff_notices_its_member_was_seated_with() {
    let fixture = kickoff_notice_fixture("kickoff-notices-off-successor").await;
    let peer = fixture.spawn("successor-notices-peer").await;
    let same_session = spawn_worker_with_kickoff_notices(
        &fixture,
        "successor-notices-same-session",
        crate::KickoffNotices::Off,
    )
    .await;
    let respawned = spawn_worker_with_kickoff_notices(
        &fixture,
        "successor-notices-respawned",
        crate::KickoffNotices::Off,
    )
    .await;
    let plain = spawn_worker_with_kickoff_notices(
        &fixture,
        "successor-notices-plain",
        crate::KickoffNotices::WiredPeers,
    )
    .await;
    let before = (
        fixture.entry(&same_session).await.generation,
        fixture.entry(&respawned).await.generation,
    );

    tokio::time::timeout(
        WAIT,
        fixture
            .handle
            .respawn_member(same_session.clone(), crate::runtime::MemberRespawn::new()),
    )
    .await
    .expect("the same-session respawn answers")
    .expect("the member is respawned on its own session");
    tokio::time::timeout(WAIT, fixture.handle.respawn(respawned.clone(), None))
        .await
        .expect("the respawn answers")
        .expect("the member is respawned");
    let after = (
        fixture.entry(&same_session).await.generation,
        fixture.entry(&respawned).await.generation,
    );
    let recorded = (
        fixture.handle.member_kickoff_notices(&same_session).await,
        fixture.handle.member_kickoff_notices(&respawned).await,
        fixture.handle.member_kickoff_notices(&plain).await,
    );

    emit_kickoff_notice(&fixture, &same_session, "mob.kickoff_started").await;
    emit_kickoff_notice(&fixture, &respawned, "mob.kickoff_started").await;
    emit_kickoff_notice(&fixture, &plain, "mob.kickoff_started").await;
    let of_plain = kickoff_notice_kinds_settled(&fixture, &peer, &plain, 1).await;
    let of_successors = (
        kickoff_notice_kinds(&fixture, &peer, &same_session).await,
        kickoff_notice_kinds(&fixture, &peer, &respawned).await,
    );
    assert!(
        before.0 != after.0
            && before.1 != after.1
            && recorded
                == (
                    crate::KickoffNotices::Off,
                    crate::KickoffNotices::Off,
                    crate::KickoffNotices::WiredPeers
                )
            && of_plain == kinds(&["mob.kickoff_started"])
            && of_successors.0.is_empty()
            && of_successors.1.is_empty(),
        "two members seated with kickoff notices off and replaced (generations {before:?} \
         before, {after:?} after; a new one expected for each): the mob records {recorded:?} \
         for the same-session successor, the respawned member and the member that tells its \
         peers (off, off, wired peers expected); the peer holds {of_successors:?} of the two \
         successors (nothing expected) and {of_plain:?} of the member that tells its peers \
         (its started notice expected)"
    );
    fixture.finish().await;
}

/// No agent-facing spawn tool takes the option. The operator tools
/// `spawn_member` and `spawn_many_members` list no `kickoff_notices`
/// argument, and a call that states one all the same is served as a call
/// that states nothing: the argument is not read, and the spawned member's
/// kickoff tells its wired peer both phases, once each, in order.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_operator_spawn_tool_does_not_take_kickoff_notices_and_its_member_tells_its_peers() {
    let fixture = kickoff_notice_fixture("kickoff-notices-operator-tools").await;
    let peer = fixture.spawn("operator-tools-peer").await;
    let tools: Arc<dyn AgentToolDispatcher> =
        Arc::new(super::super::tools::MobOperatorToolDispatcher::new(
            fixture.handle.clone(),
            true,
            generated_mob_operator_authority_with_scope(
                fixture.handle.mob_id().as_str(),
                fixture.handle.live_incarnation(),
            ),
        ));
    let listed: Vec<String> = tools
        .tools()
        .iter()
        .filter(|tool| {
            let name = tool.name.to_string();
            name == "spawn_member" || name == "spawn_many_members"
        })
        .map(|tool| tool.input_schema.to_string())
        .collect();
    assert_eq!(listed.len(), 2, "both operator spawn tools are listed");
    assert!(
        listed
            .iter()
            .all(|schema| !schema.contains("kickoff_notices")),
        "neither operator spawn tool lists a kickoff_notices argument: {listed:?}"
    );

    let single = AgentIdentity::from(format!("operator-single-{}", Uuid::new_v4().simple()));
    let batched = AgentIdentity::from(format!("operator-batched-{}", Uuid::new_v4().simple()));
    let spec = |member: &AgentIdentity| {
        serde_json::json!({
            "profile": "worker",
            "member_id": member.as_str(),
            "runtime_mode": "autonomous_host",
            "kickoff_notices": "off",
        })
    };
    for (tool, args) in [
        ("spawn_member", spec(&single)),
        (
            "spawn_many_members",
            serde_json::json!({ "specs": [spec(&batched)] }),
        ),
    ] {
        let args = serde_json::value::RawValue::from_string(args.to_string()).expect("raw args");
        tokio::time::timeout(
            WAIT,
            tools.dispatch(ToolCallView {
                id: "operator-kickoff-notices",
                name: tool,
                args: &args,
            }),
        )
        .await
        .expect("the spawn tool answers")
        .expect("the spawn tool seats the member");
    }
    let members = [single, batched];
    let told = kickoff_notices_settled(&fixture, std::slice::from_ref(&peer), &members).await;
    assert_eq!(
        told,
        vec![starting_then_started(), starting_then_started()],
        "the peer is told both kickoff phases of each member an operator spawn tool seated, \
         whatever the call stated for kickoff_notices"
    );
    fixture.finish().await;
}

/// At the pending bound of a member and a peer the notice dropped is the
/// oldest one still queued, never the one being sent, so the latest phase
/// reaches the peer. With the bound at two: the starting notice is being
/// sent (held), the callback pending notice is queued behind it, and the
/// failed notice, owed while both are pending, takes the queued one's place.
/// The dropped notice is recorded with the member, the peer, its kind and
/// its class; the peer receives starting, then failed.
///
/// A current-thread runtime, so the actor's warning reaches this thread's
/// capture.
#[tokio::test]
async fn at_the_pending_bound_the_oldest_queued_kickoff_notice_is_dropped_and_the_terminal_one_arrives()
 {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = WakeFixture::new("kickoff-notice-drop-oldest").await;
    crate::runtime::actor::kickoff_notice::set_kickoff_notice_pending_limit_for_test(
        fixture.handle.mob_id(),
        2,
    );
    let starting = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_starting",
    );
    let peer = fixture.spawn("notice-drop-peer").await;
    let member = fixture.spawn("notice-drop-member").await;
    fixture.wire(&member, &peer).await;

    for intent in [
        "mob.kickoff_starting",
        "mob.kickoff_callback_pending",
        "mob.kickoff_failed",
    ] {
        emit_kickoff_notice(&fixture, &member, intent).await;
    }
    let answered_after = actor_answer_time(&fixture).await;
    let dropped = kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_callback_pending");
    let terminal_refused = kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_failed");

    starting.release();
    let received = kickoff_notice_kinds_settled(&fixture, &peer, &member, 2).await;
    assert!(
        answered_after < ACTOR_ANSWER_BOUND
            && terminal_refused.is_empty()
            && received == kinds(&["mob.kickoff_starting", "mob.kickoff_failed"]),
        "at the pending bound the latest notice did not survive: the actor answered after \
         {answered_after:?} (bound {ACTOR_ANSWER_BOUND:?}); records of the failed notice: \
         {terminal_refused:?} (none expected); the peer holds {received:?} (starting, then \
         failed expected)"
    );
    assert!(
        dropped.len() == 1
            && dropped.iter().all(|record| {
                field(record, "class") == Some("pending_bound")
                    && field(record, "error").is_some_and(|error| error.contains("limit=2"))
                    && field(record, "tracing.level") == Some("WARN")
            }),
        "the dropped notice is recorded once at WARN with its class and the bound: {dropped:?}"
    );
    fixture.finish().await;
}

/// The pending bound of a member and a peer is eight, with no test override:
/// one notice being sent (held) and seven queued behind it are all kept; the
/// ninth, a terminal one, drops the oldest queued notice and is delivered
/// last. The peer receives the first, the six that stayed queued in their
/// order, and the terminal one; the one dropped is recorded with the bound.
///
/// A current-thread runtime, so the actor's warning reaches this thread's
/// capture.
#[tokio::test]
async fn the_ninth_pending_kickoff_notice_of_a_member_for_a_peer_drops_the_oldest_queued_one() {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = WakeFixture::new("kickoff-notice-eight").await;
    let starting = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_starting",
    );
    let peer = fixture.spawn("notice-eight-peer").await;
    let member = fixture.spawn("notice-eight-member").await;
    fixture.wire(&member, &peer).await;

    let eight = [
        "mob.kickoff_starting",
        "mob.kickoff_pending",
        "mob.kickoff_started",
        "mob.kickoff_callback_pending",
        "mob.kickoff_cancelled",
        "mob.kickoff_pending",
        "mob.kickoff_started",
        "mob.kickoff_callback_pending",
    ];
    for intent in eight {
        emit_kickoff_notice(&fixture, &member, intent).await;
    }
    let records_at_eight = warnings
        .lock()
        .expect("captured warnings lock")
        .iter()
        .filter(|fields| field(fields, "from") == Some(member.as_str()))
        .count();
    emit_kickoff_notice(&fixture, &member, "mob.kickoff_failed").await;
    let dropped = kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_pending");
    let records_at_nine = warnings
        .lock()
        .expect("captured warnings lock")
        .iter()
        .filter(|fields| field(fields, "from") == Some(member.as_str()))
        .count();

    starting.release();
    let received = kickoff_notice_kinds_settled(&fixture, &peer, &member, 8).await;
    let expected = kinds(&[
        "mob.kickoff_starting",
        "mob.kickoff_started",
        "mob.kickoff_callback_pending",
        "mob.kickoff_cancelled",
        "mob.kickoff_pending",
        "mob.kickoff_started",
        "mob.kickoff_callback_pending",
        "mob.kickoff_failed",
    ]);
    assert!(
        records_at_eight == 0 && records_at_nine == 1 && received == expected,
        "the pending bound of a member and a peer is not eight, or the ninth notice did not \
         take the oldest queued one's place: {records_at_eight} record(s) with eight pending (0 \
         expected), {records_at_nine} with the ninth (1 expected); the peer holds {received:?} \
         ({expected:?} expected)"
    );
    assert!(
        dropped.len() == 1
            && dropped.iter().all(|record| {
                field(record, "class") == Some("pending_bound")
                    && field(record, "error").is_some_and(|error| error.contains("limit=8"))
            }),
        "the dropped notice (the first pending one) is recorded with its class and the bound: \
         {dropped:?}"
    );
    fixture.finish().await;
}

/// A kickoff notice whose preparation fails for one peer (here where the
/// recipient's endpoint is resolved) is recorded as not delivered, and the
/// member's other peers are still served: the rule a failed send follows.
/// The member is wired to three live peers and the fault is armed for the
/// middle one of their order, so a peer follows it whichever way the actor
/// walks them.
///
/// RED before the fix: the first failed preparation ended the whole notice,
/// and every peer after it in the member's list got nothing.
///
/// A current-thread runtime, so the actor's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_kickoff_notice_whose_preparation_fails_for_one_peer_is_recorded_and_the_other_peers_are_served()
 {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = kickoff_notice_fixture("kickoff-notice-preparation").await;
    let first = fixture.spawn("notice-prep-a").await;
    let failing = fixture.spawn("notice-prep-b").await;
    let last = fixture.spawn("notice-prep-c").await;
    crate::runtime::actor::kickoff_notice::fail_kickoff_notice_preparation_for_test(
        fixture.handle.mob_id(),
        &failing,
    );

    let member = spawn_kickoff_member(&fixture, "notice-prep-member").await;
    wait_kickoff_started(&fixture, &member).await;
    let served = [first, last];
    let received = kickoff_notices_settled(&fixture, &served, std::slice::from_ref(&member)).await;
    let failing_received = kickoff_notices_received(&fixture, &failing, &member).await;
    let records: Vec<CapturedFields> = ["mob.kickoff_starting", "mob.kickoff_started"]
        .into_iter()
        .flat_map(|intent| kickoff_notice_records(&warnings, &member, &failing, intent))
        .collect();
    assert!(
        received == [starting_then_started(), starting_then_started()]
            && failing_received.is_empty(),
        "a failed preparation for one peer kept the member's notices from its other peers: the \
         two served peers hold {received:?} (starting, then started, each expected); the peer \
         whose preparation fails holds {failing_received:?} (nothing expected)"
    );
    assert!(
        records.len() == 2
            && records.iter().all(|record| {
                field(record, "class") == Some("preparation_failed")
                    && field(record, "error")
                        .is_some_and(|error| error.contains("fault-injected endpoint resolution"))
            }),
        "each notice that could not be prepared is recorded with the member, the peer, its kind \
         and its class: {records:?} (the starting and the started notice expected)"
    );
    fixture.finish().await;
}

/// A kickoff notice whose send to a live peer fails is recorded as not
/// delivered, with the member, the peer, the notice's kind, its class and
/// the send's error, under a message of its own; the member's other peers
/// are still served. The member is wired to three live peers and the send
/// to the middle one of their order fails.
///
/// A current-thread runtime, so the delivery's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_kickoff_notice_whose_send_to_a_live_peer_fails_is_recorded_and_the_other_peers_are_served()
 {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = kickoff_notice_fixture("kickoff-notice-send-fails").await;
    let first = fixture.spawn("notice-send-a").await;
    let failing = fixture.spawn("notice-send-b").await;
    let last = fixture.spawn("notice-send-c").await;
    crate::runtime::actor::kickoff_notice::fail_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        &failing,
    );

    let member = spawn_kickoff_member(&fixture, "notice-send-member").await;
    wait_kickoff_started(&fixture, &member).await;
    let served = [first, last];
    let received = kickoff_notices_settled(&fixture, &served, std::slice::from_ref(&member)).await;
    let failing_received = kickoff_notices_received(&fixture, &failing, &member).await;
    let records: Vec<CapturedFields> = ["mob.kickoff_starting", "mob.kickoff_started"]
        .into_iter()
        .flat_map(|intent| kickoff_notice_records(&warnings, &member, &failing, intent))
        .collect();
    assert!(
        received == [starting_then_started(), starting_then_started()]
            && failing_received.is_empty(),
        "a failed send to one live peer kept the member's notices from its other peers: the two \
         served peers hold {received:?} (starting, then started, each expected); the peer whose \
         send fails holds {failing_received:?} (nothing expected)"
    );
    assert!(
        records.len() == 2
            && records.iter().all(|record| {
                field(record, "message")
                    == Some("a kickoff notice to a live peer was not confirmed")
                    && field(record, "class") == Some("send_failed")
                    && field(record, "error").is_some_and(|error| error.contains("peer offline"))
            }),
        "each notice whose send to a live peer failed is recorded under its own message with \
         the member, the peer, its kind, its class and the send's error: {records:?} (the \
         starting and the started notice expected)"
    );
    fixture.finish().await;
}

/// An unwire of the edge cancels the member's kickoff notice that is pending
/// for the peer: the unwire answers, the notice is recorded as cancelled, and
/// nothing of it is sent afterwards. The started notice's send is held when
/// the edge is unwired.
///
/// A current-thread runtime, so the delivery's warning reaches this thread's
/// capture.
#[tokio::test]
async fn an_unwire_cancels_the_pending_kickoff_notice_of_its_edge() {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = kickoff_notice_fixture("kickoff-notice-unwire").await;
    let started = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_started",
    );
    let peer = fixture.spawn("notice-unwire-peer").await;
    let member = spawn_kickoff_member(&fixture, "notice-unwire-member").await;
    wait_kickoff_started(&fixture, &member).await;
    let pending = reached(|| started.arrived() == 1).await;

    let unwired = tokio::time::timeout(
        ACTOR_HELD_CAP,
        fixture.handle.unwire(member.clone(), peer.clone()),
    )
    .await;
    let cancelled = kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_started");
    started.release();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent_after = started.passed();
    let received = kickoff_notices_received(&fixture, &peer, &member).await;
    assert!(
        pending
            && matches!(unwired, Ok(Ok(())))
            && cancelled.len() == 1
            && cancelled.iter().all(
                |record| field(record, "error").is_some_and(|error| error.contains("canceled"))
            )
            && sent_after == 0
            && !received.iter().any(|kind| kind == "mob.kickoff_started"),
        "an unwire did not cancel the pending kickoff notice of its edge: the started notice \
         was pending: {pending}; the unwire answered {unwired:?}; records of the cancelled \
         notice: {cancelled:?} (1 expected); {sent_after} send(s) of it went on after the \
         unwire (0 expected); the peer holds {received:?} (no started notice expected)"
    );
    fixture.finish().await;
}

/// A retirement of the member cancels its kickoff notice that is pending for
/// a peer: the notice is recorded as cancelled and nothing of it is sent
/// once the member is retired. The started notice's send is held when the
/// member is retired.
///
/// A current-thread runtime, so the delivery's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_retirement_cancels_the_members_pending_kickoff_notice() {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = kickoff_notice_fixture("kickoff-notice-retire").await;
    let started = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_started",
    );
    let peer = fixture.spawn("notice-retire-peer").await;
    let member = spawn_kickoff_member(&fixture, "notice-retire-member").await;
    wait_kickoff_started(&fixture, &member).await;
    let pending = reached(|| started.arrived() == 1).await;

    let retired = tokio::time::timeout(ACTOR_HELD_CAP, fixture.handle.retire(member.clone())).await;
    let seated_after = tokio::time::timeout(WAIT, async {
        loop {
            match fixture.handle.get_member(&member).await {
                Ok(None) => return false,
                _ => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    })
    .await
    .unwrap_or(true);
    let cancelled = kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_started");
    started.release();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent_after = started.passed();
    let received = kickoff_notices_received(&fixture, &peer, &member).await;
    assert!(
        pending
            && !seated_after
            && cancelled.len() == 1
            && cancelled.iter().all(
                |record| field(record, "error").is_some_and(|error| error.contains("canceled"))
            )
            && sent_after == 0
            && !received.iter().any(|kind| kind == "mob.kickoff_started"),
        "a retirement did not cancel the member's pending kickoff notice: the started notice \
         was pending: {pending}; the retire answered {retired:?} and the member stayed seated: \
         {seated_after}; records of the cancelled notice: {cancelled:?} (1 expected); \
         {sent_after} send(s) of it went on after the retirement (0 expected); the peer holds \
         {received:?} (no started notice expected)"
    );
    fixture.finish().await;
}

/// A spawn that is rolled back after the member's starting notice was handed
/// to the lane sends nothing for that member afterwards: the rollback
/// cancels the member's pending notices, and the cancelled notice is
/// recorded. The spawn fails where it prepares its kickoff input, after
/// MobMachine marked the kickoff starting; the starting notice's send is
/// held meanwhile.
///
/// RED before the fix: the rollback retired the member and left its notice
/// on the lane, so the peer received a starting notice from a member that
/// was never seated.
///
/// A current-thread runtime, so the delivery's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_spawn_rolled_back_after_its_starting_notice_sends_nothing_for_the_member() {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = kickoff_notice_fixture("kickoff-notice-rollback").await;
    let starting = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_starting",
    );
    let peer = fixture.spawn("notice-rollback-peer").await;
    let member = AgentIdentity::from(format!(
        "notice-rollback-member-{}",
        Uuid::new_v4().simple()
    ));
    crate::runtime::actor::kickoff_notice::fail_autonomous_kickoff_start_for_test(&member);
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::AutonomousHost);
    let spawned = tokio::time::timeout(ACTOR_HELD_CAP, fixture.handle.spawn_spec(spec))
        .await
        .map(|spawned| spawned.map(|_| ()));
    let handed_off = starting.arrived();
    let seated_after = tokio::time::timeout(WAIT, async {
        loop {
            match fixture.handle.get_member(&member).await {
                Ok(None) => return false,
                _ => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    })
    .await
    .unwrap_or(true);
    let cancelled = kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_starting");

    starting.release();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent_after = starting.passed();
    let received = kickoff_notice_kinds(&fixture, &peer, &member).await;
    assert!(
        matches!(spawned, Ok(Err(_)))
            && handed_off == 1
            && !seated_after
            && sent_after == 0
            && received.is_empty(),
        "a rolled-back spawn left its member's kickoff notice to be delivered: the spawn \
         answered {spawned:?} (the injected failure expected) with {handed_off} starting \
         notice(s) handed to the lane (1 expected); the member stayed seated: {seated_after}; \
         {sent_after} send(s) of the notice went on after the rollback (0 expected); the peer \
         holds {received:?} (nothing expected)"
    );
    assert!(
        cancelled.len() == 1
            && cancelled.iter().all(
                |record| field(record, "error").is_some_and(|error| error.contains("canceled"))
            ),
        "the notice the rollback cancelled is recorded: {cancelled:?} (1 expected)"
    );
    fixture.finish().await;
}

/// A member released to Dormant while one of its kickoff notices is pending
/// keeps that notice: the member is still seated in the same incarnation
/// and the notice is still true of it, so no cancel covers a release. The
/// notice is delivered once, from the comms runtime the delivery holds, and
/// its send wakes nothing: the member stays Dormant and is not built again.
/// The started notice's send is held while the member is released.
///
/// A current-thread runtime, so a record of the notice would reach this
/// thread's capture.
#[tokio::test]
async fn a_kickoff_notice_of_a_member_released_to_dormant_is_still_delivered_and_wakes_nothing() {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = WakeFixture::new("kickoff-notice-released-sender").await;
    let started = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_started",
    );
    let peer = fixture.spawn("notice-released-peer").await;
    let member = fixture.spawn("notice-released-member").await;
    fixture.wire(&member, &peer).await;
    emit_kickoff_notice(&fixture, &member, "mob.kickoff_started").await;
    let pending = reached(|| started.arrived() == 1).await;
    let builds_before = fixture
        .preparer
        .prepared()
        .into_iter()
        .filter(|build| build.identity == member)
        .count();

    // The release answers and the member is Dormant; the notice is still
    // held, not cancelled.
    fixture.release(&member).await;
    let cancelled_by_release =
        kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_started");
    let sent_while_held = started.passed();

    started.release();
    let received = kickoff_notice_kinds_settled(&fixture, &peer, &member, 1).await;
    let records = kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_started");
    let builds_after = fixture
        .preparer
        .prepared()
        .into_iter()
        .filter(|build| build.identity == member)
        .count();
    let residency = fixture.residency(&member);
    assert!(
        pending
            && cancelled_by_release.is_empty()
            && sent_while_held == 0
            && started.passed() == 1
            && received == kinds(&["mob.kickoff_started"])
            && records.is_empty()
            && residency == Some(mob_dsl::MemberMaterializationPhase::Dormant)
            && builds_after == builds_before,
        "a release to Dormant did not keep the member's pending kickoff notice, or the notice \
         woke the member: the notice was pending: {pending}; records at the release: \
         {cancelled_by_release:?} (none expected); {sent_while_held} send(s) while held, {} \
         afterwards (0, then 1 expected); the peer holds {received:?} (the started notice, once, \
         expected); records afterwards: {records:?} (none expected); the member is \
         {residency:?} (Dormant expected) after {builds_after} build(s), {builds_before} before \
         the release",
        started.passed()
    );
    fixture.finish().await;
}

/// A stop cancels the kickoff notices that are pending when it starts, not
/// the ones it emits itself: a stop of a mob whose member's kickoff is in
/// flight closes that kickoff, and MobMachine's cancelled notice for it is
/// handed to the lane after the stop's own cancel. The stop does not wait
/// for that notice (here its send is held): it answers within the actor's
/// bound once the member's run has ended. A destroy then cancels the notice,
/// which is recorded, and nothing of it is sent after the mob is destroyed.
///
/// The member's kickoff run is held at its model request, so the stop finds
/// the kickoff in flight; the run is let go once the stop has handed the
/// notice off, because a stop waits for the run it interrupts.
///
/// A current-thread runtime, so the delivery's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_stop_with_a_kickoff_in_flight_does_not_wait_for_the_notice_it_emits_and_a_destroy_cancels_it()
 {
    let (warnings, _capture) = capture_warnings();
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let fixture = kickoff_notice_fixture("kickoff-notice-stop-emits").await;
    let cancelled = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_cancelled",
    );
    let peer = fixture.spawn("notice-stop-emits-peer").await;

    fixture.client.block();
    let member = spawn_kickoff_member(&fixture, "notice-stop-emits-member").await;
    fixture.client.wait_started(1).await;
    let pending_before_stop = cancelled.arrived();

    let mut stop = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.stop().await.map(|_| ()) })
    };
    // The stop closes the kickoff: its cancelled notice reaches the lane
    // while the stop is still running.
    let handed_off = tokio::time::timeout(WAIT, async {
        while cancelled.arrived() == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .is_ok();
    let stop_still_running = !stop.is_finished();
    fixture.client.release();
    let asked = Instant::now();
    let stopped = tokio::time::timeout(ACTOR_HELD_CAP, &mut stop).await;
    let stop_answered_after = asked.elapsed();
    let held_at_stop = (cancelled.arrived(), cancelled.passed());
    let recorded_at_stop =
        kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_cancelled").len();

    let asked = Instant::now();
    let destroyed = tokio::time::timeout(ACTOR_HELD_CAP, fixture.handle.destroy())
        .await
        .map(|destroyed| destroyed.is_ok());
    let destroy_answered_after = asked.elapsed();
    let records = kickoff_notice_records(&warnings, &member, &peer, "mob.kickoff_cancelled");
    cancelled.release();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let sent_after_destroy = cancelled.passed();
    assert!(
        pending_before_stop == 0
            && handed_off
            && stop_still_running
            && matches!(stopped, Ok(Ok(Ok(()))))
            && stop_answered_after < ACTOR_ANSWER_BOUND
            && held_at_stop == (1, 0)
            && recorded_at_stop == 0
            && destroyed == Ok(true)
            && destroy_answered_after < ACTOR_ANSWER_BOUND
            && sent_after_destroy == 0,
        "a stop with a kickoff in flight waited for the notice it emitted, or the notice \
         outlived a destroy: {pending_before_stop} cancelled notice(s) before the stop (0 \
         expected); the stop handed its cancelled notice to the lane while it ran: {handed_off} \
         (still running then: {stop_still_running}); it answered {stopped:?} \
         {stop_answered_after:?} after the member's run ended (bound {ACTOR_ANSWER_BOUND:?}) \
         with the notice (arrived, sent) {held_at_stop:?} ((1, 0) expected) and \
         {recorded_at_stop} record(s) of it (0 expected); the destroy answered {destroyed:?} \
         after {destroy_answered_after:?} (the same bound); {sent_after_destroy} send(s) of \
         the notice went on after the destroy (0 expected)"
    );
    assert!(
        records.len() == 1
            && records.iter().all(|record| {
                field(record, "class") == Some("cancelled")
                    && field(record, "error").is_some_and(|error| error.contains("canceled"))
            }),
        "the notice the destroy cancelled is recorded once with its class: {records:?}"
    );
}

/// The declared apply on a durable store: an identity a complete roster
/// unlisted, then lists again, comes back as the same identity with its
/// history. The unlisted retirement archives the member's session and
/// MobMachine records it; the apply that lists the identity again seats it
/// Dormant on that archived session at its next generation, waking nothing;
/// the member's first wake revives the session, and its next turn runs with
/// the turn it ran before it was unlisted: the model request carries both,
/// and both are on the one session.
///
/// RED: drop the revival admission from the dormant seat's preparation
/// (`prepare_dormant_seat` answers every archived session `SessionArchived`):
/// the identity is answered `Failed` and stays unseated. Drop the archived
/// session record instead: it is seated on a fresh session whose transcript
/// is empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unlisted_identity_listed_again_wakes_on_its_archived_session_with_its_history() {
    use crate::runtime::{
        DeclaredEntry, DeclaredEntryOutcome, DeclaredRoster, UnlistedEntryOutcome,
    };

    let fixture = WakeFixture::with_member_seats("wake-declared-revival").await;
    let identity = AgentIdentity::from(format!("declared-revival-{}", Uuid::new_v4().simple()));
    let roster = |listed: bool| {
        DeclaredRoster::complete(
            listed.then(|| DeclaredEntry::new(SpawnMemberSpec::new("worker", identity.clone()))),
        )
    };
    let handle = &fixture.handle;
    let apply = |roster: DeclaredRoster| async move {
        tokio::time::timeout(WAIT, handle.apply_declared_roster(roster))
            .await
            .expect("the apply answers")
            .expect("the apply runs")
    };

    let seated = apply(roster(true)).await;
    let session = match seated.entries.get(&identity) {
        Some(DeclaredEntryOutcome::Seated {
            session_id,
            history_unavailable: None,
        }) => session_id.clone(),
        other => panic!("the identity is seated: {other:?}"),
    };
    fixture
        .ensure_live(&identity)
        .await
        .expect("the first wake builds the member");
    let before = token("declared-revival");
    fixture
        .host_turn(&identity, &before, HandlingMode::Queue)
        .await;
    assert_eq!(fixture.delivered_count(&identity, &before).await, 1);

    let unlisted = apply(roster(false)).await;
    assert!(
        matches!(
            unlisted.unlisted.get(&identity),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{unlisted:?}"
    );
    assert!(
        fixture
            .handle
            .get_member(&identity)
            .await
            .expect("roster read")
            .is_none()
    );

    let listed = apply(roster(true)).await;
    assert!(
        matches!(
            listed.entries.get(&identity),
            Some(DeclaredEntryOutcome::Seated {
                session_id,
                history_unavailable: None,
            }) if session_id == &session
        ),
        "the identity is seated on its archived session: {listed:?}"
    );
    assert_eq!(
        fixture.residency(&identity),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the seat wakes nothing"
    );
    assert_eq!(
        fixture.entry(&identity).await.generation,
        Generation::new(1)
    );

    fixture
        .ensure_live(&identity)
        .await
        .expect("the first wake revives the archived session");
    assert_eq!(fixture.session(&identity).await, session);
    let after = token("declared-revival-after");
    fixture
        .host_turn(&identity, &after, HandlingMode::Queue)
        .await;
    assert_eq!(
        fixture
            .client
            .requests_mentioning_all(&[before.as_str(), after.as_str()]),
        1,
        "the revived member's turn runs with its history"
    );
    assert_eq!(fixture.session(&identity).await, session);
    let transcript = fixture.transcript(&session).await;
    assert!(
        transcript.contains(&before) && transcript.contains(&after),
        "both turns are on the one session"
    );
    fixture.finish().await;
}

/// A completed migration leaves its input on this generation. A following
/// child in the same lift needs its source's new overlay, not the one
/// retained through release. Neither member may reuse a live registration.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_model_settled_source_and_following_fork_rebuild_with_the_same_overlay() {
    use super::store_owned_identity_rows::{ALLOW, committed, create_with_spec, operation, spec};
    use crate::runtime::{IdentityChangeRequesterInput, StoreOwnedIdentityUpdate};
    let suffix = Uuid::new_v4().simple().to_string();
    let source = AgentIdentity::from(format!("zz-source-{suffix}"));
    let child = AgentIdentity::from(format!("aa-child-{suffix}"));
    let fixture = WakeFixture::build_with_storage_and_workgraph(
        "lift-after-move",
        |_| {},
        |definition| {
            for name in ["worker", "lead"] {
                let profile = definition
                    .profiles
                    .get_mut(&ProfileName::from(name))
                    .and_then(ProfileBinding::as_inline_mut)
                    .unwrap();
                profile.runtime_mode = crate::MobRuntimeMode::TurnDriven;
                profile.tools = ToolConfig {
                    comms: true,
                    ..Default::default()
                };
                profile.model = "gpt-5.5".into();
                profile.provider = Some(meerkat_core::Provider::OpenAI);
                assert!(profile.resume_overrides.is_empty());
            }
        },
        true,
        None,
        MobStorage::in_memory(),
        None,
        |store| store,
        |builder| {
            builder
                .with_host_required_members([source.clone(), child.clone()])
                .with_resume_restore_concurrency(2)
        },
    )
    .await;
    let handle = &fixture.handle;
    let before = spec(source.as_str(), "worker").with_model_override("gpt-5.4-mini");
    committed(
        handle
            .create_store_owned_identities(create_with_spec("create", before.clone()), ALLOW)
            .await
            .map(|created| created.change),
    );
    fixture.ensure_live(&source).await.unwrap();
    let session = fixture.session(&source).await;
    fixture
        .host_turn(&source, &token("old-role"), HandlingMode::Queue)
        .await;
    wait_for_fork_source_settled(handle, &session).await;
    fixture.customizer.set_overlay_tools(&["original_overlay"]);
    let mut moved = before.clone();
    moved.profile = ProfileName::from("lead");
    moved.clear_model_override();
    handle
        .update_store_owned_identity(
            StoreOwnedIdentityUpdate::new(
                operation("move"),
                IdentityChangeRequesterInput::host("console"),
                moved,
                before.spec_digest().unwrap(),
            ),
            ALLOW,
        )
        .await
        .unwrap();
    fixture.ensure_live(&source).await.unwrap();
    let first = token("lead-first");
    fixture
        .host_turn(&source, &first, HandlingMode::Queue)
        .await;
    let tools = |label: &str| {
        fixture
            .client
            .tools_of_request_mentioning(label)
            .into_iter()
            .filter(|name| name.ends_with("_overlay"))
            .collect::<Vec<_>>()
    };
    assert_eq!(tools(&first), ["original_overlay"]);
    let metadata = MobSessionService::load_persisted_session_metadata(&*fixture.service, &session)
        .await
        .unwrap()
        .unwrap()
        .session_metadata
        .unwrap();
    assert_eq!(metadata.mob_member_binding.as_ref().unwrap().role, "lead");
    assert_eq!(metadata.model, "gpt-5.5");
    assert!(
        handle
            .roster
            .read()
            .await
            .next_build(&source)
            .is_some_and(|build| build.inputs.model_reset.is_some())
    );
    wait_for_fork_source_settled(handle, &session).await;
    fixture.customizer.set_overlay_tools(&[]);
    let fork = handle
        .fork_member(&source, SpawnMemberSpec::new("lead", child.clone()), None)
        .await
        .unwrap();
    let child_first = token("child-first");
    fixture
        .host_turn(&child, &child_first, HandlingMode::Queue)
        .await;
    assert_eq!(tools(&child_first), ["original_overlay"]);
    assert_eq!(
        handle.per_spawn_external_tools.read().await.origin(&child),
        super::super::fork_build::RetainedOverlayOrigin::Inherited
    );
    wait_for_fork_source_settled(handle, &fork.session_id).await;
    let source_generation = fixture.entry(&source).await.generation;
    let child_generation = fixture.entry(&child).await.generation;
    fixture.release(&child).await;
    fixture.release(&source).await;
    handle.stop().await.unwrap();
    {
        let stopped = handle.machine_state_watch_rx.borrow();
        for identity in [&source, &child] {
            let key = mob_dsl::AgentIdentity::from_domain(identity);
            assert!(!stopped.member_seat_session_unborn.contains(&key));
            assert!(stopped.member_peer_endpoints.contains_key(&key));
        }
    }
    let prepared = fixture.preparer.prepared_count();
    fixture
        .customizer
        .set_overlay_tools(&["replacement_overlay"]);
    let probe = super::actor::probe_explicit_resume_observations_for_test(handle.mob_id());
    probe.release(2);
    tokio::time::timeout(WAIT, handle.resume())
        .await
        .expect("lift finished")
        .unwrap();
    assert_eq!(probe.arrived(), 2);
    assert_eq!(fixture.preparer.prepared_count(), prepared + 2);
    assert_eq!(fixture.session(&source).await, session);
    assert_eq!(fixture.session(&child).await, fork.session_id);
    assert_eq!(fixture.entry(&source).await.generation, source_generation);
    assert_eq!(fixture.entry(&child).await.generation, child_generation);
    // The host would also offer B to a child rebuilt on its own. Equal
    // request tools alone cannot prove that the child followed its source.
    assert_eq!(
        handle.per_spawn_external_tools.read().await.origin(&child),
        super::super::fork_build::RetainedOverlayOrigin::Inherited
    );
    for member in [&source, &child] {
        assert_eq!(
            fixture.residency(member),
            Some(mob_dsl::MemberMaterializationPhase::Live)
        );
        let label = token("on-lift");
        fixture.host_turn(member, &label, HandlingMode::Queue).await;
        assert_eq!(tools(&label), ["replacement_overlay"], "rebuilt {member}");
    }
    fixture.finish().await;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveOrder {
    ArchiveThenMove,
    ArchiveMoveAndEdit,
    MoveThenArchive,
}

/// Use the persistent service here: the ordinary member mock has no
/// machine-authorized revival of an archived body. Read the model that
/// actually received the next turn, not the profile or the identity row.
async fn check_model_after_archived_move(order: ArchiveOrder) {
    use super::store_owned_identity_rows::{ALLOW, committed, create_with_spec, operation, spec};
    use crate::runtime::{
        EntryStanding, IdentityArchiveChange, IdentityChangeRequesterInput, IdentityEntryRead,
        StoreOwnedIdentityUpdate, UnseatedEntryCause,
    };

    for selected in [false, true] {
        let fixture = WakeFixture::build(
            "archived-model",
            |_| {},
            |definition| {
                for (role, model) in [("worker", "gpt-5.4"), ("lead", "gpt-5.5")] {
                    let profile = definition
                        .profiles
                        .get_mut(&ProfileName::from(role))
                        .and_then(ProfileBinding::as_inline_mut)
                        .expect("inline role");
                    profile.model = model.into();
                    profile.provider = Some(meerkat_core::Provider::OpenAI);
                    profile.runtime_mode = crate::MobRuntimeMode::TurnDriven;
                    profile.tools = ToolConfig {
                        comms: true,
                        ..ToolConfig::default()
                    };
                    assert!(profile.resume_overrides.is_empty());
                }
            },
            true,
        )
        .await;
        let handle = &fixture.handle;
        let name = format!("model-{}", Uuid::new_v4().simple());
        let mut before = spec(&name, "worker");
        if selected {
            before = before.with_model_override("gpt-5.4-mini");
        }
        let identity = &before.identity;
        let requester = || IdentityChangeRequesterInput::host("console");
        let archive = |op| IdentityArchiveChange::new(operation(op), requester(), identity.clone());
        committed(
            handle
                .create_store_owned_identities(create_with_spec("create", before.clone()), ALLOW)
                .await
                .map(|outcome| outcome.change),
        );
        fixture.ensure_live(identity).await.unwrap();
        let session = fixture.session(identity).await;
        let first = token("before-archive");
        fixture
            .host_turn(identity, &first, HandlingMode::Queue)
            .await;
        let retire = async || {
            committed(handle.archive_identity(archive("archive"), ALLOW).await);
            let archived = EntryStanding::Unseated(UnseatedEntryCause::Archived);
            tokio::time::timeout(WAIT, async {
                loop {
                    let state = handle.identity_entry(identity).unwrap();
                    if matches!(state, IdentityEntryRead::Entry(view) if view.standing == archived)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("the retirement finishes");
        };
        if order != ArchiveOrder::MoveThenArchive {
            retire().await;
        }
        let mut moved = before.clone();
        moved.profile = ProfileName::from("lead");
        moved.clear_model_override();
        let update = StoreOwnedIdentityUpdate::new(
            operation("move"),
            requester(),
            moved.clone(),
            before.spec_digest().unwrap(),
        );
        let answer = handle
            .update_store_owned_identity(update, ALLOW)
            .await
            .unwrap();
        if order == ArchiveOrder::MoveThenArchive {
            assert!(matches!(
                answer.applied,
                Some(crate::runtime::DeclaredEntryOutcome::RoleMigrated { .. })
            ));
            assert_eq!(
                fixture.residency(identity),
                Some(mob_dsl::MemberMaterializationPhase::Dormant)
            );
            retire().await;
        } else {
            assert!(answer.applied.is_none());
        }
        if order == ArchiveOrder::ArchiveMoveAndEdit {
            let update = StoreOwnedIdentityUpdate::new(
                operation("rename"),
                requester(),
                moved.clone().with_display_name("Renamed while archived"),
                moved.spec_digest().unwrap(),
            );
            assert!(
                handle
                    .update_store_owned_identity(update, ALLOW)
                    .await
                    .unwrap()
                    .applied
                    .is_none()
            );
        }
        committed(handle.unarchive_identity(archive("return"), ALLOW).await);
        assert_eq!(fixture.session(identity).await, session);
        assert_eq!(
            fixture.entry(identity).await.role,
            ProfileName::from("lead")
        );
        let build = handle.roster.read().await.next_build(identity);
        if selected {
            let inputs = &build.as_ref().expect("revived seat handoff").inputs;
            let reset = inputs.model_reset.as_ref().expect("the admitted reset");
            assert_eq!(reset.session_id, session);
            assert_eq!(reset.from, ProfileName::from("worker"));
            assert_eq!(
                inputs,
                &crate::runtime::SeatBuildInputs {
                    model_reset: Some(reset.clone()),
                    ..Default::default()
                }
            );
        } else {
            assert!(
                build.is_none(),
                "ordinary revival replays no first-build inputs"
            );
        }
        fixture
            .ensure_live(identity)
            .await
            .expect("revive the archived session");
        let second = token("after-archive");
        fixture
            .host_turn(identity, &second, HandlingMode::Queue)
            .await;
        assert_eq!(fixture.session(identity).await, session);
        assert_eq!(
            fixture.client.requests_mentioning_all(&[&first, &second]),
            1
        );
        {
            let requests = fixture.client.requests.lock().unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(
                requests[0].model,
                if selected { "gpt-5.4-mini" } else { "gpt-5.4" }
            );
            assert_eq!(
                requests[1].model,
                if selected { "gpt-5.5" } else { "gpt-5.4" },
                "selected={selected}, order={order:?}"
            );
        }
        if order == ArchiveOrder::ArchiveThenMove {
            // This time the destination built. A return is an ordinary
            // unmasked move: keep its durable model, not the old selection
            // and not a second forced reset to the worker default.
            let mut returned = moved.clone();
            returned.profile = ProfileName::from("worker");
            let back = StoreOwnedIdentityUpdate::new(
                operation("back"),
                requester(),
                returned,
                moved.spec_digest().unwrap(),
            );
            handle
                .update_store_owned_identity(back, ALLOW)
                .await
                .expect("return after wake");
            fixture
                .ensure_live(identity)
                .await
                .expect("ordinary return");
            fixture
                .host_turn(identity, &token("returned"), HandlingMode::Queue)
                .await;
            assert_eq!(fixture.session(identity).await, session);
            let requests = fixture.client.requests.lock().unwrap();
            assert_eq!(requests.len(), 3);
            assert_eq!(requests[2].model, requests[1].model);
        }
        fixture.finish().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_model_review_archived_move_keeps_the_session_not_the_selection() {
    check_model_after_archived_move(ArchiveOrder::ArchiveThenMove).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_model_review_archived_move_survives_an_intervening_edit() {
    check_model_after_archived_move(ArchiveOrder::ArchiveMoveAndEdit).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn selected_model_move_then_archive_before_wake_keeps_the_reset() {
    check_model_after_archived_move(ArchiveOrder::MoveThenArchive).await;
}

/// The declared apply on a durable store: an identity a complete roster
/// unlisted, then lists again under another role, comes back under the new
/// role on its archived session only with the migration declared. Listed
/// again under the new role with none declared, it is held and not seated:
/// its archived session was last built under its previous role, and that
/// session's build would refuse the move. Listed with the migration from
/// that role declared, it is seated Dormant on its archived session, and its
/// first wake builds it under the new role, history kept.
///
/// RED: observe no resume session role in the declaration (the apply passes
/// none): the first listing under the new role answers `Seated`, and the
/// identity's first wake fails `MemberRoleMigrationRequired` (its archived
/// session was built as a worker and nothing declares the move). Keep the
/// observation but resume the session without the declared migration
/// (`owed_seat` without `resume_from_role`): the second listing is seated,
/// and its first wake fails the same way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relisted_identity_under_a_new_role_wakes_under_it_with_its_declared_migration() {
    use crate::runtime::{
        DeclaredEntry, DeclaredEntryOutcome, DeclaredRoster, EntryStanding, HostPreparationCause,
        IdentityEntryRead, UnlistedEntryOutcome, UnseatedEntryCause,
    };

    let fixture = WakeFixture::build(
        "wake-declared-role-revival",
        |_| {},
        |definition| {
            let lead = definition
                .profiles
                .get_mut(&ProfileName::from("lead"))
                .and_then(ProfileBinding::as_inline_mut)
                .expect("inline lead");
            lead.model = "gpt-5.5".to_string();
            lead.runtime_mode = crate::MobRuntimeMode::TurnDriven;
            lead.tools = ToolConfig {
                comms: true,
                ..ToolConfig::default()
            };
        },
        true,
    )
    .await;
    let identity =
        AgentIdentity::from(format!("declared-role-revival-{}", Uuid::new_v4().simple()));
    let entry = |role: &str| DeclaredEntry::new(SpawnMemberSpec::new(role, identity.clone()));
    let handle = &fixture.handle;
    let apply = |roster: DeclaredRoster| async move {
        tokio::time::timeout(WAIT, handle.apply_declared_roster(roster))
            .await
            .expect("the apply answers")
            .expect("the apply runs")
    };

    let seated = apply(DeclaredRoster::complete([entry("worker")])).await;
    let session = match seated.entries.get(&identity) {
        Some(DeclaredEntryOutcome::Seated {
            session_id,
            history_unavailable: None,
        }) => session_id.clone(),
        other => panic!("the identity is seated: {other:?}"),
    };
    fixture
        .ensure_live(&identity)
        .await
        .expect("the first wake builds the member");
    let before = token("declared-role-revival");
    fixture
        .host_turn(&identity, &before, HandlingMode::Queue)
        .await;
    assert_eq!(fixture.delivered_count(&identity, &before).await, 1);

    let unlisted = apply(DeclaredRoster::complete(std::iter::empty::<DeclaredEntry>())).await;
    assert!(
        matches!(
            unlisted.unlisted.get(&identity),
            Some(UnlistedEntryOutcome::Retired)
        ),
        "{unlisted:?}"
    );

    // Listed again under another role, with no migration declared: held,
    // and not seated.
    let held = apply(DeclaredRoster::complete([entry("lead")])).await;
    assert!(
        matches!(
            held.entries.get(&identity),
            Some(DeclaredEntryOutcome::RoleMigrationHeld { from, to })
                if from.as_str() == "worker" && to.as_str() == "lead"
        ),
        "the identity is held for its undeclared role move: {held:?}"
    );
    assert!(
        fixture
            .handle
            .get_member(&identity)
            .await
            .expect("roster read")
            .is_none(),
        "nothing is seated"
    );
    match fixture
        .handle
        .identity_entry(&identity)
        .expect("entry read")
    {
        IdentityEntryRead::Entry(view) => {
            assert_eq!(
                view.standing,
                EntryStanding::Unseated(UnseatedEntryCause::SeatOwed)
            );
            assert_eq!(
                view.host_preparation,
                Some(HostPreparationCause::RoleMigrationUndeclared)
            );
        }
        other => panic!("the identity is an entry: {other:?}"),
    }

    // Listed with the migration from the role its session was built under.
    let migrated = apply(
        DeclaredRoster::complete([entry("lead")]).with_role_migration(identity.clone(), "worker"),
    )
    .await;
    assert!(
        matches!(
            migrated.entries.get(&identity),
            Some(DeclaredEntryOutcome::Seated {
                session_id,
                history_unavailable: None,
            }) if session_id == &session
        ),
        "the identity is seated on its archived session: {migrated:?}"
    );
    assert_eq!(
        fixture.residency(&identity),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the seat wakes nothing"
    );
    assert_eq!(
        fixture.entry(&identity).await.role,
        ProfileName::from("lead")
    );

    fixture
        .ensure_live(&identity)
        .await
        .expect("the first wake builds the member under its new role");
    assert_eq!(fixture.session(&identity).await, session);
    assert!(
        fixture.transcript(&session).await.contains(&before),
        "the identity keeps its history"
    );
    let after = token("declared-role-revival-after");
    fixture
        .host_turn(&identity, &after, HandlingMode::Queue)
        .await;
    assert_eq!(
        fixture.delivered_count(&identity, &after).await,
        1,
        "the member runs under its new role"
    );
    fixture.finish().await;
}

/// A member whose role move the declared apply holds, still Live at a Stop
/// (its release once idle was refused: an input waits for a run its hold
/// does not start), keeps its live actor through the explicit resume, even
/// when the host's customizer now names another auth binding. MobMachine
/// answers it held while the mob is still Stopped, before the resume's
/// preparation would read its session, ask the customizer and retire its
/// actor for the changed binding; after the resume it is Live and held.
///
/// RED: drop the Held arm's Stopped twin
/// (`AuthorizeExplicitResumeMemberHeldStopped`) or its probe at the
/// candidate selection: the preparation retires the member's live actor for
/// the changed binding, the rebuild leaves the member alone as held, and
/// MobMachine records it Live with no live actor.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_live_member_keeps_its_actor_through_an_explicit_resume() {
    use crate::HostRunStartHoldReason;
    use crate::runtime::{
        DeclaredEntry, DeclaredEntryOutcome, DeclaredRoster, HostPreparationCause,
        IdentityEntryRead,
    };

    let fixture = WakeFixture::build(
        "wake-role-hold-resume",
        |config| {
            config.realm.insert(
                "global".to_string(),
                meerkat_core::RealmConfigSection::from_inline_api_keys(&[("openai", "test-key")]),
            );
        },
        |definition| {
            let lead = definition
                .profiles
                .get_mut(&ProfileName::from("lead"))
                .and_then(ProfileBinding::as_inline_mut)
                .expect("inline lead");
            lead.model = "gpt-5.5".to_string();
            lead.runtime_mode = crate::MobRuntimeMode::TurnDriven;
            lead.tools = ToolConfig {
                comms: true,
                ..ToolConfig::default()
            };
        },
        true,
    )
    .await;
    let identity = AgentIdentity::from(format!("role-hold-resume-{}", Uuid::new_v4().simple()));
    let roster = |role: &str| {
        DeclaredRoster::complete([DeclaredEntry::new(SpawnMemberSpec::new(
            role,
            identity.clone(),
        ))])
    };
    let handle = &fixture.handle;
    let apply = |roster: DeclaredRoster| async move {
        tokio::time::timeout(WAIT, handle.apply_declared_roster(roster))
            .await
            .expect("the apply answers")
            .expect("the apply runs")
    };
    let holding = || {
        fixture
            .handle
            .members_holding_run_starts(HostRunStartHoldReason::HostPreparation)
            .expect("the hold read")
            .contains(&identity)
    };
    let live_actor = |session: SessionId| {
        let service = fixture.service.clone();
        async move {
            MobSessionService::live_session_actor_registered(&*service, &session)
                .await
                .unwrap_or(false)
        }
    };

    let seated = apply(roster("worker")).await;
    assert!(
        matches!(
            seated.entries.get(&identity),
            Some(DeclaredEntryOutcome::Seated { .. })
        ),
        "{seated:?}"
    );
    fixture
        .ensure_live(&identity)
        .await
        .expect("the first wake builds the member");
    let session = fixture.session(&identity).await;
    assert!(
        !fixture
            .handle
            .member_holds_run_starts(&identity, HostRunStartHoldReason::HostPreparation)
            .expect("the member's hold reads"),
        "one member's read answers as the list read: nothing holds the seated member"
    );

    // A run in flight, then the role move held: the member's run starts are
    // held, and the run goes on.
    fixture.client.block();
    let entry = fixture.entry(&identity).await;
    let in_flight = token("role-hold-resume-in-flight");
    let turn = tokio::time::timeout(
        WAIT,
        fixture.handle.start_work_with_mode(
            entry.agent_runtime_id.clone(),
            entry.fence_token,
            WorkRef::new(),
            WorkSpec::new(in_flight.as_str(), WorkOrigin::Internal),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the delivery is admitted in time")
    .expect("the delivery is admitted");
    fixture.client.wait_started(1).await;
    let held = apply(roster("lead")).await;
    assert!(
        matches!(
            held.entries.get(&identity),
            Some(DeclaredEntryOutcome::RoleMigrationHeld { .. })
        ),
        "{held:?}"
    );
    let deadline = std::time::Instant::now() + WAIT;
    while !holding() {
        assert!(
            std::time::Instant::now() < deadline,
            "the held member's run starts are held"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // An input that waits for a run the hold does not start: once the run in
    // flight settles, the release of the idle member is refused, and it
    // stays Live.
    let waiting = token("role-hold-resume-waiting");
    let _waiting = tokio::time::timeout(
        WAIT,
        fixture.handle.start_work_with_mode(
            entry.agent_runtime_id,
            entry.fence_token,
            WorkRef::new(),
            WorkSpec::new(waiting.as_str(), WorkOrigin::Internal),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the waiting input is admitted in time")
    .expect("the waiting input is admitted");
    fixture.client.release();
    tokio::time::timeout(WAIT, turn.wait())
        .await
        .expect("the run in flight finishes")
        .expect("the run in flight succeeds");

    tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("stop the mob");
    assert_eq!(
        fixture.residency(&identity),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "precondition: the held member is Live at the Stop"
    );
    assert!(
        live_actor(session.clone()).await,
        "precondition: the Stop kept the member's live actor"
    );

    // The host's customizer now names another auth binding.
    fixture
        .customizer
        .set_auth_binding(meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::global(),
            binding: meerkat_core::BindingId::parse("default_openai").expect("binding id"),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        });
    tokio::time::timeout(WAIT, fixture.handle.resume())
        .await
        .expect("the resume answers")
        .expect("resume the mob");

    assert!(
        live_actor(session.clone()).await,
        "the held member keeps its live actor through the explicit resume"
    );
    assert_eq!(
        fixture.residency(&identity),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "MobMachine records it Live, as it is"
    );
    assert_eq!(fixture.session(&identity).await, session);
    assert!(holding(), "its run starts stay held");
    assert!(
        fixture
            .handle
            .member_holds_run_starts(&identity, HostRunStartHoldReason::HostPreparation)
            .expect("the member's hold reads"),
        "one member's read answers as the list read: the held member's run starts are held"
    );
    assert!(
        !fixture
            .handle
            .member_holds_run_starts(
                &AgentIdentity::from("no-such-member"),
                HostRunStartHoldReason::HostPreparation,
            )
            .expect("an unseated member's hold reads"),
        "a member the mob does not seat holds nothing"
    );
    match fixture
        .handle
        .identity_entry(&identity)
        .expect("entry read")
    {
        IdentityEntryRead::Entry(view) => assert_eq!(
            view.host_preparation,
            Some(HostPreparationCause::RoleMigrationUndeclared),
            "the member stays held"
        ),
        other => panic!("the identity is an entry: {other:?}"),
    }
    fixture.finish().await;
}

/// A Live member whose role move the declared apply holds finishes the run it
/// has in flight, never preempted, while its run starts are held for its host
/// preparation (`HostPreparation`), and the mob releases it once that run
/// settled: it is Dormant, and every wake of it is refused. An apply that
/// restores the role ends the hold and its run-start hold, and the member
/// wakes again.
///
/// RED: drop the realization of the run-start hold (the hold a release tried
/// once, at the apply, left a busy member Live): the member is never listed
/// holding its run starts, and it stays Live, serving under its previous
/// role, after its run settled.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_live_member_finishes_its_run_and_is_released_when_idle() {
    use crate::HostRunStartHoldReason;
    use crate::runtime::{DeclaredEntry, DeclaredEntryOutcome, DeclaredRoster};

    let fixture = WakeFixture::build(
        "wake-role-hold-live",
        |_| {},
        |definition| {
            let lead = definition
                .profiles
                .get_mut(&ProfileName::from("lead"))
                .and_then(ProfileBinding::as_inline_mut)
                .expect("inline lead");
            lead.model = "gpt-5.5".to_string();
            lead.runtime_mode = crate::MobRuntimeMode::TurnDriven;
            lead.tools = ToolConfig {
                comms: true,
                ..ToolConfig::default()
            };
        },
        true,
    )
    .await;
    let identity = AgentIdentity::from(format!("role-hold-live-{}", Uuid::new_v4().simple()));
    let roster = |role: &str| {
        DeclaredRoster::complete([DeclaredEntry::new(SpawnMemberSpec::new(
            role,
            identity.clone(),
        ))])
    };
    let handle = &fixture.handle;
    let apply = |roster: DeclaredRoster| async move {
        tokio::time::timeout(WAIT, handle.apply_declared_roster(roster))
            .await
            .expect("the apply answers")
            .expect("the apply runs")
    };
    let holding = || {
        fixture
            .handle
            .members_holding_run_starts(HostRunStartHoldReason::HostPreparation)
            .expect("the hold read")
            .contains(&identity)
    };
    async fn wait_until(what: &str, done: impl Fn() -> bool) {
        let deadline = std::time::Instant::now() + WAIT;
        while !done() {
            assert!(std::time::Instant::now() < deadline, "{what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    let seated = apply(roster("worker")).await;
    assert!(
        matches!(
            seated.entries.get(&identity),
            Some(DeclaredEntryOutcome::Seated { .. })
        ),
        "{seated:?}"
    );
    fixture
        .ensure_live(&identity)
        .await
        .expect("the first wake builds the member");

    // A run in flight, its model reply held.
    fixture.client.block();
    let entry = fixture.entry(&identity).await;
    let in_flight = token("role-hold-in-flight");
    let turn = tokio::time::timeout(
        WAIT,
        fixture.handle.start_work_with_mode(
            entry.agent_runtime_id,
            entry.fence_token,
            WorkRef::new(),
            WorkSpec::new(in_flight.as_str(), WorkOrigin::Internal),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the delivery is admitted in time")
    .expect("the delivery is admitted");
    fixture.client.wait_started(1).await;

    let held = apply(roster("lead")).await;
    assert!(
        matches!(
            held.entries.get(&identity),
            Some(DeclaredEntryOutcome::RoleMigrationHeld { from, to })
                if from.as_str() == "worker" && to.as_str() == "lead"
        ),
        "{held:?}"
    );
    wait_until("the held member's run starts are held", &holding).await;
    assert_eq!(
        fixture.residency(&identity),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "the run in flight is never preempted"
    );

    fixture.client.release();
    tokio::time::timeout(WAIT, turn.wait())
        .await
        .expect("the run in flight finishes")
        .expect("the run in flight succeeds");
    wait_until("the mob releases the held member once it is idle", || {
        fixture.residency(&identity) == Some(mob_dsl::MemberMaterializationPhase::Dormant)
    })
    .await;
    assert_eq!(fixture.client.started_count(), 1, "no other run started");
    assert!(
        matches!(
            fixture.ensure_live(&identity).await,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::HostPreparationPending,
                ..
            })
        ),
        "every wake of the held member is refused"
    );

    let restored = apply(roster("worker")).await;
    assert!(
        matches!(
            restored.entries.get(&identity),
            Some(DeclaredEntryOutcome::Kept)
        ),
        "{restored:?}"
    );
    wait_until("the restored role releases the run-start hold", || {
        !holding()
    })
    .await;
    fixture
        .ensure_live(&identity)
        .await
        .expect("the member wakes once its role is restored");
    fixture.finish().await;
}

/// A spawn rollback that failed once and is then driven by a caller (a retire
/// of the half-seated member joins the owed rollback) cancels the member's
/// pending notices as its first attempt did: a notice handed to the lane
/// between the two attempts is not sent once the member has left its seat.
///
/// The spawn fails where it prepares its kickoff input, and the rollback's
/// first attempt cannot journal its start, so the rollback stays owed. A
/// failed notice of the member is then handed to the lane with its send
/// held, and the member is retired.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_spawn_rollback_driven_by_a_retire_sends_no_kickoff_notice_for_the_member() {
    let events = Arc::new(FaultInjectedMobEventStore::new());
    let fixture = WakeFixture::build_with_storage(
        "kickoff-notice-rollback-retire",
        |_| {},
        |definition| {
            definition.wiring.role_wiring = vec![RoleWiringRule {
                a: ProfileName::from("worker"),
                b: ProfileName::from("worker"),
            }];
        },
        false,
        None,
        MobStorage::with_events(events.clone()),
    )
    .await;
    let failed = crate::runtime::actor::kickoff_notice::hold_kickoff_notice_send_for_test(
        fixture.handle.mob_id(),
        "mob.kickoff_failed",
    );
    let peer = fixture.spawn("notice-retire-peer").await;
    let member = AgentIdentity::from(format!("notice-retire-member-{}", Uuid::new_v4().simple()));
    crate::runtime::actor::kickoff_notice::fail_autonomous_kickoff_start_for_test(&member);
    events.fail_appends_for("MemberRetirementStarted").await;
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::AutonomousHost);
    let spawned = tokio::time::timeout(ACTOR_HELD_CAP, fixture.handle.spawn_spec(spec))
        .await
        .expect("the spawn answers")
        .map(|_| ());
    events.allow_appends_for("MemberRetirementStarted").await;
    let refused = spawned.expect_err("the injected kickoff failure refuses the spawn");
    assert!(
        refused
            .to_string()
            .contains("rollback remains owned for retry"),
        "the rollback's first attempt failed and the rollback stays owed: {refused:?}"
    );

    // A notice of the half-seated member, handed to the lane between the
    // rollback's first attempt and the retire that drives its next one.
    emit_kickoff_notice(&fixture, &member, "mob.kickoff_failed").await;
    let handed_off = tokio::time::timeout(STEP, async {
        loop {
            if failed.arrived() >= 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .is_ok();
    let retired = tokio::time::timeout(WAIT, fixture.handle.retire(member.clone()))
        .await
        .expect("the retire answers");
    let seated_after = fixture
        .handle
        .get_member(&member)
        .await
        .expect("roster read")
        .is_some();

    failed.release();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let sent_after = failed.passed();
    let received = kickoff_notice_kinds(&fixture, &peer, &member).await;
    assert!(
        handed_off
            && retired.is_ok()
            && !seated_after
            && sent_after == 0
            && !received.iter().any(|kind| kind == "mob.kickoff_failed"),
        "a rollback driven by a retire left the member's kickoff notice to be delivered: the \
         notice reached its held send: {handed_off}; the retire answered {retired:?}; the member \
         stayed seated: {seated_after}; {sent_after} send(s) of the notice went on after the \
         rollback (0 expected); the peer holds {received:?}"
    );
    fixture.finish().await;
}

/// A retire admitted while a release's close is in flight retires the
/// member. The member's release is admitted and its close waits in the
/// runtime store (the finalization of the registration's unregister is
/// parked); the member is retired meanwhile; the store is opened and the
/// release answers. The retire, or the retirement the mob then owns, must
/// end `Retired`; no member may stand under the name; a second retire
/// answers `Ok`.
///
/// The row opens the store once the retire is with the actor: its
/// retirement started, or the actor parked it.
///
/// RED: a retirement that starts while MobMachine holds the member Live
/// over a registration that is closing. It routes a runtime retire to a
/// registration that is closed and ends stuck at `retire-runtime-route`,
/// and a second retire answers the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_admitted_while_a_releases_close_is_in_flight_retires_the_member() {
    let mut faults = None;
    let fixture = WakeFixture::build_with_runtime_store(
        "retire-in-release-close",
        |_| {},
        |_| {},
        false,
        None,
        MobStorage::in_memory(),
        |store| {
            let wrapper =
                crate::runtime::tests::actor_isolation::FaultInjectingRuntimeStore::wrapping(store);
            faults = Some(Arc::clone(&wrapper));
            wrapper
        },
    )
    .await;
    let faults = faults.expect("the fixture wraps its runtime store");
    let member = fixture.spawn("released-then-retired").await;
    let session = fixture.session(&member).await;

    // The release is admitted; its close parks in the store.
    faults.park_unregister_finalizations(&session);
    let release = {
        let handle = fixture.handle.clone();
        let released = member.clone();
        tokio::spawn(async move { handle.release_member(&released).await })
    };
    tokio::time::timeout(WAIT, async {
        while faults.parked_unregister_finalization_arrivals(&session) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the release's close reaches the store");

    let parked_before = parked_member_controls(&fixture, &member);
    let retire = {
        let handle = fixture.handle.clone();
        let retired = member.clone();
        tokio::spawn(async move { handle.retire(retired).await })
    };
    tokio::time::timeout(WAIT, async {
        while fixture.residency(&member).is_some()
            && parked_member_controls(&fixture, &member) == parked_before
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the retire reaches the actor: its retirement starts or it is parked");
    assert!(
        !release.is_finished(),
        "the release's close is still parked when the retire is with the actor"
    );

    faults.release_unregister_finalizations();
    let released = tokio::time::timeout(WAIT, release)
        .await
        .expect("the release answers once the store is opened")
        .expect("the release task joins");
    let retired = tokio::time::timeout(WAIT, retire)
        .await
        .expect("the retire answers")
        .expect("the retire task joins");
    let ended_retired = retire_ended_retired(&fixture, &member, &retired).await;
    let second = tokio::time::timeout(WAIT, fixture.handle.retire(member.clone())).await;
    let seated = fixture.handle.get_member(&member).await;
    assert!(
        released.is_ok()
            && ended_retired
            && matches!(second, Ok(Ok(())))
            && matches!(seated, Ok(None)),
        "a retire admitted while a release's close was in flight did not retire the member: the \
         release answered {released:?}; the retire answered {retired:?}; a second retire \
         answered {second:?}; the member after it: {seated:?}"
    );
    fixture.finish().await;
}

/// The actor's own count of the Retire, Respawn, Reload and Release controls
/// of `member` it has parked, read from its probe and not through the actor.
fn parked_member_controls(fixture: &WakeFixture, member: &AgentIdentity) -> u64 {
    fixture
        .handle
        .lifecycle_observations
        .parked_member_controls
        .borrow()
        .get(member)
        .copied()
        .unwrap_or(0)
}

/// Whether a retire that answered `retired` ended with the member retired:
/// `Ok`, or still running at its caller's budget and then settled `Retired`
/// by the mob, which owns it from there.
async fn retire_ended_retired(
    fixture: &WakeFixture,
    member: &AgentIdentity,
    retired: &Result<(), MobError>,
) -> bool {
    match retired {
        Ok(()) => true,
        Err(
            MobError::MemberRetirementInProgress { .. }
            | MobError::MemberRetirementAdmissionPending { .. },
        ) => {
            let Some(mut settlement) = fixture.handle.retirement_settlement(member) else {
                return false;
            };
            matches!(
                tokio::time::timeout(WAIT, settlement.settled()).await,
                Ok(Some(crate::runtime::RetirementSettlement::Retired))
            )
        }
        Err(_) => false,
    }
}

/// A member whose release answered and whose routed release never arrives.
/// The runtime sends the release of a closed registration to the mob after
/// the close's last step, as a command of its own, and that send can fail
/// to come (the registration holds no route to the mob, the send fails, the
/// registration is no longer the runtime's own when it would send). The
/// rows below hold that command for good: the returned sender is never
/// sent. The member's registration is closed; what MobMachine holds for the
/// member is what the mob itself made of the release.
async fn released_without_its_routed_release(
    label: &str,
    name: &str,
) -> (
    WakeFixture,
    AgentIdentity,
    crate::tokio::sync::watch::Sender<bool>,
) {
    let fixture = WakeFixture::new(label).await;
    let member = fixture.spawn(name).await;
    let routed_release =
        crate::runtime::composition::release_signal_test_hold::hold(member.as_str());
    tokio::time::timeout(WAIT, fixture.handle.release_member(&member))
        .await
        .expect("the release answers when its close ends")
        .expect("release a quiescent member");
    (fixture, member, routed_release)
}

/// A retire after a release whose routed release never arrives retires the
/// member.
///
/// RED: leave the member Live in MobMachine until the routed release
/// comes. The retirement routes a runtime retire to a registration that is
/// closed and ends stuck at `retire-runtime-route`; or, where the member's
/// controls wait for that release, the retire is never answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_after_a_release_whose_routed_release_never_arrives_retires_the_member() {
    let (fixture, member, _routed_release) =
        released_without_its_routed_release("release-unrouted-retire", "unrouted-retired").await;
    let retired = tokio::time::timeout(WAIT, fixture.handle.retire(member.clone())).await;
    let ended_retired = match &retired {
        Ok(answer) => retire_ended_retired(&fixture, &member, answer).await,
        Err(_) => false,
    };
    let seated = fixture.handle.get_member(&member).await;
    assert!(
        ended_retired && matches!(seated, Ok(None)),
        "a retire after a release whose routed release never arrived did not retire the member: \
         the retire answered {retired:?}; the member after it: {seated:?}"
    );
    fixture.finish().await;
}

/// A respawn after a release whose routed release never arrives seats the
/// member's next incarnation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_respawn_after_a_release_whose_routed_release_never_arrives_seats_the_successor() {
    let (fixture, member, _routed_release) =
        released_without_its_routed_release("release-unrouted-respawn", "unrouted-respawned").await;
    let generation = fixture.entry(&member).await.generation;
    let respawned = tokio::time::timeout(
        WAIT,
        fixture
            .handle
            .respawn_member(member.clone(), crate::runtime::MemberRespawn::new()),
    )
    .await;
    let seated = fixture.handle.get_member(&member).await;
    assert!(
        matches!(respawned, Ok(Ok(_)))
            && matches!(&seated, Ok(Some(entry)) if entry.generation != generation),
        "a respawn after a release whose routed release never arrived did not seat the \
         successor: the respawn answered {respawned:?}; the member after it: {seated:?}"
    );
    fixture.finish().await;
}

/// A registration reload after a release whose routed release never arrives
/// is answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reload_after_a_release_whose_routed_release_never_arrives_is_answered() {
    let (fixture, member, _routed_release) =
        released_without_its_routed_release("release-unrouted-reload", "unrouted-reloaded").await;
    let reloaded =
        tokio::time::timeout(WAIT, fixture.handle.reload_member_registration(&member)).await;
    assert!(
        reloaded.is_ok(),
        "a registration reload after a release whose routed release never arrived was not \
         answered"
    );
    fixture.finish().await;
}

/// A second release after a release whose routed release never arrives is
/// answered: nothing is left to release.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_after_a_release_whose_routed_release_never_arrives_is_answered() {
    let (fixture, member, _routed_release) =
        released_without_its_routed_release("release-unrouted-release", "unrouted-released").await;
    let released = tokio::time::timeout(WAIT, fixture.handle.release_member(&member)).await;
    assert!(
        matches!(released, Ok(Ok(()))),
        "a second release after a release whose routed release never arrived answered \
         {released:?}"
    );
    fixture.finish().await;
}

/// A Complete after a release whose routed release never arrives completes
/// the mob.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_complete_after_a_release_whose_routed_release_never_arrives_completes_the_mob() {
    let (fixture, _member, _routed_release) =
        released_without_its_routed_release("release-unrouted-complete", "unrouted-completed")
            .await;
    let completed = tokio::time::timeout(WAIT, fixture.handle.complete()).await;
    assert!(
        matches!(completed, Ok(Ok(()))),
        "a Complete after a release whose routed release never arrived answered {completed:?}"
    );
    fixture.finish().await;
}

/// A Reset after a release whose routed release never arrives resets the
/// mob: no member stands under the name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reset_after_a_release_whose_routed_release_never_arrives_resets_the_mob() {
    let (fixture, member, _routed_release) =
        released_without_its_routed_release("release-unrouted-reset", "unrouted-reset").await;
    let reset = tokio::time::timeout(WAIT, fixture.handle.reset()).await;
    let seated = fixture.handle.get_member(&member).await;
    assert!(
        matches!(reset, Ok(Ok(()))) && matches!(seated, Ok(None)),
        "a Reset after a release whose routed release never arrived answered {reset:?}; the \
         member after it: {seated:?}"
    );
    fixture.finish().await;
}

/// A RetireAll after a release whose routed release never arrives retires
/// the member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_all_after_a_release_whose_routed_release_never_arrives_retires_the_member() {
    let (fixture, member, _routed_release) =
        released_without_its_routed_release("release-unrouted-retire-all", "unrouted-all").await;
    let retired = tokio::time::timeout(WAIT, fixture.handle.retire_all()).await;
    let seated = fixture.handle.get_member(&member).await;
    assert!(
        matches!(retired, Ok(Ok(()))) && matches!(seated, Ok(None)),
        "a RetireAll after a release whose routed release never arrived answered {retired:?}; \
         the member after it: {seated:?}"
    );
    fixture.finish().await;
}

/// A Destroy after a release whose routed release never arrives destroys
/// the mob.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destroy_after_a_release_whose_routed_release_never_arrives_destroys_the_mob() {
    let (fixture, _member, _routed_release) =
        released_without_its_routed_release("release-unrouted-destroy", "unrouted-destroyed").await;
    let destroyed = tokio::time::timeout(WAIT, fixture.handle.destroy()).await;
    assert!(
        matches!(destroyed, Ok(Ok(_))),
        "a Destroy after a release whose routed release never arrived answered {destroyed:?}"
    );
    fixture.finish().await;
}

/// A release that closed nothing holds no later retire. The member has a
/// run in flight, so its release is refused retryably and no registration is
/// closed; the run ends; a retire then retires the member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_release_refused_for_work_in_flight_holds_no_later_retire() {
    let fixture = WakeFixture::new("release-busy-then-retire").await;
    let member = fixture.spawn("busy-released-then-retired").await;
    fixture.client.block();
    let started_before = fixture.client.started_count();
    let entry = fixture.entry(&member).await;
    let turn = fixture
        .handle
        .start_work_with_mode(
            entry.agent_runtime_id,
            entry.fence_token,
            WorkRef::new(),
            WorkSpec::new(token("busy-then-retire"), WorkOrigin::Internal),
            HandlingMode::Queue,
        )
        .await
        .expect("the turn is admitted");
    fixture.client.wait_started(started_before + 1).await;

    let refused = tokio::time::timeout(WAIT, fixture.handle.release_member(&member))
        .await
        .expect("the release answers");
    assert!(
        matches!(refused, Err(MobError::LifecycleOperationPending { .. })),
        "a release with work in flight is refused retryably: {refused:?}"
    );

    fixture.client.release();
    tokio::time::timeout(WAIT, turn.wait())
        .await
        .expect("the turn finishes")
        .expect("the turn succeeds");

    let retired = tokio::time::timeout(WAIT, fixture.handle.retire(member.clone())).await;
    let ended_retired = match &retired {
        Ok(answer) => retire_ended_retired(&fixture, &member, answer).await,
        Err(_) => false,
    };
    let seated = fixture.handle.get_member(&member).await;
    assert!(
        ended_retired && matches!(seated, Ok(None)),
        "a retire after a release that closed nothing did not retire the member: the retire \
         answered {retired:?}; the member after it: {seated:?}"
    );
    fixture.finish().await;
}

/// A peer message sent to a member while its release closes its
/// registration is refused, and the same message sent after the release
/// wakes the member and is delivered once. The release is admitted and its
/// close waits in the runtime store; a wired peer sends the member a
/// message meanwhile: the member's comms runtime is already gone, the send
/// is refused (a wiring error) and nothing is delivered. The store is
/// opened, the release answers and the member is Dormant; the peer sends
/// again, the member wakes and the message stands once in its transcript.
///
/// The row holds what a send meets in that window, before this change and
/// with it: the end of the close changes nothing of the member but its
/// residency.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_sent_while_its_recipients_release_is_closing_is_refused_and_wakes_it_later()
{
    let mut faults = None;
    let fixture = WakeFixture::build_with_runtime_store(
        "message-in-release-close",
        |_| {},
        |_| {},
        false,
        None,
        MobStorage::in_memory(),
        |store| {
            let wrapper =
                crate::runtime::tests::actor_isolation::FaultInjectingRuntimeStore::wrapping(store);
            faults = Some(Arc::clone(&wrapper));
            wrapper
        },
    )
    .await;
    let faults = faults.expect("the fixture wraps its runtime store");
    let sender = fixture.spawn("close-sender").await;
    let recipient = fixture.spawn("close-recipient").await;
    fixture.wire(&sender, &recipient).await;
    let session = fixture.session(&recipient).await;

    faults.park_unregister_finalizations(&session);
    let release = {
        let handle = fixture.handle.clone();
        let released = recipient.clone();
        tokio::spawn(async move { handle.release_member(&released).await })
    };
    tokio::time::timeout(WAIT, async {
        while faults.parked_unregister_finalization_arrivals(&session) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the release's close reaches the store");

    let body = token("in-close");
    let refused = tokio::time::timeout(
        WAIT,
        fixture.handle.send_peer_message(
            sender.clone(),
            recipient.clone(),
            body.as_str(),
            HandlingMode::Queue,
        ),
    )
    .await;
    let residency_in_close = fixture.residency(&recipient);
    let delivered_in_close = fixture
        .transcript(&session)
        .await
        .matches(body.as_str())
        .count();
    assert!(
        matches!(refused, Ok(Err(MobError::WiringError(_))))
            && residency_in_close == Some(mob_dsl::MemberMaterializationPhase::Live)
            && delivered_in_close == 0
            && !release.is_finished(),
        "a peer message sent while its recipient's release was closing: the send answered \
         {refused:?}; the recipient was {residency_in_close:?}; the message stands \
         {delivered_in_close} time(s) in its transcript; the release had answered: {}",
        release.is_finished()
    );

    faults.release_unregister_finalizations();
    tokio::time::timeout(WAIT, release)
        .await
        .expect("the release answers once the store is opened")
        .expect("the release task joins")
        .expect("release a quiescent member");
    fixture
        .wait_residency(
            &recipient,
            Some(mob_dsl::MemberMaterializationPhase::Dormant),
        )
        .await;

    let receipt = tokio::time::timeout(
        WAIT,
        fixture.handle.send_peer_message(
            sender.clone(),
            recipient.clone(),
            body.as_str(),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the second send answers")
    .expect("the released recipient is woken and the message handed off");
    assert_eq!(receipt.to, recipient);
    assert_eq!(fixture.delivered_count(&recipient, &body).await, 1);
    fixture
        .wait_residency(&recipient, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    fixture.finish().await;
}

/// A host delivery to a member while its release closes its registration
/// runs once, and the member serves afterwards. As the peer message's row,
/// with the host's own work in the peer's place.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_delivery_while_its_members_release_is_closing_runs_once() {
    let mut faults = None;
    let fixture = WakeFixture::build_with_runtime_store(
        "delivery-in-release-close",
        |_| {},
        |_| {},
        false,
        None,
        MobStorage::in_memory(),
        |store| {
            let wrapper =
                crate::runtime::tests::actor_isolation::FaultInjectingRuntimeStore::wrapping(store);
            faults = Some(Arc::clone(&wrapper));
            wrapper
        },
    )
    .await;
    let faults = faults.expect("the fixture wraps its runtime store");
    let member = fixture.spawn("close-delivered").await;
    let session = fixture.session(&member).await;
    let entry = fixture.entry(&member).await;

    faults.park_unregister_finalizations(&session);
    let release = {
        let handle = fixture.handle.clone();
        let released = member.clone();
        tokio::spawn(async move { handle.release_member(&released).await })
    };
    tokio::time::timeout(WAIT, async {
        while faults.parked_unregister_finalization_arrivals(&session) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the release's close reaches the store");

    let body = token("in-close-host");
    let delivery = {
        let handle = fixture.handle.clone();
        let body = body.clone();
        tokio::spawn(async move {
            match handle
                .start_work_with_mode(
                    entry.agent_runtime_id,
                    entry.fence_token,
                    WorkRef::new(),
                    WorkSpec::new(body, WorkOrigin::Internal),
                    HandlingMode::Queue,
                )
                .await
            {
                Ok(turn) => Ok(turn.wait().await.map(|_| ())),
                Err(error) => Err(error),
            }
        })
    };
    let _ = tokio::time::timeout(STEP, async {
        while !delivery.is_finished()
            && fixture.residency(&member) != Some(mob_dsl::MemberMaterializationPhase::Waking)
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    let residency_in_close = fixture.residency(&member);

    faults.release_unregister_finalizations();
    let released = tokio::time::timeout(WAIT, release)
        .await
        .expect("the release answers once the store is opened")
        .expect("the release task joins");
    let delivered = tokio::time::timeout(WAIT, delivery).await;
    let _ = tokio::time::timeout(STEP, async {
        while fixture
            .transcript(&session)
            .await
            .matches(body.as_str())
            .count()
            == 0
            || fixture.residency(&member) != Some(mob_dsl::MemberMaterializationPhase::Live)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    let stands = fixture
        .transcript(&session)
        .await
        .matches(body.as_str())
        .count();
    let residency = fixture.residency(&member);
    assert!(
        released.is_ok()
            && matches!(delivered, Ok(Ok(Ok(Ok(())))))
            && stands == 1
            && residency == Some(mob_dsl::MemberMaterializationPhase::Live),
        "a host delivery while its member's release was closing: the release answered \
         {released:?}; the delivery answered {delivered:?}; its text stands {stands} time(s) \
         in the member's transcript; the member was {residency_in_close:?} when the store was \
         opened and is {residency:?} now"
    );
    fixture.finish().await;
}

/// The incarnation MobMachine holds marked as closing for `member`'s
/// release, when it holds one.
fn release_closing(
    fixture: &WakeFixture,
    member: &AgentIdentity,
) -> Option<mob_dsl::AgentRuntimeId> {
    fixture
        .handle
        .machine_state_watch_rx
        .borrow()
        .member_release_closing
        .get(&mob_dsl::AgentIdentity::from_domain(member))
        .cloned()
}

/// A marker behind the commands the row sent before it: when it answers,
/// the actor has handled them.
async fn actor_handled_what_was_sent(fixture: &WakeFixture) {
    let marker = fixture
        .handle
        .enqueue_actor_command_for_test(|reply_tx| crate::runtime::state::MobCommand::ObserveIdle {
            reply_tx,
        })
        .await
        .expect("the marker reaches the actor");
    let _ = tokio::time::timeout(WAIT, marker)
        .await
        .expect("the marker answers")
        .expect("the actor replies");
}

/// A held member's releases close its registration once. An apply that
/// holds a Live member for an undeclared role move releases it twice, by
/// its own release and by the actor's release of the held member, in either
/// order. The first close waits in the runtime store; MobMachine holds the
/// member marked as closing. The row sends the held member's release once
/// more: MobMachine refuses its begin, so it closes nothing and ends
/// nothing, and the mark of the close that runs still stands. The store is
/// opened: the apply answers the hold, the member is Dormant, the mark is
/// gone, and one unregister reached the store.
///
/// RED: drop the begin's `member_release_not_closing` guard
/// (`BeginMemberReleaseClose`). The repeated release's begin is admitted,
/// its close closes nothing, and its end ends the mark of the close that
/// still waits in the store: the row reads no mark there ("MobMachine holds
/// the member marked while its close runs", left: None).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_held_members_releases_close_its_registration_once() {
    use crate::runtime::{DeclaredEntry, DeclaredEntryOutcome, DeclaredRoster};

    let mut faults = None;
    let fixture = WakeFixture::build_with_runtime_store(
        "role-hold-releases",
        |_| {},
        |definition| {
            let lead = definition
                .profiles
                .get_mut(&ProfileName::from("lead"))
                .and_then(ProfileBinding::as_inline_mut)
                .expect("inline lead");
            lead.model = "gpt-5.5".to_string();
            lead.runtime_mode = crate::MobRuntimeMode::TurnDriven;
            lead.tools = ToolConfig {
                comms: true,
                ..ToolConfig::default()
            };
        },
        true,
        None,
        MobStorage::in_memory(),
        |store| {
            let wrapper =
                crate::runtime::tests::actor_isolation::FaultInjectingRuntimeStore::wrapping(store);
            faults = Some(Arc::clone(&wrapper));
            wrapper
        },
    )
    .await;
    let faults = faults.expect("the fixture wraps its runtime store");
    let identity = AgentIdentity::from(format!("held-released-{}", Uuid::new_v4().simple()));
    let entry = |role: &str| DeclaredEntry::new(SpawnMemberSpec::new(role, identity.clone()));

    let seated = tokio::time::timeout(
        WAIT,
        fixture
            .handle
            .apply_declared_roster(DeclaredRoster::partial([entry("worker")])),
    )
    .await
    .expect("the apply answers")
    .expect("the apply runs");
    let session = match seated.entries.get(&identity) {
        Some(DeclaredEntryOutcome::Seated { session_id, .. }) => session_id.clone(),
        other => panic!("the identity is seated: {other:?}"),
    };
    fixture
        .ensure_live(&identity)
        .await
        .expect("the first wake builds the member");
    fixture.wait_binding_landed(&identity).await;
    let runtime_id =
        mob_dsl::AgentRuntimeId::from_domain(&fixture.entry(&identity).await.agent_runtime_id);

    // The apply holds the member's undeclared role move and releases it;
    // the first close parks in the store.
    faults.park_unregister_finalizations(&session);
    let held = {
        let handle = fixture.handle.clone();
        let roster = DeclaredRoster::partial([entry("lead")]);
        tokio::spawn(async move { handle.apply_declared_roster(roster).await })
    };
    tokio::time::timeout(WAIT, async {
        while faults.parked_unregister_finalization_arrivals(&session) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("a release's close reaches the store");
    actor_handled_what_was_sent(&fixture).await;
    assert_eq!(
        release_closing(&fixture, &identity),
        Some(runtime_id.clone()),
        "MobMachine holds the member marked while its close runs"
    );

    // The held member's release once more, while the close runs. The
    // command carries no reply, so the receiver is dropped at once.
    drop(
        fixture
            .handle
            .enqueue_actor_command_for_test::<()>(|_| {
                crate::runtime::state::MobCommand::ReleaseHeldMember {
                    agent_identity: identity.clone(),
                    session_id: session.clone(),
                }
            })
            .await
            .expect("the held member's release reaches the actor"),
    );
    actor_handled_what_was_sent(&fixture).await;
    for _ in 0..30 {
        assert_eq!(
            release_closing(&fixture, &identity),
            Some(runtime_id.clone()),
            "a release refused at its begin ends no mark: the mark of the close that runs \
             stands until that close ends"
        );
        assert_eq!(
            fixture.residency(&identity),
            Some(mob_dsl::MemberMaterializationPhase::Live)
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        faults.parked_unregister_finalization_arrivals(&session),
        1,
        "one close of the member's registration runs"
    );

    faults.release_unregister_finalizations();
    let held = tokio::time::timeout(WAIT, held)
        .await
        .expect("the apply answers once the store is opened")
        .expect("the apply task joins")
        .expect("the apply runs");
    assert!(
        matches!(
            held.entries.get(&identity),
            Some(DeclaredEntryOutcome::RoleMigrationHeld { from, to })
                if from.as_str() == "worker" && to.as_str() == "lead"
        ),
        "the apply answers the hold; no release's caller is left unanswered: {held:?}"
    );
    fixture
        .wait_residency(
            &identity,
            Some(mob_dsl::MemberMaterializationPhase::Dormant),
        )
        .await;
    actor_handled_what_was_sent(&fixture).await;
    assert_eq!(
        release_closing(&fixture, &identity),
        None,
        "the close's end ends its mark"
    );
    assert_eq!(
        faults.parked_unregister_finalization_arrivals(&session),
        1,
        "the member's registration was closed once"
    );
    fixture.finish().await;
}

/// A retirement that meets a release of the same member in progress is
/// answered "pending" and has run none of its steps: MobMachine is
/// unchanged, the member stays seated and Live, and neither the drain of
/// member-live mutations nor the close of the member's live channel has run.
/// The member effect lane queues an effect it may not start yet (the row
/// holds its start by the lane's test seam, as the graph gate holds it):
/// MobMachine holds no mark for a close that is queued, so a retire of the
/// member is admitted, and its own first stage queues behind the close. Let
/// go, the close starts first and MobMachine marks the member; the row keeps
/// the close in the store, so the retirement's first stage starts while the
/// mark stands. The step that starts it reads the mark, and the retire
/// answers that a release of the member is pending (the code a busy release
/// answers). With the store opened the release answers, the member is
/// Dormant, and a second retire runs both steps and retires it.
///
/// RED: drop the mark's read from the begin of the retirement's first stage.
/// The retire is still answered pending, at its start, after it took the
/// member-live mutation tasks to drain and ran its live close stage.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_that_meets_a_queued_releases_close_is_answered_pending() {
    use crate::runtime::actor::member_effect_lane::member_effect_start_test_hold;
    use crate::runtime::actor::retirement_stage_hold;
    use crate::runtime::actor::retirement_stage_test_hooks as stages;

    let mut faults = None;
    let fixture = WakeFixture::build_with_runtime_store(
        "retire-with-release-queued",
        |_| {},
        |_| {},
        false,
        None,
        MobStorage::in_memory(),
        |store| {
            let wrapper =
                crate::runtime::tests::actor_isolation::FaultInjectingRuntimeStore::wrapping(store);
            faults = Some(Arc::clone(&wrapper));
            wrapper
        },
    )
    .await;
    let faults = faults.expect("the fixture wraps its runtime store");
    let member = fixture.spawn("queued-close-retired").await;
    let session = fixture.session(&member).await;
    let mob_id = fixture.handle.mob_id().to_string();
    let queued = |count: usize| {
        let mob_id = mob_id.clone();
        async move {
            tokio::time::timeout(WAIT, async {
                while member_effect_start_test_hold::queued(&mob_id) < count {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the member effect is queued behind the hold");
        }
    };

    faults.park_unregister_finalizations(&session);
    member_effect_start_test_hold::hold(&mob_id);
    let parked_before = parked_member_controls(&fixture, &member);
    let release = {
        let handle = fixture.handle.clone();
        let released = member.clone();
        tokio::spawn(async move { handle.release_member(&released).await })
    };
    queued(1).await;
    let marked_while_queued = release_closing(&fixture, &member);
    // A hold that never blocks: it only records whether the member's next
    // live close stage ran.
    let live_close = retirement_stage_hold::install(&member, "retire-live-close");
    live_close.release();
    let retire = {
        let handle = fixture.handle.clone();
        let retired = member.clone();
        tokio::spawn(async move { handle.retire(retired).await })
    };
    queued(2).await;
    let retire_parked_while_queued = parked_member_controls(&fixture, &member) != parked_before;
    let answered_while_queued = release.is_finished() || retire.is_finished();

    member_effect_start_test_hold::release(&mob_id);
    tokio::time::timeout(WAIT, async {
        while faults.parked_unregister_finalization_arrivals(&session) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the release's close reaches the store");
    let retired = tokio::time::timeout(WAIT, retire)
        .await
        .expect("the retire answers while the close runs")
        .expect("the retire task joins");
    let pending = matches!(
        &retired,
        Err(MobError::SharedRetirementFailure(cause))
            if matches!(cause.as_ref(), MobError::LifecycleOperationPending { .. })
    );
    let code = retired.as_ref().err().and_then(MobError::wire_error_code);
    let residency_at_the_answer = fixture.residency(&member);
    let marked_at_the_answer = release_closing(&fixture, &member);
    let release_answered_in_the_close = release.is_finished();
    let drains_at_the_answer = stages::live_mutation_drains(&member);
    let live_close_ran_at_the_answer = live_close.was_entered();

    faults.release_unregister_finalizations();
    let released = tokio::time::timeout(WAIT, release)
        .await
        .expect("the release answers once the store is opened")
        .expect("the release task joins");
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Dormant))
        .await;
    let seated_after_release = fixture.handle.get_member(&member).await;
    let second = tokio::time::timeout(WAIT, fixture.handle.retire(member.clone()))
        .await
        .expect("the second retire answers");
    let ended_retired = retire_ended_retired(&fixture, &member, &second).await;
    let drains_after_the_second = stages::live_mutation_drains(&member);
    let live_close_ran_in_the_second = live_close.was_entered();
    assert!(
        marked_while_queued.is_none()
            && !retire_parked_while_queued
            && !answered_while_queued
            && pending
            && code == Some(meerkat_contracts::ErrorCode::SessionBusy)
            && residency_at_the_answer == Some(mob_dsl::MemberMaterializationPhase::Live)
            && marked_at_the_answer.is_some()
            && !release_answered_in_the_close
            && drains_at_the_answer == 0
            && !live_close_ran_at_the_answer
            && released.is_ok()
            && matches!(seated_after_release, Ok(Some(_)))
            && ended_retired
            && drains_after_the_second == 1
            && live_close_ran_in_the_second
            && release_closing(&fixture, &member).is_none(),
        "a retire that met a queued release's close: MobMachine held the member marked while \
         the close was queued: {marked_while_queued:?}; the retire was parked while the close \
         was queued: {retire_parked_while_queued}; either had answered then: \
         {answered_while_queued}; the retire answered {retired:?} (wire code {code:?}) with \
         the member {residency_at_the_answer:?}, marked {marked_at_the_answer:?}, the release \
         answered by then: {release_answered_in_the_close}; by that answer the retirement had \
         taken the member-live mutation tasks {drains_at_the_answer} time(s) and its live \
         close stage had run: {live_close_ran_at_the_answer}; the release answered \
         {released:?}; the member after it: {seated_after_release:?}; a second retire \
         answered {second:?}, took the tasks {drains_after_the_second} time(s) in all and ran \
         its live close stage: {live_close_ran_in_the_second}"
    );
    fixture.finish().await;
}

/// A member whose release's close failed after its registration's teardown
/// began, with what a row needs to act on it.
struct FailedClose {
    fixture: WakeFixture,
    faults: Arc<crate::runtime::tests::actor_isolation::FaultInjectingRuntimeStore>,
    machine: Arc<meerkat_runtime::MeerkatMachine>,
    member: AgentIdentity,
    session: SessionId,
    entry: crate::roster::RosterEntry,
    /// The registration the release closed.
    released: meerkat_runtime::RuntimeSessionRegistrationWitness,
}

impl FailedClose {
    /// Whether the runtime still holds the registration the release closed
    /// as its session's registration, with no runtime loop attached: what a
    /// teardown that failed after it took hold leaves behind, the anchor a
    /// later unregister retries from.
    async fn leftover_registration_stands(&self) -> bool {
        self.machine
            .current_session_registration_witness(&self.session)
            .await
            .is_some_and(|current| current == self.released && !current.has_ended())
            && !self
                .machine
                .session_has_live_executor_attachment(&self.session)
                .await
    }

    /// Whether a retire of the member retired it, with no member under the
    /// name and no registration of its session left behind.
    async fn retire_ends_retired(&self) -> (Result<(), MobError>, bool) {
        let retired = tokio::time::timeout(WAIT, self.fixture.handle.retire(self.member.clone()))
            .await
            .expect("the retire answers");
        let ended = retire_ended_retired(&self.fixture, &self.member, &retired).await
            && matches!(self.fixture.handle.get_member(&self.member).await, Ok(None))
            && self
                .machine
                .current_session_registration_witness(&self.session)
                .await
                .is_none();
        (retired, ended)
    }
}

/// A release whose close fails after its registration's teardown began
/// leaves the member Dormant. The store fails the write that ends the
/// registration's unregister, a definite failure the runtime rolls back to
/// an anchor: the same registration, with no runtime loop, that a later
/// unregister retries from. The release answers the failure; that
/// registration serves nothing any more, so MobMachine holds the member
/// Dormant, and the mark ends with the close. The store keeps failing that
/// write until the row turns the fault off.
async fn released_with_a_failed_close(label: &str, name: &str) -> FailedClose {
    let mut faults = None;
    let fixture = WakeFixture::build_with_runtime_store(
        label,
        |_| {},
        |_| {},
        false,
        None,
        MobStorage::in_memory(),
        |store| {
            let wrapper =
                crate::runtime::tests::actor_isolation::FaultInjectingRuntimeStore::wrapping(store);
            faults = Some(Arc::clone(&wrapper));
            wrapper
        },
    )
    .await;
    let faults = faults.expect("the fixture wraps its runtime store");
    let member = fixture.spawn(name).await;
    let session = fixture.session(&member).await;
    let entry = fixture.entry(&member).await;
    let machine = MobSessionService::acquire_runtime_adapter(&*fixture.service, None)
        .expect("the service's runtime")
        .expect("a runtime-backed service");
    let released = machine
        .current_session_registration_witness(&session)
        .await
        .expect("the live member is registered");

    faults.fail_unregister_finalizations(
        &session,
        Some(crate::runtime::tests::actor_isolation::UnregisterFinalizationFault::WriteFailed),
    );
    let failed = tokio::time::timeout(WAIT, fixture.handle.release_member(&member)).await;
    actor_handled_what_was_sent(&fixture).await;
    let closed = FailedClose {
        fixture,
        faults,
        machine,
        member,
        session,
        entry,
        released,
    };
    let residency = closed.fixture.residency(&closed.member);
    let marked = release_closing(&closed.fixture, &closed.member);
    let leftover = closed.leftover_registration_stands().await;
    assert!(
        matches!(failed, Ok(Err(MobError::Internal(_))))
            && residency == Some(mob_dsl::MemberMaterializationPhase::Dormant)
            && marked.is_none()
            && leftover,
        "a release whose close failed after its teardown began: it answered {failed:?}; the \
         member was {residency:?} and MobMachine held it marked: {marked:?}; the released \
         registration stood with no runtime loop: {leftover}"
    );
    closed
}

/// A host delivery to a member whose release's close failed after its
/// teardown began wakes it and runs once: the wake replaces the leftover
/// registration with one that serves. A retire then retires the member as
/// a Live one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_host_delivery_after_a_release_whose_close_failed_wakes_the_member_once() {
    let closed = released_with_a_failed_close("delivery-after-failed-close", "close-failed").await;
    closed
        .faults
        .fail_unregister_finalizations(&closed.session, None);
    let body = token("after-failed-close");
    let delivered = tokio::time::timeout(WAIT, async {
        match closed
            .fixture
            .handle
            .start_work_with_mode(
                closed.entry.agent_runtime_id.clone(),
                closed.entry.fence_token,
                WorkRef::new(),
                WorkSpec::new(body.clone(), WorkOrigin::Internal),
                HandlingMode::Queue,
            )
            .await
        {
            Ok(turn) => Ok(turn.wait().await.map(|_| ())),
            Err(error) => Err(error),
        }
    })
    .await;
    let stands = closed
        .fixture
        .transcript(&closed.session)
        .await
        .matches(body.as_str())
        .count();
    let residency = closed.fixture.residency(&closed.member);
    let serving = closed
        .machine
        .current_session_registration_witness(&closed.session)
        .await
        .is_some_and(|current| current != closed.released)
        && closed
            .machine
            .session_has_live_executor_attachment(&closed.session)
            .await;
    let (retired, ended) = closed.retire_ends_retired().await;
    assert!(
        matches!(delivered, Ok(Ok(Ok(()))))
            && stands == 1
            && residency == Some(mob_dsl::MemberMaterializationPhase::Live)
            && serving
            && ended,
        "a host delivery after a failed close answered {delivered:?}; its text stands {stands} \
         time(s) in the member's transcript; the member was {residency:?} over a new \
         registration that serves: {serving}; a retire answered {retired:?}"
    );
    closed.fixture.finish().await;
}

/// A retire of a member whose release's close failed after its teardown
/// began ends the leftover registration first and retires the member. With
/// the store writing again the retirement retries that registration's
/// unregister before anything else of its own, and then runs as a Dormant
/// member's does.
///
/// RED: drop the retirement's step that ends the leftover registration
/// first. The retire ends stuck at `retire-ingress-detach`: the runtime
/// refuses the detach of a session whose registration is "a teardown-only
/// unregister retry anchor", and the member and the registration stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_after_a_release_whose_close_failed_ends_the_leftover_registration() {
    let closed = released_with_a_failed_close("retire-after-failed-close", "close-failed").await;
    closed
        .faults
        .fail_unregister_finalizations(&closed.session, None);
    let (retired, ended) = closed.retire_ends_retired().await;
    assert!(
        ended,
        "a retire of a member whose release's close failed answered {retired:?}; the member \
         after it: {:?}; a registration of its session stood: {}",
        closed.fixture.handle.get_member(&closed.member).await,
        closed
            .machine
            .current_session_registration_witness(&closed.session)
            .await
            .is_some()
    );
    closed.fixture.finish().await;
}

/// A second release of such a member answers Ok and changes nothing (the
/// member is Dormant: nothing is materialized to release), so the leftover
/// registration still stands; a retire then ends it and retires the member.
///
/// RED: drop the retirement's step that ends the leftover registration
/// first. The second release still answers Ok over a Dormant member, and
/// the retire ends stuck at `retire-ingress-detach` over the anchor.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_after_a_second_release_of_a_failed_close_ends_the_leftover_registration() {
    let closed =
        released_with_a_failed_close("release-twice-after-failed-close", "close-failed").await;
    closed
        .faults
        .fail_unregister_finalizations(&closed.session, None);
    let second = tokio::time::timeout(WAIT, closed.fixture.handle.release_member(&closed.member))
        .await
        .expect("the second release answers");
    actor_handled_what_was_sent(&closed.fixture).await;
    let residency = closed.fixture.residency(&closed.member);
    let leftover = closed.leftover_registration_stands().await;
    let (retired, ended) = closed.retire_ends_retired().await;
    assert!(
        second.is_ok()
            && residency == Some(mob_dsl::MemberMaterializationPhase::Dormant)
            && leftover
            && ended,
        "a second release after a failed close answered {second:?}; the member was \
         {residency:?}; the leftover registration stood after it: {leftover}; a retire \
         answered {retired:?}"
    );
    closed.fixture.finish().await;
}

/// While the store still fails the write that ends the leftover
/// registration's unregister, a retire of such a member answers that
/// failure and has started nothing: the member is seated and Dormant, and
/// the leftover registration stands. With the store writing again the same
/// retire retires the member.
///
/// RED: drop the retirement's step that ends the leftover registration
/// first. The retire answers a retirement stuck at `retire-ingress-detach`
/// that names the anchor, not the store's failure, and with the store
/// writing again a retire answers the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_after_a_failed_close_answers_the_unregisters_failure_while_the_store_fails() {
    let closed = released_with_a_failed_close("retire-while-the-store-fails", "close-failed").await;
    let refused = tokio::time::timeout(WAIT, closed.fixture.handle.retire(closed.member.clone()))
        .await
        .expect("the retire answers while the store fails");
    actor_handled_what_was_sent(&closed.fixture).await;
    let text = format!("{refused:?}");
    let not_started = matches!(&refused, Err(MobError::SharedRetirementFailure(_)));
    let seated = closed.fixture.handle.get_member(&closed.member).await;
    let residency = closed.fixture.residency(&closed.member);
    let leftover = closed.leftover_registration_stands().await;

    closed
        .faults
        .fail_unregister_finalizations(&closed.session, None);
    let (retired, ended) = closed.retire_ends_retired().await;
    assert!(
        not_started
            && text.contains("Store write failed")
            && !text.contains("teardown-only")
            && matches!(seated, Ok(Some(_)))
            && residency == Some(mob_dsl::MemberMaterializationPhase::Dormant)
            && leftover
            && ended,
        "a retire while the store failed the leftover registration's unregister answered \
         {refused:?}; the member after it: {seated:?}, {residency:?}; the leftover \
         registration stood: {leftover}; with the store writing a retire answered {retired:?}"
    );
    closed.fixture.finish().await;
}

/// How the notice of a turn under a WorkGraph attention projection begins.
const ATTENTION_NOTICE: &str = "Continue from the WorkGraph attention projection";

/// A host's WorkGraph service over a store of its own, for a row's mob.
fn attention_rows_host_workgraph() -> meerkat::WorkGraphService {
    meerkat::WorkGraphService::with_scope(
        Arc::new(meerkat::MemoryWorkGraphStore::new()),
        "wake-attention-realm",
        meerkat::WorkNamespace::new("goals").expect("namespace"),
    )
}

/// A pursuit of a host that opted in to the attention ledger, for the
/// bindings `pursues` says yes to: the host's WorkGraph is a SQLite store
/// with its continuity witness held and its ledger made. Answers the
/// pursuit and the host's two directories, which the row keeps.
async fn opted_in_pursuit(
    pursues: crate::WorkGraphPursuitPredicate,
) -> (
    crate::WorkGraphPursuit,
    (tempfile::TempDir, tempfile::TempDir),
) {
    let (service, directories) = super::workgraph_pursuit_rows::opted_in_host_service().await;
    let pursuit = crate::WorkGraphPursuit::new(service, pursues);
    assert!(
        pursuit.weighs_writes(),
        "the pursuit of a host that opted in is told of its writes"
    );
    (pursuit, directories)
}

/// A goal in the realm of the fixture's mob whose attention is bound to
/// `member` in the pursue mode, and the projection of that binding as the
/// store holds it. On a host that opted in to the attention ledger its
/// creation owes the member the first turn.
async fn bound_goal_projection(
    fixture: &WakeFixture,
    host_workgraph: &meerkat::WorkGraphService,
    member: &AgentIdentity,
) -> meerkat::AttentionContextProjection {
    let mob_workgraph =
        crate::mob_scoped_workgraph_service(host_workgraph, fixture.handle.mob_id())
            .expect("mob realm")
            .expect("the mob's WorkGraph service");
    let goal = mob_workgraph
        .create_goal(meerkat::GoalCreateRequest {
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
            target: crate::lower_agent_identity_attention_target(fixture.handle.mob_id(), member)
                .expect("the member's owner target"),
            mode: meerkat::WorkAttentionMode::Pursue,
            completion_policy: meerkat::WorkCompletionPolicy::SelfAttest,
            delegated_authority: meerkat::AttentionDelegatedAuthority::AddEvidence,
            projection_policy: meerkat::AttentionProjectionPolicy::default(),
        })
        .await
        .expect("create the goal the member is bound to");
    mob_workgraph
        .attention_projection(meerkat::AttentionProjectionRequest {
            binding_id: goal.attention.binding_id,
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the binding's projection")
        .projection
}

/// Hand the continuation of `projection` to `member` and answer what the
/// one who hands it over is answered.
async fn hand_over(
    fixture: &WakeFixture,
    member: &AgentIdentity,
    projection: &meerkat::AttentionContextProjection,
) -> Result<crate::MemberTurnHandle, MobError> {
    // The mob's door takes an attention continuation only as the
    // hand-over of a started turn. Each row hands over the same start, so
    // a second hand-over of a row is the same input to the session.
    let continuation = super::as_a_started_attention_turn(
        meerkat::surface::workgraph_attention_continuation(projection)
            .expect("the projection's continuation"),
        projection,
        1,
    );
    tokio::time::timeout(
        WAIT,
        fixture.handle.start_attention_continuation(
            member,
            &fixture
                .handle
                .resolve_bridge_session_id(member)
                .await
                .unwrap_or_else(meerkat_core::SessionId::new),
            continuation,
        ),
    )
    .await
    .expect("the handover answers")
    .map_err(|error| match error {
        meerkat::AttentionTurnHandOverError::Refused(e)
        | meerkat::AttentionTurnHandOverError::Failed(e) => e,
    })
}

/// A WorkGraph attention continuation handed to a member that is seated and
/// not materialized brings it up: the member is live afterwards, the host
/// prepared its build exactly once, and the member takes one turn that
/// starts from the continuation's notice, with WorkGraph tools.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_attention_continuation_wakes_a_released_member_once_and_it_takes_one_turn() {
    let host_workgraph = attention_rows_host_workgraph();
    let fixture = WakeFixture::with_workgraph("wake-attention", host_workgraph.clone(), None).await;
    let member = fixture.spawn("attention-member").await;
    let projection = bound_goal_projection(&fixture, &host_workgraph, &member).await;
    fixture.release(&member).await;
    let started_before = fixture.client.started_count();

    let turn = hand_over(&fixture, &member, &projection)
        .await
        .expect("the member's session admits the continuation");
    let admission = turn
        .admission()
        .expect("the one who handed it over is answered with the admission");
    assert!(
        !admission.deduplicated,
        "the first handover of a continuation matches no earlier one"
    );
    tokio::time::timeout(WAIT, turn.wait())
        .await
        .expect("the continuation's turn finishes")
        .expect("the continuation's turn succeeds");

    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Live),
        "the continuation brought the member up"
    );
    assert_eq!(
        fixture.preparer.prepared_count(),
        1,
        "the member's build was prepared exactly once"
    );
    assert_eq!(
        fixture.client.started_count() - started_before,
        1,
        "the member's model is called once for the continuation"
    );
    assert_eq!(
        fixture.client.requests_mentioning(ATTENTION_NOTICE),
        1,
        "that call starts from the continuation's notice"
    );
    let tools = fixture.client.tools_of_request_mentioning(ATTENTION_NOTICE);
    assert!(
        tools.iter().any(|tool| tool.starts_with("workgraph_")),
        "the turn has WorkGraph tools: {tools:?}"
    );
    fixture.finish().await;
}

/// An opened pursuit that is not bound to its mob materializes nobody. A
/// goal is bound to a member, the member is released (seated, not
/// materialized) and the pursuit of the mob's realm is opened. The bound
/// item is then written, which the opened pursuit is told: the member stays
/// Dormant, the host prepares no build and no model is called. Bound to the
/// mob, the pursuit makes its start-time pass, which starts the turn that
/// write owes: the member is brought up and takes one turn from the notice.
/// The notice that waited is weighed after it and finds that start
/// outstanding.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_opened_pursuit_that_is_not_bound_materializes_nobody() {
    let (pursuit, _host_directories) =
        opted_in_pursuit(Arc::new(|_: &meerkat::WorkAttentionBinding| true)).await;
    let host_workgraph = pursuit.workgraph_service().clone();
    let fixture =
        WakeFixture::with_workgraph("wake-opened-pursuit", host_workgraph.clone(), None).await;
    let member = fixture.spawn("opened-pursuit-member").await;
    // Bound before the pursuit is opened: the goal's own creation is told
    // to nobody.
    let projection = bound_goal_projection(&fixture, &host_workgraph, &member).await;
    fixture.release(&member).await;
    let prepared_before = fixture.preparer.prepared_count();
    let started_before = fixture.client.started_count();

    let opened = pursuit
        .open(fixture.handle.mob_id())
        .expect("open the pursuit");
    let mob_workgraph =
        crate::mob_scoped_workgraph_service(&host_workgraph, fixture.handle.mob_id())
            .expect("mob realm")
            .expect("the mob's WorkGraph service");
    let revision: meerkat::UpdateWorkItemRequest = serde_json::from_value(serde_json::json!({
        "id": projection.work_ref.item_id,
        "expected_revision": projection.item_revision,
        "description": "revised while the pursuit is open and not bound",
    }))
    .expect("an item revision");
    mob_workgraph
        .update(revision)
        .await
        .expect("revise the bound item");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "an opened pursuit that is not bound leaves a member that is not materialized as it is"
    );
    assert_eq!(
        fixture.preparer.prepared_count(),
        prepared_before,
        "an opened pursuit that is not bound has no build prepared"
    );
    assert_eq!(
        fixture.client.started_count(),
        started_before,
        "an opened pursuit that is not bound calls no model"
    );

    opened
        .bind(&fixture.handle)
        .expect("bind the opened pursuit");
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    fixture.client.wait_started(started_before + 1).await;
    assert_eq!(
        fixture.client.requests_mentioning(ATTENTION_NOTICE),
        1,
        "bound, the pursuit starts the turn the write owes and the member takes it from \
         the notice"
    );
    fixture.finish().await;
}

/// The same continuation handed over a second time while its turn runs is
/// one input: the second handover is answered with the admission of the
/// first, and the member takes one turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_attention_continuation_handed_over_twice_is_one_turn() {
    let host_workgraph = attention_rows_host_workgraph();
    let fixture =
        WakeFixture::with_workgraph("wake-attention-twice", host_workgraph.clone(), None).await;
    let member = fixture.spawn("attention-twice").await;
    let projection = bound_goal_projection(&fixture, &host_workgraph, &member).await;
    let started_before = fixture.client.started_count();

    fixture.client.block();
    let first = hand_over(&fixture, &member, &projection)
        .await
        .expect("the member's session admits the continuation");
    fixture.client.wait_started(started_before + 1).await;
    let second = hand_over(&fixture, &member, &projection)
        .await
        .expect("the second handover is answered");
    let first_admission = first.admission().expect("the first handover's admission");
    let second_admission = second.admission().expect("the second handover's admission");
    assert!(
        !first_admission.deduplicated,
        "the first handover matches no earlier one"
    );
    assert!(
        second_admission.deduplicated,
        "the second handover is matched to the first"
    );
    assert_eq!(
        second_admission.input_id, first_admission.input_id,
        "both are answered with the one input the session admitted"
    );

    fixture.client.release();
    tokio::time::timeout(WAIT, first.wait())
        .await
        .expect("the continuation's turn finishes")
        .expect("the continuation's turn succeeds");
    assert_eq!(
        fixture.client.started_count() - started_before,
        1,
        "the member's model is called once for the two handovers"
    );
    assert_eq!(fixture.client.requests_mentioning(ATTENTION_NOTICE), 1);
    fixture.finish().await;
}

/// A continuation for a released member whose wake is refused is answered
/// with the wake's typed refusal, and nothing was handed over: the member
/// stays dormant, its model is not called, and the same continuation handed
/// over again once the host prepares the member's build is admitted as a
/// first handover and runs once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_attention_continuation_whose_wake_is_refused_is_answered_with_the_refusal() {
    let host_workgraph = attention_rows_host_workgraph();
    let fixture = WakeFixture::with_workgraph(
        "wake-attention-refused",
        host_workgraph.clone(),
        Some((PREPARATION_RETRY, PREPARATION_RETRY)),
    )
    .await;
    let member = fixture.spawn("attention-refused").await;
    let projection = bound_goal_projection(&fixture, &host_workgraph, &member).await;
    fixture.release(&member).await;
    let started_before = fixture.client.started_count();

    fixture.preparer.answer_with(PreparerAnswer::Retryable);
    let refused = hand_over(&fixture, &member, &projection).await.map(|_| ());
    assert!(
        refused_for_build_preparation_retry(&refused),
        "the one who handed the continuation over is answered with the wake's refusal: \
         {refused:?}"
    );
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "a refused wake leaves the member dormant"
    );
    assert_eq!(
        fixture.client.started_count(),
        started_before,
        "the member's model is not called for a refused continuation"
    );

    // The host prepares the build now; the retry it asked for ends first.
    fixture
        .wait_host_preparation(
            &member,
            Some(mob_dsl::HostPreparationCause::BuildPreparationRetry),
        )
        .await;
    fixture.preparer.answer_with(PreparerAnswer::Prepared);
    fixture.wait_host_preparation(&member, None).await;
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the refused continuation left nothing that wakes the member later"
    );
    let turn = hand_over(&fixture, &member, &projection)
        .await
        .expect("the member's session admits the continuation");
    assert!(
        !turn
            .admission()
            .expect("the handover's admission")
            .deduplicated,
        "the refused handover left no input: this one is a first handover"
    );
    tokio::time::timeout(WAIT, turn.wait())
        .await
        .expect("the continuation's turn finishes")
        .expect("the continuation's turn succeeds");
    assert_eq!(
        fixture.client.started_count() - started_before,
        1,
        "the member's model is called once"
    );
    fixture.finish().await;
}

/// A continuation for a released member whose wake fails for good is
/// answered with the wake's failure, and nothing was handed over: the
/// member's model is not called.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_attention_continuation_whose_wake_fails_is_answered_with_the_failure() {
    let host_workgraph = attention_rows_host_workgraph();
    let fixture =
        WakeFixture::with_workgraph("wake-attention-failed", host_workgraph.clone(), None).await;
    let member = fixture.spawn("attention-failed").await;
    let projection = bound_goal_projection(&fixture, &host_workgraph, &member).await;
    fixture.release(&member).await;
    let started_before = fixture.client.started_count();

    fixture.preparer.answer_with(PreparerAnswer::Final);
    let failed = hand_over(&fixture, &member, &projection).await.map(|_| ());
    assert!(
        matches!(failed, Err(MobError::MemberRestoreFailed { ref member_id, .. }) if member_id == &member),
        "the one who handed the continuation over is answered with the wake's failure: \
         {failed:?}"
    );
    assert_eq!(
        fixture.client.started_count(),
        started_before,
        "the member's model is not called for a continuation whose wake failed"
    );
    fixture.finish().await;
}

/// With pursuit attached, a write to the item of a released member's
/// pursued binding wakes that member exactly once and it takes one turn
/// that starts from the continuation's notice. A released member whose
/// binding the host does not state is not woken by a write to its item.
/// The write is the goal's own creation: a goal the host binds to a member
/// owes that member its first turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_wakes_a_released_member_whose_binding_is_pursued_and_no_other() {
    let not_pursued = Arc::new(Mutex::new(std::collections::HashSet::<String>::new()));
    let excluded = Arc::clone(&not_pursued);
    let (pursuit, _host_directories) =
        opted_in_pursuit(Arc::new(move |binding: &meerkat::WorkAttentionBinding| {
            !excluded
                .lock()
                .expect("not pursued")
                .contains(&binding.target.target_key())
        }))
        .await;
    let fixture =
        WakeFixture::with_workgraph("wake-pursuit", pursuit.workgraph_service().clone(), None)
            .await;
    pursuit.attach(&fixture.handle).expect("attach the pursuit");
    let stated = fixture.spawn("pursuit-stated").await;
    let unstated = fixture.spawn("pursuit-unstated").await;
    not_pursued.lock().expect("not pursued").insert(
        crate::lower_agent_identity_attention_target(fixture.handle.mob_id(), &unstated)
            .expect("the member's owner target")
            .to_attention_target()
            .target_key(),
    );
    fixture.release(&stated).await;
    fixture.release(&unstated).await;
    let started_before = fixture.client.started_count();

    // The host binds a goal to each: two writes each, told in this order.
    bound_goal_projection(&fixture, pursuit.workgraph_service(), &unstated).await;
    bound_goal_projection(&fixture, pursuit.workgraph_service(), &stated).await;

    fixture
        .wait_residency(&stated, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    fixture.client.wait_started(started_before + 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        fixture.residency(&unstated),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "a member whose binding is not stated is not woken"
    );
    assert_eq!(
        fixture.preparer.prepared_count(),
        1,
        "exactly one member was woken, once"
    );
    assert_eq!(
        fixture.client.started_count() - started_before,
        1,
        "the woken member's model is called once"
    );
    assert_eq!(
        fixture.client.requests_mentioning(ATTENTION_NOTICE),
        1,
        "that call starts from the continuation's notice"
    );
    fixture.finish().await;
}

/// A start the pursuit could not hand over, because the member's wake was
/// refused, is taken back: the wake's refusal is the mob's typed answer
/// that nothing was delivered, the pursuit reports it to the start entry
/// as a refusal, and the entry withdraws the start, so the turn is owed
/// again and its count is spent. The same write told again, once the host
/// prepares the member's build, starts the turn under the next count and
/// wakes the member. Told once more after that, it starts no second turn.
/// The write is the goal's own creation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_whose_wake_was_refused_starts_its_turn_when_it_is_told_again() {
    let (pursuit, _host_directories) =
        opted_in_pursuit(Arc::new(|_binding: &meerkat::WorkAttentionBinding| true)).await;
    let fixture = WakeFixture::with_workgraph(
        "wake-pursuit-refused",
        pursuit.workgraph_service().clone(),
        Some((PREPARATION_RETRY, PREPARATION_RETRY)),
    )
    .await;
    pursuit.attach(&fixture.handle).expect("attach the pursuit");
    let member = fixture.spawn("pursuit-refused").await;
    fixture.release(&member).await;
    let started_before = fixture.client.started_count();

    fixture.preparer.answer_with(PreparerAnswer::Retryable);
    // The goal is made through a copy of the pursuit's service that keeps
    // the notice of its creation, so that the row can tell it again.
    let (retelling, host_writes) =
        super::workgraph_pursuit_rows::Retelling::before(pursuit.workgraph_service());
    let retelling = retelling.expect("the pursuit's service has its observer");
    let projection = bound_goal_projection(&fixture, &host_writes, &member).await;
    fixture
        .wait_host_preparation(
            &member,
            Some(mob_dsl::HostPreparationCause::BuildPreparationRetry),
        )
        .await;
    // The refused start is taken back: the record is not "started", and
    // its one start stays counted.
    let record = || async {
        let read = crate::mob_scoped_workgraph_service(
            pursuit.workgraph_service(),
            fixture.handle.mob_id(),
        )
        .expect("mob realm")
        .expect("the mob's WorkGraph service")
        .goal_attention_status(meerkat::GoalStatusRequest {
            binding_id: projection.binding_id.clone(),
            realm_id: None,
            namespace: None,
        })
        .await
        .expect("the goal status read")
        .attention_weighing;
        match read {
            Some(meerkat::AttentionWeighingView::Row { record, starts, .. }) => (record, starts),
            other => panic!("expected the binding's row, got {other:?}"),
        }
    };
    tokio::time::timeout(WAIT, async {
        while record().await.0 == meerkat::AttentionWeighingRecordValue::Started {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the refused start is taken back");
    // Each notice of the goal's creation (told twice) is weighed while the
    // wake is refused, and each one that finds the turn owed spends a
    // start that is taken back: at least one.
    let refused_starts = record().await.1;
    assert!(
        refused_starts >= 1,
        "the start that was taken back stays counted: {refused_starts}"
    );
    fixture.preparer.answer_with(PreparerAnswer::Prepared);
    fixture.wait_host_preparation(&member, None).await;
    assert_eq!(
        fixture.residency(&member),
        Some(mob_dsl::MemberMaterializationPhase::Dormant),
        "the refused continuation left nothing that wakes the member later"
    );
    assert_eq!(
        fixture.client.started_count(),
        started_before,
        "the member's model is not called for a continuation whose wake was refused"
    );

    // Told again by a copy of the notice of the goal's own creation: a
    // row cannot make a notice.
    let told_again = || retelling.tell_again_of(&projection.work_ref.item_id);
    told_again();
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Live))
        .await;
    fixture.client.wait_started(started_before + 1).await;
    told_again();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        fixture.client.started_count() - started_before,
        1,
        "the refused start was taken back, so the write told again starts the turn; told \
         once more, it starts no second one"
    );
    assert_eq!(fixture.client.requests_mentioning(ATTENTION_NOTICE), 1);
    let starts = record().await.1;
    assert!(
        starts > refused_starts,
        "the turn that ran is a start of its own, after the ones that were taken back: \
         {starts} after {refused_starts}"
    );
    fixture.finish().await;
}

/// The host revises the item of `projection`, in the realm of the fixture's
/// mob.
async fn revise_bound_item(
    host_workgraph: &meerkat::WorkGraphService,
    fixture: &WakeFixture,
    projection: &meerkat::AttentionContextProjection,
    text: &str,
) {
    let mob_workgraph =
        crate::mob_scoped_workgraph_service(host_workgraph, fixture.handle.mob_id())
            .expect("mob realm")
            .expect("the mob's WorkGraph service");
    let item = mob_workgraph
        .get(None, None, projection.work_ref.item_id.clone())
        .await
        .expect("read the item");
    let revision: meerkat::UpdateWorkItemRequest = serde_json::from_value(serde_json::json!({
        "id": item.id,
        "expected_revision": item.revision,
        "description": text,
    }))
    .expect("an item revision");
    mob_workgraph
        .update(revision)
        .await
        .expect("the host revises the item");
}

/// What the member of a pursued binding does with a peer's message and a
/// write that both arrive while its turn runs. The peer's message waits in
/// the member's session. The write finds the running turn in its way: the
/// ledger records no second start while one is outstanding, and the
/// pursuit asks the start entry once more when that turn ends, which hands
/// over one continuation for the item as revised.
///
/// Whether the session takes up the peer's message together with that
/// continuation or before it is not fixed: the continuation is handed over
/// once the held turn's end is told, which can come before or after the
/// session starts its next run. The row asserts what holds either way: the
/// peer's message reaches the member's transcript once, the revision
/// reaches the model in a turn that starts from the notice, and the member
/// takes one or two turns after the held one, never more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_and_a_write_that_arrive_during_a_turn_are_both_taken_up_once() {
    let (pursuit, _host_directories) =
        opted_in_pursuit(Arc::new(|_binding: &meerkat::WorkAttentionBinding| true)).await;
    let fixture = WakeFixture::with_workgraph(
        "wake-pursuit-beside-peer",
        pursuit.workgraph_service().clone(),
        None,
    )
    .await;
    pursuit.attach(&fixture.handle).expect("attach the pursuit");
    let sender = fixture.spawn("pursuit-peer-sender").await;
    let recipient = fixture.spawn("pursuit-peer-recipient").await;
    fixture.wire(&sender, &recipient).await;
    let started_before = fixture.client.started_count();

    // The recipient's first turn, for its goal's creation, is held open.
    fixture.client.block();
    let projection = bound_goal_projection(&fixture, pursuit.workgraph_service(), &recipient).await;
    fixture.client.wait_started(started_before + 1).await;

    // A peer's message and a revision arrive while it runs.
    let body = token("pursuit-beside-peer");
    let revision = token("pursuit-beside-peer-revision");
    fixture
        .raw_peer_send(&sender, &recipient, &body)
        .await
        .expect("the peer's message is accepted");
    revise_bound_item(
        pursuit.workgraph_service(),
        &fixture,
        &projection,
        &revision,
    )
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        fixture.client.requests_mentioning(&revision),
        0,
        "no continuation is handed over for the revision while the held turn's start is \
         outstanding"
    );

    fixture.client.release();
    let delivered = fixture.delivered_count(&recipient, &body).await;
    tokio::time::timeout(WAIT, async {
        while fixture.client.requests_mentioning(&revision) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the revision reaches the model in a turn of its own start");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let calls_after_the_held_turn = fixture.client.started_count() - started_before - 1;
    let calls_holding_the_revision_and_the_notice = fixture
        .client
        .requests_mentioning_all(&[&revision, ATTENTION_NOTICE]);
    assert_eq!(
        delivered, 1,
        "the peer's message reaches the member's transcript once"
    );
    assert!(
        calls_holding_the_revision_and_the_notice >= 1,
        "the revision reaches the model in a turn that starts from the notice"
    );
    assert!(
        (1..=2).contains(&calls_after_the_held_turn),
        "after the held turn the member takes one turn for both or one for each, never \
         more: {calls_after_the_held_turn}"
    );
    fixture.finish().await;
}

/// What the member of a pursued binding does with a peer's message that
/// arrives beside TWO revisions of its item while its turn runs. Neither
/// revision is handed over while the running turn's start is outstanding;
/// when the turn ends the pursuit asks the start entry once, and the one
/// continuation it hands over is for the item as last revised. The earlier
/// revision's text never reaches the model by itself: every model call
/// that holds it also holds the later one.
///
/// As in the row before, whether the session takes up the peer's message
/// together with that continuation or before it is not fixed. The row
/// asserts what holds either way: the peer's message reaches the member's
/// transcript once, the later revision reaches the model in a turn that
/// starts from the notice, no call holds the earlier revision without the
/// later one, and the member takes one or two turns after the held one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_message_beside_two_writes_during_a_turn_meets_one_continuation_for_the_later() {
    let (pursuit, _host_directories) =
        opted_in_pursuit(Arc::new(|_binding: &meerkat::WorkAttentionBinding| true)).await;
    let fixture = WakeFixture::with_workgraph(
        "wake-pursuit-peer-two",
        pursuit.workgraph_service().clone(),
        None,
    )
    .await;
    pursuit.attach(&fixture.handle).expect("attach the pursuit");
    let sender = fixture.spawn("pursuit-two-sender").await;
    let recipient = fixture.spawn("pursuit-two-recipient").await;
    fixture.wire(&sender, &recipient).await;
    let started_before = fixture.client.started_count();

    // The recipient's first turn, for its goal's creation, is held open.
    fixture.client.block();
    let projection = bound_goal_projection(&fixture, pursuit.workgraph_service(), &recipient).await;
    fixture.client.wait_started(started_before + 1).await;

    let body = token("pursuit-peer-two");
    let earlier = token("pursuit-peer-two-earlier-revision");
    let later = token("pursuit-peer-two-later-revision");
    fixture
        .raw_peer_send(&sender, &recipient, &body)
        .await
        .expect("the peer's message is accepted");
    revise_bound_item(pursuit.workgraph_service(), &fixture, &projection, &earlier).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    revise_bound_item(pursuit.workgraph_service(), &fixture, &projection, &later).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    fixture.client.release();
    let delivered = fixture.delivered_count(&recipient, &body).await;
    tokio::time::timeout(WAIT, async {
        while fixture.client.requests_mentioning(&later) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the later revision reaches the model");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let calls_after_the_held_turn = fixture.client.started_count() - started_before - 1;
    let calls_holding_the_later_revision_and_the_notice = fixture
        .client
        .requests_mentioning_all(&[&later, ATTENTION_NOTICE]);
    let calls_holding_the_earlier_revision = fixture.client.requests_mentioning(&earlier);
    let calls_holding_both_revisions = fixture.client.requests_mentioning_all(&[&earlier, &later]);
    assert_eq!(
        delivered, 1,
        "the peer's message reaches the member's transcript once"
    );
    assert!(
        calls_holding_the_later_revision_and_the_notice >= 1,
        "the later revision reaches the model in a turn that starts from the notice"
    );
    assert_eq!(
        calls_holding_the_earlier_revision, calls_holding_both_revisions,
        "no continuation is made for the earlier revision: it reaches the model only beside \
         the later one"
    );
    assert!(
        (1..=2).contains(&calls_after_the_held_turn),
        "after the held turn the member takes one turn for both or one for each, never \
         more: {calls_after_the_held_turn}"
    );
    fixture.finish().await;
}
