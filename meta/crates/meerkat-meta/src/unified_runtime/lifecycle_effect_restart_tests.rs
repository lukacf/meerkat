//! The side effects of an identity's lifecycle steps across a kill: the
//! distillation of the session a reset retires, the host's retirement hook,
//! the customizer's `after_create` and the exit interview a roster owes the
//! identities it no longer lists.
//!
//! Each effect follows a lifecycle step Core journals (a rotation, a seat, a
//! retirement). A process killed between the step and its effect still owes
//! the effect: the next start over the same state delivers it, once, and
//! repeats none that the killed process completed, nor one for an
//! incarnation that ended since. An effect that never answers, or whose
//! write always fails, is reported and delays the effects after it by at most
//! its bound.
//!
//! A kill is a child process of this test binary: the test's own body,
//! selected by [`CHILD_STATE_ENV`], boots over a state directory, takes the
//! step, and ends the process from inside the effect under test, with no
//! shutdown. The parent then boots over the same directory and checks what
//! its start delivered.
//!
//! Which effect a step owes is read from the facts Core journals of it,
//! never from where they sit in the journal: the rows below the kills take
//! steps whose journal events neighbour each other while the projection is
//! held, and read what Core's journal says of them through the session
//! bridge.

#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meerkat_core::types::SessionId;

use crate::identity_first::runtime::RetiredMemberObserver;
use crate::identity_first::{
    AgentAddressability, AgentBuildContext, AgentBuildDraft, AgentCustomizer, AgentIdentity,
    AgentMemoryConfig, AgentMemoryRuntimeInjector, AgentRuntimeServices, ContinuityStore,
    CustomizerError, DurabilityPolicy, DurableAgentSpec, FirstBootManifest, FirstBootRow,
    IdentityFirstRuntimeContext, IdentityRuntime, IdentityRuntimeConfig, LocalContinuityStore,
    LocalLeaseProvider, MemberLifecycleFact, MemberLifecycleFactRecord, MobSessionBridge,
    MutableRosterProvider, RetiredIdentityMember, RosterProvider,
};
use crate::memory::StewardStore;
use crate::memory::distiller::{
    CompactionDiscardSource, DiscardEntry, DistillerClientHandle, DistillerConfig, DistillerEngine,
    DistillerError, DistillerProfile, TranscriptSlice, TranscriptSource,
};
use crate::memory::steward::{
    StewardClientHandle, StewardConfig, StewardEngine, StewardError, StewardProfile,
};
use crate::mob_handle_runtime::SessionCreatedContext;
use crate::unified_runtime::ErrorHook;
use crate::unified_runtime::types::ErrorEvent;
use crate::{
    ChildMobStorage, DiscoverySpec, MetaConfig, MobBootstrapOptions, MobBootstrapSpec,
    PersistentMetadataStore, RuntimeOptions, SqliteAgentMemoryStore, SqliteMetadataStore,
    UnifiedRuntime,
};

/// Set in a child process of this binary: the state directory its test's
/// child body boots over.
const CHILD_STATE_ENV: &str = "META_LIFECYCLE_EFFECT_CHILD_STATE";

/// How long a child may run before the parent kills it: the child ends
/// itself from inside the effect under test, so one still running after this
/// never reached the effect.
const CHILD_DEADLINE: Duration = Duration::from_mins(3);

/// How long the parent waits for an effect its start owes.
const EFFECT_DEADLINE: Duration = Duration::from_mins(1);

/// How long the parent waits, after an awaited effect, for one that must not
/// come: long enough for a repeated effect of the same start to show.
const SETTLE: Duration = Duration::from_millis(500);

/// The agent memory realm of the fixture's distiller and steward.
const REALM: &str = "default";

const ALPHA: &str = "alpha-1";
const BETA: &str = "beta-1";
const GAMMA: &str = "gamma-1";

/// The bounds of each lifecycle side effect in the rows that wait for one:
/// an attempt that has not answered within this deadline failed.
const SHORT_DEADLINE: Duration = Duration::from_millis(200);

/// How many attempts of one side effect those rows allow.
const SHORT_ATTEMPTS: u32 = 2;

fn mob_toml(mob_id: &str) -> String {
    format!(
        "[mob]\nid = \"{mob_id}\"\n\n[profiles.lead]\nmodel = \"gpt-5.5\"\n\
         external_addressable = true\nruntime_mode = \"turn_driven\"\n\n\
         [profiles.lead.tools]\ncomms = true\n"
    )
}

fn member(name: &str) -> DurableAgentSpec {
    DurableAgentSpec {
        identity: AgentIdentity::parse(name).expect("identity"),
        profile: meerkat_mob::ProfileName::from("lead"),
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
    }
}

/// End this process at once, with no shutdown: the kill of the rows below.
fn exit_now<T>() -> T {
    std::process::exit(0)
}

/// The state directory of this process's child body, when it is a child.
fn child_state() -> Option<PathBuf> {
    std::env::var_os(CHILD_STATE_ENV).map(PathBuf::from)
}

/// `name`, a test of this module, as the harness filters it in this binary.
fn test_path(name: &str) -> String {
    let module = module_path!()
        .split_once("::")
        .map_or("", |(_crate_name, module)| module);
    format!("{module}::{name}")
}

/// Run `name`'s child body over `state` in a child process of this binary
/// and wait for it to end: it ends itself from inside the effect under test.
async fn run_child(name: &str, state: &Path) {
    let binary = std::env::current_exe().expect("locate the test binary");
    let status = tokio::time::timeout(
        CHILD_DEADLINE,
        tokio::process::Command::new(binary)
            .args([
                test_path(name).as_str(),
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_STATE_ENV, state)
            .kill_on_drop(true)
            .status(),
    )
    .await
    .unwrap_or_else(|_| panic!("the child of {name} never reached the effect under test"))
    .expect("run the child process");
    assert!(status.success(), "the child of {name} failed: {status}");
}

/// What a boot installs on its identity runtime before the roster pass.
#[derive(Default)]
struct Wiring {
    observer: Option<RetiredMemberObserver>,
    customizer: Option<Arc<dyn AgentCustomizer>>,
    memory: Option<AgentMemoryRuntimeInjector>,
    /// Read the first-boot manifest from the boot's state root.
    first_boot_rows: bool,
    error_hook: Option<ErrorHook>,
    /// Bound each lifecycle side effect: a deadline per attempt, and the
    /// attempts allowed.
    effect_limits: Option<(Duration, u32)>,
}

/// One boot over a state directory: a persistent mob, sessions and metadata,
/// with its identity runtime installed and its roster bootstrapped.
struct Boot {
    runtime: UnifiedRuntime,
    identities: Arc<IdentityRuntime>,
    context: Arc<IdentityFirstRuntimeContext>,
    roster: Arc<MutableRosterProvider>,
}

impl Boot {
    async fn session_of(&self, identity: &AgentIdentity) -> SessionId {
        self.identities
            .status(identity)
            .await
            .expect("the identity's status")
            .session_id
            .expect("the identity is bound to a session")
    }

    async fn generation_of(&self, identity: &AgentIdentity) -> u64 {
        self.identities
            .status(identity)
            .await
            .expect("the identity's status")
            .generation
            .expect("the identity has a generation")
            .get()
    }
}

/// Boot over `state`: the mob's journal in `mob.sqlite3`, its sessions and
/// the identity continuity under `state/state`, Meta's metadata (the
/// identity records) in `meta.sqlite3`. The identity runtime is composed as
/// the gateways compose it, with `wiring` installed before the roster pass,
/// and the customizer handed to the identity context, as a host does.
async fn boot(state: &Path, mob_id: &str, roster: Vec<DurableAgentSpec>, wiring: Wiring) -> Boot {
    let state_root = state.join("state");
    std::fs::create_dir_all(&state_root).expect("state root");
    let definition =
        meerkat_mob::MobDefinition::from_toml(&mob_toml(mob_id)).expect("mob definition");
    let (storage, provenance) =
        crate::mob_composition_manifest::persistent_mob_storage(state.join("mob.sqlite3"))
            .expect("open persistent mob storage");
    let spec =
        MobBootstrapSpec::persistent(definition, storage, provenance, state_root.clone(), 16)
            .await
            .expect("compose persistent Meta stores")
            .with_child_mob_storage(ChildMobStorage::ProcessBound)
            .with_options(MobBootstrapOptions {
                allow_ephemeral_sessions: true,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
            });
    let metadata: Arc<dyn PersistentMetadataStore> = Arc::new(
        SqliteMetadataStore::open(state.join("meta.sqlite3")).expect("open the metadata store"),
    );
    let mut runtime = UnifiedRuntime::bootstrap_with_options(
        spec,
        MetaConfig {
            modules: Vec::new(),
            discovery: DiscoverySpec {
                namespace: mob_id.to_string(),
                modules: Vec::new(),
            },
            pre_spawn: Vec::new(),
        },
        Vec::new(),
        Duration::from_secs(2),
        RuntimeOptions::default(),
        metadata,
    )
    .await
    .expect("bootstrap the unified runtime");
    let continuity = Arc::new(
        LocalContinuityStore::open(
            state_root.join(crate::storage_layout::CANONICAL_CONTINUITY_DB_FILE_NAME),
        )
        .expect("open the identity continuity store"),
    );
    let identities = Arc::new(
        IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: continuity as Arc<dyn ContinuityStore>,
            lease_provider: Arc::new(LocalLeaseProvider::new()),
            runtime_instance_id: format!("{mob_id}-instance"),
            has_runtime_store: true,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(Arc::new(
                MobSessionBridge::with_session_service(
                    crate::gateway_wiring::identity_mob_handle(&runtime),
                    runtime
                        .mob_runtime()
                        .session_service()
                        .cloned()
                        .expect("the persistent runtime has a session service"),
                )
                .with_controller_pin_source(
                    runtime
                        .mob_runtime()
                        .controller_pin_source()
                        .expect("the persistent runtime records its session owner"),
                ),
            )),
            default_timeout: None,
        })
        .with_runtime_services(AgentRuntimeServices::new(
            crate::gateway_wiring::identity_mob_handle(&runtime),
        )),
    );
    // As the builder composes it: the identity records live in the
    // composition's metadata store.
    identities.set_identity_records(
        Arc::clone(runtime.persistent_metadata()),
        runtime.mob_handle().mob_id().as_str().to_string(),
    );
    if let Some(observer) = wiring.observer {
        identities.set_retired_member_observer(Some(observer));
    }
    if let Some(memory) = wiring.memory {
        identities.set_agent_memory(Some(memory)).await;
    }
    if wiring.first_boot_rows {
        identities.set_first_boot_state_dir(Some(state_root));
    }
    if let Some(hook) = wiring.error_hook {
        identities.set_error_hook(Some(hook));
    }
    if let Some((deadline, attempts)) = wiring.effect_limits {
        identities.set_lifecycle_effect_limits(deadline, attempts);
    }
    let roster_provider = Arc::new(MutableRosterProvider::new(roster.clone()));
    let context = Arc::new(IdentityFirstRuntimeContext::new(
        Arc::clone(&identities),
        Arc::clone(&roster_provider) as Arc<dyn RosterProvider>,
        None,
        wiring.customizer,
        Some(runtime.mob_handle().definition().clone()),
    ));
    runtime
        .install_and_bootstrap_identity_first_context(Arc::clone(&context), &roster)
        .await
        .expect("bootstrap the identity roster");
    Boot {
        runtime,
        identities,
        context,
        roster: roster_provider,
    }
}

/// A model client handle for the distiller and the steward of the fixture.
/// Neither ever needs an answer here: the rows observe the transcript read
/// and the exit-interview queue, not a model's output.
struct TestClientHandle;

#[async_trait::async_trait]
impl DistillerClientHandle for TestClientHandle {
    async fn client(&self) -> Result<Arc<dyn meerkat_client::LlmClient>, DistillerError> {
        Ok(Arc::new(meerkat_client::TestClient::default()))
    }

    fn invalidate(&self) {}
}

#[async_trait::async_trait]
impl StewardClientHandle for TestClientHandle {
    async fn client(&self) -> Result<Arc<dyn meerkat_client::LlmClient>, StewardError> {
        Ok(Arc::new(meerkat_client::TestClient::default()))
    }

    fn invalidate(&self) {}
}

/// A transcript source that ends the process when a session is read: the
/// kill lands inside the distillation.
struct ExitOnRead;

#[async_trait::async_trait]
impl TranscriptSource for ExitOnRead {
    async fn read(
        &self,
        _session_key: &str,
        _from_index: u64,
    ) -> Result<Option<TranscriptSlice>, DistillerError> {
        exit_now()
    }
}

/// A transcript source that records each session it is asked for and
/// answers that the store holds no such session, so no model is called.
#[derive(Default)]
struct RecordingTranscripts {
    reads: Mutex<Vec<String>>,
}

impl RecordingTranscripts {
    fn reads_of(&self, session: &SessionId) -> usize {
        let session = session.to_string();
        self.reads
            .lock()
            .unwrap()
            .iter()
            .filter(|read| **read == session)
            .count()
    }
}

#[async_trait::async_trait]
impl TranscriptSource for RecordingTranscripts {
    async fn read(
        &self,
        session_key: &str,
        _from_index: u64,
    ) -> Result<Option<TranscriptSlice>, DistillerError> {
        self.reads.lock().unwrap().push(session_key.to_string());
        Ok(None)
    }
}

/// A compaction discard source that ends the process when a session's
/// discards are read or its scope is dropped: the kill lands inside the
/// retirement's side effects.
struct ExitOnDiscards;

#[async_trait::async_trait]
impl CompactionDiscardSource for ExitOnDiscards {
    async fn read_discards(
        &self,
        _session_key: &str,
        _limit: usize,
    ) -> Result<Vec<DiscardEntry>, DistillerError> {
        exit_now()
    }

    async fn drop_scope(&self, _session_key: &str) -> Result<usize, DistillerError> {
        exit_now()
    }
}

/// A transcript source and a compaction discard source that record, in one
/// order, each read of a session's transcript (`transcript <session>`) and
/// of its compaction discards (`discards <session>`), and each drop of its
/// scope (`drop <session>`). They hold no such session and no discards, so
/// no model is called.
#[derive(Default)]
struct OrderedReads {
    order: Mutex<Vec<String>>,
}

impl OrderedReads {
    fn note(&self, what: &str, session_key: &str) {
        self.order
            .lock()
            .unwrap()
            .push(format!("{what} {session_key}"));
    }

    /// What was read or dropped of `session`, in order.
    fn of(&self, session: &SessionId) -> Vec<String> {
        let session = session.to_string();
        self.order
            .lock()
            .unwrap()
            .iter()
            .filter(|read| read.ends_with(&format!(" {session}")))
            .cloned()
            .collect()
    }
}

#[async_trait::async_trait]
impl TranscriptSource for OrderedReads {
    async fn read(
        &self,
        session_key: &str,
        _from_index: u64,
    ) -> Result<Option<TranscriptSlice>, DistillerError> {
        self.note("transcript", session_key);
        Ok(None)
    }
}

#[async_trait::async_trait]
impl CompactionDiscardSource for OrderedReads {
    async fn read_discards(
        &self,
        session_key: &str,
        _limit: usize,
    ) -> Result<Vec<DiscardEntry>, DistillerError> {
        self.note("discards", session_key);
        Ok(Vec::new())
    }

    async fn drop_scope(&self, session_key: &str) -> Result<usize, DistillerError> {
        self.note("drop", session_key);
        Ok(0)
    }
}

/// Agent memory over the store in `dir`, with a distiller that reads
/// sessions through `transcripts` and a steward that keeps the exit-interview
/// queue in the same store, and that store.
fn memory_over(
    dir: &Path,
    transcripts: Arc<dyn TranscriptSource>,
) -> (AgentMemoryRuntimeInjector, Arc<SqliteAgentMemoryStore>) {
    memory_with_discards(dir, transcripts, None)
}

/// [`memory_over`], with a distiller that reads sessions' compaction
/// discards, and drops their scopes, through `discards`.
fn memory_with_discards(
    dir: &Path,
    transcripts: Arc<dyn TranscriptSource>,
    discards: Option<Arc<dyn CompactionDiscardSource>>,
) -> (AgentMemoryRuntimeInjector, Arc<SqliteAgentMemoryStore>) {
    std::fs::create_dir_all(dir).expect("memory dir");
    let store = Arc::new(SqliteAgentMemoryStore::open(dir).expect("open the memory store"));
    let distiller = Arc::new(DistillerEngine::new(
        DistillerProfile::embedded_default(),
        DistillerConfig {
            enabled: true,
            ..DistillerConfig::default()
        },
        Arc::new(TestClientHandle),
        store.clone(),
        store.clone(),
        Arc::clone(&transcripts),
        discards,
        None,
        REALM,
    ));
    let steward = Arc::new(StewardEngine::new(
        StewardProfile::embedded_default(),
        StewardConfig {
            enabled: true,
            ..StewardConfig::default()
        },
        Arc::new(TestClientHandle),
        store.clone(),
        transcripts,
        REALM,
    ));
    let injector = AgentMemoryRuntimeInjector::new(store.clone(), AgentMemoryConfig::default())
        .with_distiller(distiller)
        .with_steward(steward);
    (injector, store)
}

/// [`memory_over`]'s agent memory alone.
fn memory_injector(
    dir: &Path,
    transcripts: Arc<dyn TranscriptSource>,
) -> AgentMemoryRuntimeInjector {
    memory_over(dir, transcripts).0
}

/// The exit interviews `store` holds pending for `identity`, each with its
/// cause.
async fn pending_harvests_of(
    store: &SqliteAgentMemoryStore,
    identity: &AgentIdentity,
) -> Vec<String> {
    store
        .pending_harvests(REALM, 64)
        .await
        .expect("read the exit-interview queue")
        .into_iter()
        .filter(|harvest| harvest.identity == identity.as_str())
        .map(|harvest| harvest.cause)
        .collect()
}

/// The `retired_at_ms` of each exit interview `store` holds pending for
/// `identity`: the key of its harvest, which the Console shows as the
/// retirement's time.
async fn pending_harvest_times_of(
    store: &SqliteAgentMemoryStore,
    identity: &AgentIdentity,
) -> Vec<u64> {
    store
        .pending_harvests(REALM, 64)
        .await
        .expect("read the exit-interview queue")
        .into_iter()
        .filter(|harvest| harvest.identity == identity.as_str())
        .map(|harvest| harvest.retired_at_ms)
        .collect()
}

/// The wall-clock time, in Unix milliseconds.
fn wall_clock_ms() -> u64 {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock reads after the Unix epoch");
    u64::try_from(elapsed.as_millis()).expect("milliseconds fit a u64")
}

/// A customizer that changes no build and records each `after_create`.
#[derive(Default)]
struct RecordingCustomizer {
    told: Mutex<Vec<(AgentIdentity, SessionId)>>,
}

impl RecordingCustomizer {
    fn told(&self) -> Vec<(AgentIdentity, SessionId)> {
        self.told.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl AgentCustomizer for RecordingCustomizer {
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
        identity: &AgentIdentity,
        session_id: &SessionId,
        _context: &SessionCreatedContext,
    ) -> Result<(), CustomizerError> {
        self.told
            .lock()
            .unwrap()
            .push((identity.clone(), session_id.clone()));
        Ok(())
    }
}

/// A customizer whose `after_create` ends the process: the kill lands inside
/// the notice.
struct ExitingAfterCreate;

#[async_trait::async_trait]
impl AgentCustomizer for ExitingAfterCreate {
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
        _session_id: &SessionId,
        _context: &SessionCreatedContext,
    ) -> Result<(), CustomizerError> {
        exit_now()
    }
}

/// The host's retirement hook, recording each incarnation it hears of.
fn recording_observer(seen: &Arc<Mutex<Vec<RetiredIdentityMember>>>) -> RetiredMemberObserver {
    let seen = Arc::clone(seen);
    Arc::new(move |retired| {
        seen.lock().unwrap().push(retired);
        Box::pin(async { Ok(()) })
    })
}

/// The host's retirement hook, ending the process when it is called: the
/// kill lands inside the hook.
fn exiting_observer() -> RetiredMemberObserver {
    Arc::new(move |_retired| Box::pin(async { exit_now::<Result<(), String>>() }))
}

/// The host's retirement hook, recording each incarnation it hears of, that
/// never answers for an incarnation of `stuck`.
fn hook_stuck_on(
    stuck: &AgentIdentity,
    seen: &Arc<Mutex<Vec<RetiredIdentityMember>>>,
) -> RetiredMemberObserver {
    let stuck = stuck.clone();
    let seen = Arc::clone(seen);
    Arc::new(move |retired| {
        let never = retired.identity == stuck;
        seen.lock().unwrap().push(retired);
        Box::pin(async move {
            if never {
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    })
}

/// The host's retirement hook, recording each incarnation it hears of, that
/// answers for an incarnation of `held` only once `gate` has a permit: the
/// projection that calls it waits inside it until then.
fn hook_held_on(
    held: &AgentIdentity,
    seen: &Arc<Mutex<Vec<RetiredIdentityMember>>>,
    gate: &Arc<tokio::sync::Semaphore>,
) -> RetiredMemberObserver {
    let held = held.clone();
    let seen = Arc::clone(seen);
    let gate = Arc::clone(gate);
    Arc::new(move |retired| {
        let holds = retired.identity == held;
        seen.lock().unwrap().push(retired);
        let gate = Arc::clone(&gate);
        Box::pin(async move {
            if holds {
                let _ = gate.acquire().await;
            }
            Ok(())
        })
    })
}

/// Hold `boot`'s lifecycle projection inside `held`'s retirement hook
/// ([`hook_held_on`]): the roster stops listing `held`, Core retires its
/// member, and the projection waits in the hook it calls for that
/// retirement until the hook's gate opens. A step journaled meanwhile is
/// read only after that, with every other step journaled by then.
async fn hold_the_projection(
    boot: &Boot,
    held: &DurableAgentSpec,
    seen: &Mutex<Vec<RetiredIdentityMember>>,
) {
    assert!(boot.roster.remove(&held.identity));
    let _ = boot.context.refresh_desired_topology_tracked().await;
    eventually("the projection held in the retirement hook", || {
        (!hook_calls_of(seen, &held.identity).is_empty()).then_some(())
    })
    .await;
}

/// The Core member id of `identity`'s member.
fn member_id(identity: &AgentIdentity) -> meerkat_mob::AgentIdentity {
    crate::member_comms_id::roster_member_id_for_identity(identity.as_str())
}

/// The facts Core's member lifecycle journal holds of `identity`'s member,
/// each at its cursor, as `boot`'s session bridge reads them.
async fn member_records(boot: &Boot, identity: &AgentIdentity) -> Vec<MemberLifecycleFactRecord> {
    records_of_member(boot, &member_id(identity)).await
}

/// The facts Core's member lifecycle journal holds of `member`, each at its
/// cursor, as `boot`'s session bridge reads them.
async fn records_of_member(
    boot: &Boot,
    member: &meerkat_mob::AgentIdentity,
) -> Vec<MemberLifecycleFactRecord> {
    let bridge = boot
        .identities
        .bridge()
        .expect("the runtime has a session bridge");
    let member = member.clone();
    let mut records = Vec::new();
    let mut after = 0;
    loop {
        let page = bridge
            .member_lifecycle_journal_page(after, 256)
            .await
            .expect("Core's member lifecycle journal reads");
        if page.next <= after {
            return records;
        }
        after = page.next;
        records.extend(
            page.records
                .into_iter()
                .filter(|record| record.fact.member() == Some(&member)),
        );
    }
}

/// The incarnations of `identity` the hook heard of, each with its cause.
fn hook_calls_of(
    seen: &Mutex<Vec<RetiredIdentityMember>>,
    identity: &AgentIdentity,
) -> Vec<String> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|retired| retired.identity == *identity)
        .map(|retired| retired.cause.as_str().to_string())
        .collect()
}

/// An error hook that keeps every event it is handed.
fn keeping_error_hook(events: &Arc<Mutex<Vec<ErrorEvent>>>) -> ErrorHook {
    let events = Arc::clone(events);
    Arc::new(move |event| {
        events.lock().unwrap().push(event);
        Box::pin(async {})
    })
}

/// The failed lifecycle side effects of `identity` the error hook was
/// handed, each in its wire form.
fn failed_effects_of(
    events: &Mutex<Vec<ErrorEvent>>,
    identity: &AgentIdentity,
) -> Vec<serde_json::Value> {
    events
        .lock()
        .unwrap()
        .iter()
        .map(|event| serde_json::to_value(event).expect("an error event serializes"))
        .filter(|event| {
            event["category"] == "lifecycle_effect_failed" && event["identity"] == identity.as_str()
        })
        .collect()
}

/// The failed releases of `identity` the error hook was handed (its
/// retirement hook answered an error, or never answered), each in its wire
/// form.
fn failed_releases_of(
    events: &Mutex<Vec<ErrorEvent>>,
    identity: &AgentIdentity,
) -> Vec<serde_json::Value> {
    events
        .lock()
        .unwrap()
        .iter()
        .map(|event| serde_json::to_value(event).expect("an error event serializes"))
        .filter(|event| {
            event["category"] == "retired_member_release_failed"
                && event["identity"] == identity.as_str()
        })
        .collect()
}

/// From now on, every write to the exit-interview queue in `store` fails.
async fn refuse_exit_interviews(store: &SqliteAgentMemoryStore) {
    // A read opens the realm's database, and its tables, first.
    store
        .pending_harvests(REALM, 1)
        .await
        .expect("read the exit-interview queue");
    let conn =
        rusqlite::Connection::open(store.path_for_realm(REALM)).expect("open the memory database");
    conn.execute_batch(
        "CREATE TRIGGER refuse_exit_interviews BEFORE INSERT ON pending_harvests \
         BEGIN SELECT RAISE(ABORT, 'the exit-interview queue refuses every write'); END;",
    )
    .expect("make the exit-interview queue refuse every write");
}

/// Wait until `ready` answers, polling: the parent's start owes the effect.
async fn eventually<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
    let deadline = tokio::time::Instant::now() + EFFECT_DEADLINE;
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what} did not happen within {EFFECT_DEADLINE:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A reset's fresh life commits in Core, and the process is killed while
/// the session the reset retired is being distilled. The next start over the
/// same state distills that session, once.
///
/// RED before lifecycle effects were projected from Core's journal: the
/// distillation was owed in an in-memory ledger, drained only by a graceful
/// shutdown, so a kill lost it and the next start distilled nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_inside_a_reset_s_distillation_distills_the_retired_session_after_the_restart() {
    const NAME: &str =
        "a_kill_inside_a_reset_s_distillation_distills_the_retired_session_after_the_restart";
    const MOB: &str = "lifecycle-effect-reset-distill";
    let alpha = member(ALPHA);
    if let Some(state) = child_state() {
        let boot = boot(
            &state,
            MOB,
            vec![alpha.clone()],
            Wiring {
                memory: Some(memory_injector(&state.join("memory"), Arc::new(ExitOnRead))),
                ..Wiring::default()
            },
        )
        .await;
        let retired = boot.session_of(&alpha.identity).await;
        std::fs::write(state.join("retired-session"), retired.to_string())
            .expect("note the session the reset retires");
        boot.identities
            .reset_tracked(&alpha.identity)
            .await
            .expect("the reset commits its fresh life");
        // The distillation of the retired session ends the process.
        std::future::pending::<()>().await;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;
    let retired = SessionId::parse(
        &std::fs::read_to_string(temp.path().join("retired-session"))
            .expect("the child noted the retired session"),
    )
    .expect("a session id");

    let transcripts = Arc::new(RecordingTranscripts::default());
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            memory: Some(memory_injector(
                &temp.path().join("memory"),
                Arc::clone(&transcripts) as Arc<dyn TranscriptSource>,
            )),
            ..Wiring::default()
        },
    )
    .await;
    eventually("the retired session's distillation", || {
        (transcripts.reads_of(&retired) > 0).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        transcripts.reads_of(&retired),
        1,
        "the retired session is distilled once after the restart"
    );
    assert_ne!(
        boot.session_of(&alpha.identity).await,
        retired,
        "the fresh life runs on a fresh session"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A reset's fresh life commits in Core, and the process is killed right
/// after Core answered, before the retirement's side effects ran (and with
/// them anything the step kept in process of the session's compactions).
/// The next start replays the retirement from Core's journal: it harvests
/// the compactions the retired session's memory holds, then distills the
/// session's transcript, once each per retirement.
///
/// RED before the harvest was planned from the retirement's cause: only a
/// batch the step kept in process was harvested, so the restart harvested
/// nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_after_a_reset_harvests_the_retired_session_before_its_transcript_after_the_restart()
{
    const NAME: &str =
        "a_kill_after_a_reset_harvests_the_retired_session_before_its_transcript_after_the_restart";
    const MOB: &str = "lifecycle-effect-reset-harvest";
    let alpha = member(ALPHA);
    if let Some(state) = child_state() {
        let (memory, _store) = memory_with_discards(
            &state.join("memory"),
            Arc::new(ExitOnRead),
            Some(Arc::new(ExitOnDiscards)),
        );
        let boot = boot(
            &state,
            MOB,
            vec![alpha.clone()],
            Wiring {
                memory: Some(memory),
                ..Wiring::default()
            },
        )
        .await;
        let retired = boot.session_of(&alpha.identity).await;
        std::fs::write(state.join("retired-session"), retired.to_string())
            .expect("note the session the reset retires");
        // The kill lands right after Core answered the reset's rotation.
        boot.identities
            .set_fresh_life_answered_hook(Box::new(move || {
                Box::pin(async move { exit_now::<()>() })
            }));
        let _ = boot.identities.reset_tracked(&alpha.identity).await;
        std::future::pending::<()>().await;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;
    let retired = SessionId::parse(
        &std::fs::read_to_string(temp.path().join("retired-session"))
            .expect("the child noted the retired session"),
    )
    .expect("a session id");

    let reads = Arc::new(OrderedReads::default());
    let (memory, _store) = memory_with_discards(
        &temp.path().join("memory"),
        Arc::clone(&reads) as Arc<dyn TranscriptSource>,
        Some(Arc::clone(&reads) as Arc<dyn CompactionDiscardSource>),
    );
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            memory: Some(memory),
            ..Wiring::default()
        },
    )
    .await;
    let transcript = format!("transcript {retired}");
    eventually("the retired session's distillation", || {
        reads.of(&retired).contains(&transcript).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        reads.of(&retired),
        vec![format!("discards {retired}"), transcript],
        "the replayed retirement harvests the retired session's compactions, then distills its \
         transcript, once each per retirement"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A delete's fresh life commits in Core, and the process is killed right
/// after Core answered, before the retirement's side effects ran. The next
/// start replays the retirement from Core's journal: it harvests the
/// compactions the retired session's memory holds before it drops that
/// session's scope, once each per retirement.
///
/// RED before the harvest was planned from the retirement's cause: only a
/// batch the step kept in process was harvested, so the restart dropped the
/// scope with nothing harvested.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_after_a_delete_harvests_the_retired_session_before_its_scope_drop_after_the_restart()
 {
    const NAME: &str = "a_kill_after_a_delete_harvests_the_retired_session_before_its_scope_drop_after_the_restart";
    const MOB: &str = "lifecycle-effect-delete-harvest";
    let alpha = member(ALPHA);
    if let Some(state) = child_state() {
        let (memory, _store) = memory_with_discards(
            &state.join("memory"),
            Arc::new(RecordingTranscripts::default()),
            Some(Arc::new(ExitOnDiscards)),
        );
        let boot = boot(
            &state,
            MOB,
            vec![alpha.clone()],
            Wiring {
                memory: Some(memory),
                ..Wiring::default()
            },
        )
        .await;
        let retired = boot.session_of(&alpha.identity).await;
        std::fs::write(state.join("retired-session"), retired.to_string())
            .expect("note the session the delete retires");
        // The kill lands right after Core answered the delete's rotation.
        boot.identities
            .set_fresh_life_answered_hook(Box::new(move || {
                Box::pin(async move { exit_now::<()>() })
            }));
        let _ = boot
            .identities
            .delete_identity_tracked(&alpha.identity)
            .await;
        std::future::pending::<()>().await;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;
    let retired = SessionId::parse(
        &std::fs::read_to_string(temp.path().join("retired-session"))
            .expect("the child noted the retired session"),
    )
    .expect("a session id");

    let reads = Arc::new(OrderedReads::default());
    let (memory, _store) = memory_with_discards(
        &temp.path().join("memory"),
        Arc::clone(&reads) as Arc<dyn TranscriptSource>,
        Some(Arc::clone(&reads) as Arc<dyn CompactionDiscardSource>),
    );
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            memory: Some(memory),
            ..Wiring::default()
        },
    )
    .await;
    let drop = format!("drop {retired}");
    eventually("the retired session's scope drop", || {
        reads.of(&retired).contains(&drop).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        reads.of(&retired),
        vec![format!("discards {retired}"), drop],
        "the replayed retirement harvests the retired session's compactions, then drops its \
         scope, once each per retirement"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A first-boot `Fresh` row (the row an offline `identity-reset` writes)
/// gives a live identity its fresh life at the next start, as Core's
/// rotation, and the session that rotation retires is distilled as an
/// online reset's is.
///
/// RED before lifecycle effects were projected from Core's journal: only the
/// online reset verb captured its outgoing session, so a rotation the first
/// boot carried out distilled nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_boot_fresh_row_distills_the_retired_session_like_an_online_reset() {
    const MOB: &str = "lifecycle-effect-fresh-row";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = member(ALPHA);
    let retired = {
        let boot = boot(temp.path(), MOB, vec![alpha.clone()], Wiring::default()).await;
        let session = boot.session_of(&alpha.identity).await;
        let _ = boot.runtime.shutdown().await;
        session
    };
    FirstBootManifest::upsert_row(
        &temp.path().join("state"),
        FirstBootRow::Fresh {
            identity: alpha.identity.clone(),
            retired_session: retired.clone(),
        },
    )
    .expect("write the identity's fresh row");

    let transcripts = Arc::new(RecordingTranscripts::default());
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            memory: Some(memory_injector(
                &temp.path().join("memory"),
                Arc::clone(&transcripts) as Arc<dyn TranscriptSource>,
            )),
            first_boot_rows: true,
            ..Wiring::default()
        },
    )
    .await;
    assert_ne!(
        boot.session_of(&alpha.identity).await,
        retired,
        "the row gave the identity its fresh life"
    );
    eventually("the retired session's distillation", || {
        (transcripts.reads_of(&retired) > 0).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        transcripts.reads_of(&retired),
        1,
        "the retired session is distilled once"
    );
    let _ = boot.runtime.shutdown().await;
}

/// The roster stops listing an identity, Core retires its member, and
/// the process is killed inside the host's retirement hook. The next start
/// hands the retired incarnation to its hook, once, cause `unlisted`; the
/// exit interview the unlisting queued before the hook stays queued once,
/// keyed by the time Core journaled the retirement: a wall-clock time
/// between the roster's change and the restart's read, which the replay
/// reads again; and nothing the killed process completed before the
/// unlisting (the seats' `after_create`) is told again.
///
/// RED before lifecycle effects were projected from Core's journal: the hook
/// was called once, from the roster pass, and never again, so a kill inside
/// it lost the call. RED while that key was the journal cursor of the
/// retirement: stable across the replay, but no time, so the Console showed
/// the harvest as retired in 1970 and the queue read it first.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_inside_the_unlisted_hook_delivers_it_once_after_the_restart() {
    const NAME: &str = "a_kill_inside_the_unlisted_hook_delivers_it_once_after_the_restart";
    const MOB: &str = "lifecycle-effect-unlisted-hook";
    let alpha = member(ALPHA);
    let beta = member(BETA);
    if let Some(state) = child_state() {
        let customizer = Arc::new(RecordingCustomizer::default());
        let boot = boot(
            &state,
            MOB,
            vec![alpha.clone(), beta.clone()],
            Wiring {
                observer: Some(exiting_observer()),
                customizer: Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>),
                memory: Some(memory_injector(
                    &state.join("memory"),
                    Arc::new(RecordingTranscripts::default()),
                )),
                ..Wiring::default()
            },
        )
        .await;
        // Both seats are told before the roster changes.
        eventually("the seats' after_create", || {
            (customizer.told().len() >= 2).then_some(())
        })
        .await;
        std::fs::write(
            state.join("retired-generation"),
            boot.generation_of(&beta.identity).await.to_string(),
        )
        .expect("note the generation the unlisting retires");
        std::fs::write(state.join("unlisted-at-ms"), wall_clock_ms().to_string())
            .expect("note when the roster stops listing the identity");
        assert!(boot.roster.remove(&beta.identity));
        // The hook ends the process.
        let _ = boot.context.refresh_desired_topology_tracked().await;
        std::future::pending::<()>().await;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;
    let retired_generation: u64 = std::fs::read_to_string(temp.path().join("retired-generation"))
        .expect("the child noted the retired generation")
        .parse()
        .expect("a generation");
    let unlisted_at_ms: u64 = std::fs::read_to_string(temp.path().join("unlisted-at-ms"))
        .expect("the child noted when the roster stopped listing the identity")
        .parse()
        .expect("a time");

    let seen = Arc::new(Mutex::new(Vec::new()));
    let customizer = Arc::new(RecordingCustomizer::default());
    let (memory, memory_store) = memory_over(
        &temp.path().join("memory"),
        Arc::new(RecordingTranscripts::default()),
    );
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            observer: Some(recording_observer(&seen)),
            customizer: Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>),
            memory: Some(memory),
            ..Wiring::default()
        },
    )
    .await;
    eventually("the unlisted incarnation's hook", || {
        (!seen.lock().unwrap().is_empty()).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    let calls = seen.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "the hook is called once: {calls:?}");
    assert_eq!(calls[0].identity, beta.identity);
    assert_eq!(calls[0].cause.as_str(), "unlisted");
    assert_eq!(calls[0].generation, retired_generation);
    assert_eq!(
        calls[0].registration, None,
        "the registration ended with the killed process, which this one never saw"
    );
    assert_eq!(
        pending_harvests_of(&memory_store, &beta.identity).await,
        vec!["retire".to_string()],
        "the exit interview is queued once, however often its step is replayed"
    );
    let read_at_ms = wall_clock_ms();
    let keyed = pending_harvest_times_of(&memory_store, &beta.identity).await;
    assert!(
        matches!(keyed.as_slice(), [at] if (unlisted_at_ms..=read_at_ms).contains(at)),
        "the exit interview is keyed by the time Core journaled the retirement, a \
         wall-clock time after the roster stopped listing the identity: {keyed:?} \
         (window {unlisted_at_ms}..={read_at_ms})"
    );
    assert!(
        customizer.told().is_empty(),
        "nothing the killed process completed is told again: {:?}",
        customizer.told()
    );
    let _ = boot.runtime.shutdown().await;
}

/// The roster stops listing an identity, Core retires its member, and the
/// process is killed while the retired session is being distilled, before
/// the exit interview is queued. The next start queues it, once.
///
/// RED before lifecycle effects were projected from Core's journal: the exit
/// interview was queued inline by the roster pass right after the
/// distillation, so a kill before it lost it for good.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_before_the_exit_interview_queues_it_after_the_restart() {
    const NAME: &str = "a_kill_before_the_exit_interview_queues_it_after_the_restart";
    const MOB: &str = "lifecycle-effect-exit-interview";
    let alpha = member(ALPHA);
    let beta = member(BETA);
    if let Some(state) = child_state() {
        let boot = boot(
            &state,
            MOB,
            vec![alpha.clone(), beta.clone()],
            Wiring {
                memory: Some(memory_injector(&state.join("memory"), Arc::new(ExitOnRead))),
                ..Wiring::default()
            },
        )
        .await;
        assert!(boot.roster.remove(&beta.identity));
        // The distillation of the retired session ends the process.
        let _ = boot.context.refresh_desired_topology_tracked().await;
        std::future::pending::<()>().await;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;
    {
        let store = SqliteAgentMemoryStore::open(temp.path().join("memory"))
            .expect("open the memory store");
        assert!(
            pending_harvests_of(&store, &beta.identity).await.is_empty(),
            "the kill came before the exit interview"
        );
    }

    let (memory, memory_store) = memory_over(
        &temp.path().join("memory"),
        Arc::new(RecordingTranscripts::default()),
    );
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            memory: Some(memory),
            ..Wiring::default()
        },
    )
    .await;
    let deadline = tokio::time::Instant::now() + EFFECT_DEADLINE;
    let harvests = loop {
        let harvests = pending_harvests_of(&memory_store, &beta.identity).await;
        if !harvests.is_empty() {
            break harvests;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the exit interview was not queued within {EFFECT_DEADLINE:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(harvests, vec!["retire".to_string()]);
    let _ = boot.runtime.shutdown().await;
}

/// A seat commits in Core, and the process is killed inside the customizer's
/// `after_create` for it. The next start tells `after_create` for that seat,
/// once, with the session the identity is bound to.
///
/// RED before lifecycle effects were projected from Core's journal: the
/// notice was owed in memory only (a task, or the roster pass's own list),
/// and the next start found the identity seated, so nothing told it.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_inside_after_create_tells_it_after_the_restart() {
    const NAME: &str = "a_kill_inside_after_create_tells_it_after_the_restart";
    const MOB: &str = "lifecycle-effect-after-create";
    let alpha = member(ALPHA);
    if let Some(state) = child_state() {
        // The seat's after_create ends the process, during the roster pass
        // or after it.
        let _boot = boot(
            &state,
            MOB,
            vec![alpha.clone()],
            Wiring {
                customizer: Some(Arc::new(ExitingAfterCreate)),
                ..Wiring::default()
            },
        )
        .await;
        std::future::pending::<()>().await;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;

    let customizer = Arc::new(RecordingCustomizer::default());
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            customizer: Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>),
            ..Wiring::default()
        },
    )
    .await;
    eventually("the seat's after_create", || {
        (!customizer.told().is_empty()).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    let session = boot.session_of(&alpha.identity).await;
    assert_eq!(
        customizer.told(),
        vec![(alpha.identity.clone(), session)],
        "the seat is told once, with the identity's session"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A seat commits in Core, and the process is killed inside the customizer's
/// `after_create` for it. The next start's roster no longer lists the
/// identity: its boot pass retires the incarnation the seat made, and the
/// replay of the seat tells nothing for it, since its retirement hook
/// (`unlisted`) stands for it. The identity the roster still lists is told,
/// once.
///
/// RED before only the incarnation Core still binds was told: the replayed
/// seat of the retired incarnation was told `after_create`, after its
/// retirement, with a session no member of the identity runs on.
#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_seat_of_an_incarnation_that_ended_is_not_told() {
    const NAME: &str = "a_replayed_seat_of_an_incarnation_that_ended_is_not_told";
    const MOB: &str = "lifecycle-effect-ended-seat";
    let alpha = member(ALPHA);
    let beta = member(BETA);
    if let Some(state) = child_state() {
        // A seat's after_create ends the process, during the roster pass or
        // after it.
        let _boot = boot(
            &state,
            MOB,
            vec![alpha.clone(), beta.clone()],
            Wiring {
                customizer: Some(Arc::new(ExitingAfterCreate)),
                ..Wiring::default()
            },
        )
        .await;
        std::future::pending::<()>().await;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;

    let seen = Arc::new(Mutex::new(Vec::new()));
    let customizer = Arc::new(RecordingCustomizer::default());
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            observer: Some(recording_observer(&seen)),
            customizer: Some(Arc::clone(&customizer) as Arc<dyn AgentCustomizer>),
            ..Wiring::default()
        },
    )
    .await;
    eventually("the ended incarnation's retirement hook", || {
        (!hook_calls_of(&seen, &beta.identity).is_empty()).then_some(())
    })
    .await;
    eventually("the listed seat's after_create", || {
        (!customizer.told().is_empty()).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        hook_calls_of(&seen, &beta.identity),
        vec!["unlisted".to_string()],
        "the retirement of the incarnation the seat made is handed over once"
    );
    let session = boot.session_of(&alpha.identity).await;
    assert_eq!(
        customizer.told(),
        vec![(alpha.identity.clone(), session)],
        "only the incarnation Core still binds is told"
    );
    let _ = boot.runtime.shutdown().await;
}

/// The host's retirement hook never answers for one identity the roster
/// stops listing. Each attempt to call it is bounded: once every attempt
/// missed its deadline, the failure is reported as a retirement hook's
/// failure is (`retired_member_release_failed`, its error saying the hook
/// timed out), and the retirement Core journaled after it reaches the hook.
///
/// RED before each lifecycle side effect was bounded: the projection waited
/// for the hook forever, and every side effect journaled after it waited
/// behind it.
#[tokio::test(flavor = "multi_thread")]
async fn a_retirement_hook_that_never_answers_is_reported_and_later_effects_run() {
    const MOB: &str = "lifecycle-effect-stuck-hook";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = member(ALPHA);
    let beta = member(BETA);
    let gamma = member(GAMMA);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone(), beta.clone(), gamma.clone()],
        Wiring {
            observer: Some(hook_stuck_on(&beta.identity, &seen)),
            error_hook: Some(keeping_error_hook(&events)),
            effect_limits: Some((SHORT_DEADLINE, SHORT_ATTEMPTS)),
            ..Wiring::default()
        },
    )
    .await;
    assert!(boot.roster.remove(&beta.identity));
    boot.context
        .refresh_desired_topology_tracked()
        .await
        .expect("the roster pass retires the unlisted identity");
    eventually("the first call of the hook that never answers", || {
        (!hook_calls_of(&seen, &beta.identity).is_empty()).then_some(())
    })
    .await;
    // A step Core journals after the one whose hook never answers.
    assert!(boot.roster.remove(&gamma.identity));
    boot.context
        .refresh_desired_topology_tracked()
        .await
        .expect("the roster pass retires the second unlisted identity");
    eventually("the later retirement's hook", || {
        (!hook_calls_of(&seen, &gamma.identity).is_empty()).then_some(())
    })
    .await;
    eventually("the reported failure of the hook", || {
        (!failed_releases_of(&events, &beta.identity).is_empty()).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    let failed = failed_releases_of(&events, &beta.identity);
    assert_eq!(failed.len(), 1, "reported once: {failed:?}");
    assert_eq!(failed[0]["cause"], "unlisted", "{failed:?}");
    assert!(
        failed[0]["error"]
            .as_str()
            .is_some_and(|error| error.contains("timed out")),
        "the error says the hook timed out: {failed:?}"
    );
    assert!(
        failed_effects_of(&events, &beta.identity).is_empty(),
        "a retirement hook's failure is reported once, as a failed release"
    );
    assert_eq!(
        hook_calls_of(&seen, &beta.identity).len(),
        SHORT_ATTEMPTS as usize,
        "each attempt calls the hook once, and no attempt follows the last"
    );
    assert_eq!(
        hook_calls_of(&seen, &gamma.identity),
        vec!["unlisted".to_string()]
    );
    let _ = boot.runtime.shutdown().await;
}

/// The exit-interview queue refuses every write. Each attempt to queue an
/// unlisted identity's exit interview is bounded: once every attempt failed,
/// the failure is reported typed (`lifecycle_effect_failed`, effect
/// `exit_interview`), the identity still reaches the retirement hook, and the
/// retirement Core journaled after it runs its side effects too.
///
/// RED before each lifecycle side effect was bounded: the failed write failed
/// the projection's page, which ran again from the same place at every
/// sweep, so neither the identity's hook nor anything journaled after it
/// ever ran.
#[tokio::test(flavor = "multi_thread")]
async fn an_exit_interview_write_that_always_fails_is_reported_and_later_effects_run() {
    const MOB: &str = "lifecycle-effect-refused-write";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = member(ALPHA);
    let beta = member(BETA);
    let gamma = member(GAMMA);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let (memory, memory_store) = memory_over(
        &temp.path().join("memory"),
        Arc::new(RecordingTranscripts::default()),
    );
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone(), beta.clone(), gamma.clone()],
        Wiring {
            observer: Some(recording_observer(&seen)),
            memory: Some(memory),
            error_hook: Some(keeping_error_hook(&events)),
            effect_limits: Some((SHORT_DEADLINE, SHORT_ATTEMPTS)),
            ..Wiring::default()
        },
    )
    .await;
    refuse_exit_interviews(&memory_store).await;
    assert!(boot.roster.remove(&beta.identity));
    boot.context
        .refresh_desired_topology_tracked()
        .await
        .expect("the roster pass retires the unlisted identity");
    // A step Core journals after the one whose exit interview is refused.
    assert!(boot.roster.remove(&gamma.identity));
    boot.context
        .refresh_desired_topology_tracked()
        .await
        .expect("the roster pass retires the second unlisted identity");
    eventually("the later retirement's hook", || {
        (!hook_calls_of(&seen, &gamma.identity).is_empty()).then_some(())
    })
    .await;
    eventually("the reported failure of the exit interview", || {
        (!failed_effects_of(&events, &beta.identity).is_empty()).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    let failed = failed_effects_of(&events, &beta.identity);
    assert_eq!(failed.len(), 1, "reported once: {failed:?}");
    assert_eq!(failed[0]["effect"], "exit_interview", "{failed:?}");
    assert_eq!(failed[0]["attempts"], SHORT_ATTEMPTS, "{failed:?}");
    assert_eq!(
        hook_calls_of(&seen, &beta.identity),
        vec!["unlisted".to_string()],
        "the refused exit interview holds back none of the identity's other side effects"
    );
    assert!(
        pending_harvests_of(&memory_store, &beta.identity)
            .await
            .is_empty(),
        "the refused write queued nothing"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A reset of an identity whose incarnation Core had already retired (a
/// host's raw retire) seats the identity's fresh life, and the process is
/// killed right after Core answered the reset's rotation. The next start
/// distills the session the retired incarnation left, once: the reset
/// recorded what it owes for the incarnation Core had retired before it
/// asked Core, and Core's journal names that incarnation at the fresh life's
/// seat.
///
/// RED before the projection ran a reset's memory side effects for an
/// incarnation Core had already retired: the reset distilled that session in
/// a task of the process that took it, so the kill lost it, and the next
/// start found nothing owed (Core's retirement and the reset's seat are no
/// rotation, and another member's retirement lies between them).
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_after_a_reset_of_an_unseated_identity_distills_its_last_session_after_the_restart()
{
    const NAME: &str =
        "a_kill_after_a_reset_of_an_unseated_identity_distills_its_last_session_after_the_restart";
    const MOB: &str = "lifecycle-effect-unseated-reset";
    let alpha = member(ALPHA);
    let beta = member(BETA);
    if let Some(state) = child_state() {
        let boot = boot(
            &state,
            MOB,
            vec![alpha.clone(), beta.clone()],
            Wiring {
                memory: Some(memory_injector(
                    &state.join("memory"),
                    Arc::new(RecordingTranscripts::default()),
                )),
                ..Wiring::default()
            },
        )
        .await;
        let retired = boot.session_of(&alpha.identity).await;
        std::fs::write(state.join("retired-session"), retired.to_string())
            .expect("note the session Core's retirement leaves");
        // A host retires alpha's member, then beta's.
        boot.runtime
            .mob_handle()
            .retire(member_id(&alpha.identity))
            .await
            .expect("a host retires alpha's member");
        boot.runtime
            .mob_handle()
            .retire(member_id(&beta.identity))
            .await
            .expect("a host retires beta's member");
        // The kill lands right after Core answered the reset's rotation.
        boot.identities
            .set_fresh_life_answered_hook(Box::new(move || {
                Box::pin(async move { exit_now::<()>() })
            }));
        let _ = boot.identities.reset_tracked(&alpha.identity).await;
        std::future::pending::<()>().await;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;
    let retired = SessionId::parse(
        &std::fs::read_to_string(temp.path().join("retired-session"))
            .expect("the child noted the retired session"),
    )
    .expect("a session id");

    let transcripts = Arc::new(RecordingTranscripts::default());
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            memory: Some(memory_injector(
                &temp.path().join("memory"),
                Arc::clone(&transcripts) as Arc<dyn TranscriptSource>,
            )),
            ..Wiring::default()
        },
    )
    .await;
    eventually("the retired session's distillation", || {
        (transcripts.reads_of(&retired) > 0).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        transcripts.reads_of(&retired),
        1,
        "the session the retired incarnation left is distilled once after the restart"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A delete of an identity whose incarnation Core had already retired seats
/// the identity's fresh life, and the process is killed right after Core
/// answered the delete's rotation. The next start queues the identity's
/// exit interview (`delete`), once.
///
/// RED before the projection ran a delete's memory side effects for an
/// incarnation Core had already retired: the delete queued the exit
/// interview inline once Core's rotation answered, so the kill lost it, and
/// the next start found nothing owed.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_after_a_delete_of_an_unseated_identity_queues_its_exit_interview_after_the_restart()
{
    const NAME: &str =
        "a_kill_after_a_delete_of_an_unseated_identity_queues_its_exit_interview_after_the_restart";
    const MOB: &str = "lifecycle-effect-unseated-delete";
    let alpha = member(ALPHA);
    let beta = member(BETA);
    if let Some(state) = child_state() {
        let boot = boot(
            &state,
            MOB,
            vec![alpha.clone(), beta.clone()],
            Wiring {
                memory: Some(memory_injector(
                    &state.join("memory"),
                    Arc::new(RecordingTranscripts::default()),
                )),
                ..Wiring::default()
            },
        )
        .await;
        boot.runtime
            .mob_handle()
            .retire(member_id(&alpha.identity))
            .await
            .expect("a host retires alpha's member");
        boot.runtime
            .mob_handle()
            .retire(member_id(&beta.identity))
            .await
            .expect("a host retires beta's member");
        // The kill lands right after Core answered the delete's rotation.
        boot.identities
            .set_fresh_life_answered_hook(Box::new(move || {
                Box::pin(async move { exit_now::<()>() })
            }));
        let _ = boot
            .identities
            .delete_identity_tracked(&alpha.identity)
            .await;
        std::future::pending::<()>().await;
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;
    {
        let store = SqliteAgentMemoryStore::open(temp.path().join("memory"))
            .expect("open the memory store");
        assert!(
            pending_harvests_of(&store, &alpha.identity)
                .await
                .is_empty(),
            "the kill came before the exit interview"
        );
    }

    let (memory, memory_store) = memory_over(
        &temp.path().join("memory"),
        Arc::new(RecordingTranscripts::default()),
    );
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            memory: Some(memory),
            ..Wiring::default()
        },
    )
    .await;
    let deadline = tokio::time::Instant::now() + EFFECT_DEADLINE;
    let harvests = loop {
        let harvests = pending_harvests_of(&memory_store, &alpha.identity).await;
        if !harvests.is_empty() {
            break harvests;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the exit interview was not queued within {EFFECT_DEADLINE:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    tokio::time::sleep(SETTLE).await;
    assert_eq!(harvests, vec!["delete".to_string()]);
    assert_eq!(
        pending_harvests_of(&memory_store, &alpha.identity).await,
        vec!["delete".to_string()],
        "the exit interview is queued once"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A host's raw retire of an identity's member, then Meta's reset of the
/// identity it left unseated, journaled one right after the other before the
/// projection reads either: two steps, not one rotation. Core's own
/// retirement owes nothing, no Meta verb having asked for it; the reset's
/// fresh life distills the session the retired incarnation left, once,
/// behind the reset's boundary, and the retirement hook hears nothing of
/// alpha: the reset ended no incarnation, Core had.
///
/// RED before the projection paired a retirement with a seat from Core's
/// facts: it paired them by their positions, so the hook heard `rotated` for
/// the incarnation Core retired on its own, and the session was distilled
/// twice (as that rotation's, and by the reset's own task).
#[tokio::test(flavor = "multi_thread")]
async fn a_core_retirement_then_a_reset_of_the_unseated_identity_is_not_one_rotation() {
    const MOB: &str = "lifecycle-fact-retire-then-reset";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = member(ALPHA);
    let beta = member(BETA);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let transcripts = Arc::new(RecordingTranscripts::default());
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone(), beta.clone()],
        Wiring {
            observer: Some(hook_held_on(&beta.identity, &seen, &gate)),
            memory: Some(memory_injector(
                &temp.path().join("memory"),
                Arc::clone(&transcripts) as Arc<dyn TranscriptSource>,
            )),
            ..Wiring::default()
        },
    )
    .await;
    let retired = boot.session_of(&alpha.identity).await;
    hold_the_projection(&boot, &beta, &seen).await;

    boot.runtime
        .mob_handle()
        .retire(member_id(&alpha.identity))
        .await
        .expect("a host retires alpha's member");
    boot.identities
        .reset_tracked(&alpha.identity)
        .await
        .expect("the reset gives the unseated identity its fresh life");
    let records = member_records(&boot, &alpha.identity).await;
    let ended = records
        .iter()
        .find(|record| {
            matches!(
                record.fact,
                MemberLifecycleFact::Retired { generation: 0, .. }
            )
        })
        .expect("Core's retirement of alpha's incarnation")
        .cursor;
    let seated = records
        .iter()
        .find(|record| {
            matches!(
                record.fact,
                MemberLifecycleFact::Seated { generation: 1, .. }
            )
        })
        .expect("the reset's seat of alpha's fresh life")
        .cursor;
    assert_eq!(
        seated,
        ended + 1,
        "the reset's seat is the journal's next event after Core's retirement: their positions \
         alone read as one rotation"
    );

    gate.add_permits(1024);
    boot.identities.settle_lifecycle_projection().await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        hook_calls_of(&seen, &alpha.identity),
        Vec::<String>::new(),
        "the hook hears nothing of alpha: no step a hook owes ended its incarnation"
    );
    assert_eq!(
        transcripts.reads_of(&retired),
        1,
        "the session the retired incarnation left is distilled once, as the reset's"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A host's own rotation of an identity's member onto a fresh session, and a
/// respawn of the next incarnation on that session, both before the
/// projection reads either. The rotation owes its side effects all the same:
/// the hook hears of the incarnation it ended (`rotated`) and the session
/// that incarnation left is distilled, read from what Core's journal says of
/// the retirement (its session and its rotation's successor and role). The
/// respawn on the same session owes nothing.
///
/// RED before a rotation's side effects were read from Core's facts: the
/// projection looked the rotation's incarnations up in Core's member
/// history, which by then named the respawned incarnation on the
/// successor's session, so it dropped the rotation's side effects.
#[tokio::test(flavor = "multi_thread")]
async fn an_unrecorded_rotation_whose_successor_was_respawned_before_the_read_still_owes_its_effects()
 {
    const MOB: &str = "lifecycle-fact-respawned-successor";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = member(ALPHA);
    let beta = member(BETA);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let transcripts = Arc::new(RecordingTranscripts::default());
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone(), beta.clone()],
        Wiring {
            observer: Some(hook_held_on(&beta.identity, &seen, &gate)),
            memory: Some(memory_injector(
                &temp.path().join("memory"),
                Arc::clone(&transcripts) as Arc<dyn TranscriptSource>,
            )),
            ..Wiring::default()
        },
    )
    .await;
    let first = boot.session_of(&alpha.identity).await;
    hold_the_projection(&boot, &beta, &seen).await;

    // A host rotates alpha onto a fresh session, wakes the next incarnation
    // (its session is created), and respawns it on that session.
    let bridge = boot
        .identities
        .bridge()
        .expect("the runtime has a session bridge");
    bridge
        .rotate_member(
            &alpha.identity,
            &alpha,
            &IdentityRuntime::base_build_draft(&alpha),
        )
        .await
        .expect("the host's rotation");
    boot.runtime
        .mob_handle()
        .ensure_member_live(&member_id(&alpha.identity))
        .await
        .expect("the host wakes the next incarnation");
    boot.runtime
        .mob_handle()
        .respawn_member(
            member_id(&alpha.identity),
            meerkat_mob::MemberRespawn::new(),
        )
        .await
        .expect("the host respawns the next incarnation on its session");

    gate.add_permits(1024);
    boot.identities.settle_lifecycle_projection().await;
    tokio::time::sleep(SETTLE).await;
    let calls = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|retired| retired.identity == alpha.identity)
        .map(|retired| (retired.cause.as_str().to_string(), retired.generation))
        .collect::<Vec<_>>();
    assert_eq!(
        calls,
        vec![("rotated".to_string(), 0)],
        "the rotation's ended incarnation reaches the hook, and the respawn owes nothing"
    );
    assert_eq!(
        transcripts.reads_of(&first),
        1,
        "the session the rotation's incarnation left is distilled once"
    );
    let _ = boot.runtime.shutdown().await;
}

/// Meta's session bridge forwards Core's member lifecycle facts with what
/// Core's journal says of each: a rotation's retirement start with its
/// target, the retirement it ended with its session and the rotation (its
/// target, successor and role), the next incarnation's seat with its session
/// and the rotation that seated it, a plain retirement with its session, and
/// an unseated identity's fresh life naming the incarnation it follows.
///
/// RED before the bridge forwarded them: it dropped the retirement starts,
/// and read every seat and retirement with no session and no rotation.
#[tokio::test(flavor = "multi_thread")]
async fn the_bridge_forwards_every_lifecycle_fact() {
    const MOB: &str = "lifecycle-fact-forwarding";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = member(ALPHA);
    let boot = boot(temp.path(), MOB, vec![alpha.clone()], Wiring::default()).await;
    let first = boot.session_of(&alpha.identity).await;
    boot.identities
        .reset_tracked(&alpha.identity)
        .await
        .expect("the reset rotates the identity");
    let second = boot.session_of(&alpha.identity).await;
    boot.runtime
        .mob_handle()
        .retire(member_id(&alpha.identity))
        .await
        .expect("a host retires alpha's member");
    boot.identities
        .reset_tracked(&alpha.identity)
        .await
        .expect("the reset gives the unseated identity its fresh life");
    let third = boot.session_of(&alpha.identity).await;
    let facts = member_records(&boot, &alpha.identity)
        .await
        .into_iter()
        .map(|record| record.fact)
        .collect::<Vec<_>>();
    let lead = meerkat_mob::ProfileName::from("lead");

    assert!(
        facts.iter().any(|fact| matches!(
            fact,
            MemberLifecycleFact::Seated {
                generation: 0,
                session: Some(session),
                rotation: None,
                ..
            } if *session == first
        )),
        "the first seat names its session: {facts:#?}"
    );
    assert!(
        facts.iter().any(|fact| matches!(
            fact,
            MemberLifecycleFact::RetirementStarted {
                generation: 0,
                rotation: Some(meerkat_mob::RotationTarget::FreshSession),
                ..
            }
        )),
        "the reset's retirement start names its rotation's target: {facts:#?}"
    );
    assert!(
        facts.iter().any(|fact| matches!(
            fact,
            MemberLifecycleFact::Retired {
                generation: 0,
                session: Some(session),
                rotation: Some(rotation),
                ..
            } if *session == first
                && rotation.target == meerkat_mob::RotationTarget::FreshSession
                && rotation.successor.get() == 1
                && rotation.successor_role == lead
        )),
        "the reset's retirement names its session and its rotation: {facts:#?}"
    );
    assert!(
        facts.iter().any(|fact| matches!(
            fact,
            MemberLifecycleFact::Seated {
                generation: 1,
                session: Some(session),
                rotation: Some(meerkat_mob::SeatRotation::Successor {
                    predecessor,
                    target: meerkat_mob::RotationTarget::FreshSession,
                    ..
                }),
                ..
            } if *session == second && predecessor.get() == 0
        )),
        "the reset's seat names its session and the incarnation the same step retired: \
         {facts:#?}"
    );
    assert!(
        facts.iter().any(|fact| matches!(
            fact,
            MemberLifecycleFact::Retired {
                generation: 1,
                session: Some(session),
                cause: None,
                rotation: None,
                ..
            } if *session == second
        )),
        "the host's retirement names its session and no rotation: {facts:#?}"
    );
    assert!(
        facts.iter().any(|fact| matches!(
            fact,
            MemberLifecycleFact::Seated {
                generation: 2,
                session: Some(session),
                rotation: Some(meerkat_mob::SeatRotation::FreshLifeAfter { predecessor, .. }),
                ..
            } if *session == third && predecessor.get() == 1
        )),
        "the fresh life names the incarnation it follows: {facts:#?}"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A host's respawn of a declared identity's member (`MobHandle::respawn`)
/// is Core's same-session successor of the entry's member: one step retires
/// the incarnation and seats the next on the member's own session
/// (`SeatRotation::Successor`, target `SameSession`), its history kept. A
/// rotation on the member's own session owes nothing: the hook hears nothing,
/// and the session, which the member keeps, is not distilled. (A legacy
/// respawn onto a fresh session, which owes a rotation's side effects, is a
/// respawn of a member no identity entry holds; Meta's identities are
/// declared entries.)
#[tokio::test(flavor = "multi_thread")]
async fn a_host_s_respawn_of_an_identity_s_member_keeps_its_session_and_owes_nothing() {
    const MOB: &str = "lifecycle-fact-entry-respawn";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = member(ALPHA);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let transcripts = Arc::new(RecordingTranscripts::default());
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            observer: Some(recording_observer(&seen)),
            memory: Some(memory_injector(
                &temp.path().join("memory"),
                Arc::clone(&transcripts) as Arc<dyn TranscriptSource>,
            )),
            ..Wiring::default()
        },
    )
    .await;
    let first = boot.session_of(&alpha.identity).await;
    boot.runtime
        .mob_handle()
        .ensure_member_live(&member_id(&alpha.identity))
        .await
        .expect("the host wakes alpha's member");
    boot.runtime
        .mob_handle()
        .respawn(member_id(&alpha.identity), None)
        .await
        .expect("the host respawns alpha's member");
    let records = member_records(&boot, &alpha.identity).await;
    assert!(
        records.iter().any(|record| matches!(
            &record.fact,
            MemberLifecycleFact::Seated {
                generation: 1,
                session: Some(session),
                rotation: Some(meerkat_mob::SeatRotation::Successor {
                    predecessor,
                    target: meerkat_mob::RotationTarget::SameSession,
                    ..
                }),
                ..
            } if *session == first && predecessor.get() == 0
        )),
        "the respawn's seat keeps the member's session and names the incarnation it \
         follows: {records:#?}"
    );

    boot.identities.settle_lifecycle_projection().await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        hook_calls_of(&seen, &alpha.identity),
        Vec::<String>::new(),
        "a rotation on the member's own session owes the hook nothing"
    );
    assert_eq!(
        transcripts.reads_of(&first),
        0,
        "the session the member keeps is not distilled"
    );
    let _ = boot.runtime.shutdown().await;
}

/// A retirement Core's seal unlisted names its cause in Core's journal
/// (`Retired.cause`), and no Meta verb recorded anything for it: it owes the
/// unlisting's side effects from that fact alone, and the hook hears of the
/// incarnation as unlisted. The row writes the retirement, with its facts,
/// into the stopped mob's journal, as Core records the end of a sealed
/// identity entry's member, and the next start reads it through the bridge.
#[tokio::test(flavor = "multi_thread")]
async fn a_retirement_core_s_seal_unlisted_owes_the_unlisting_from_its_own_fact() {
    const NAME: &str = "a_retirement_core_s_seal_unlisted_owes_the_unlisting_from_its_own_fact";
    const MOB: &str = "lifecycle-fact-sealed-retirement";
    let alpha = member(ALPHA);
    if let Some(state) = child_state() {
        let boot = boot(&state, MOB, vec![alpha.clone()], Wiring::default()).await;
        let session = boot.session_of(&alpha.identity).await;
        std::fs::write(state.join("sealed-session"), session.to_string())
            .expect("note the session the seal's retirement names");
        let _ = boot.runtime.shutdown().await;
        exit_now::<()>();
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;
    let sealed = SessionId::parse(
        &std::fs::read_to_string(temp.path().join("sealed-session"))
            .expect("the child noted alpha's session"),
    )
    .expect("a session id");
    {
        use meerkat_mob::MobEventStore as _;
        meerkat_mob::SqliteMobStores::open(temp.path().join("mob.sqlite3"))
            .expect("open the stopped mob's store")
            .event_store()
            .append(meerkat_mob::NewMobEvent::for_test(
                meerkat_mob::MobId::from(MOB),
                meerkat_mob::MobEventKind::MemberRetired {
                    agent_identity: member_id(&alpha.identity),
                    generation: meerkat_mob::Generation::new(0),
                    role: meerkat_mob::ProfileName::from("lead"),
                    session_archived: false,
                    facts: meerkat_mob::MemberRetiredFacts::for_test(
                        Some(sealed.clone()),
                        Some(meerkat_mob::MemberRetirementCause::Unlisted),
                        None,
                        None,
                    ),
                },
            ))
            .await
            .expect("append the seal's retirement");
    }

    let seen = Arc::new(Mutex::new(Vec::new()));
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            observer: Some(recording_observer(&seen)),
            ..Wiring::default()
        },
    )
    .await;
    let records = member_records(&boot, &alpha.identity).await;
    assert!(
        records.iter().any(|record| matches!(
            &record.fact,
            MemberLifecycleFact::Retired {
                generation: 0,
                session: Some(session),
                cause: Some(meerkat_mob::MemberRetirementCause::Unlisted),
                rotation: None,
                ..
            } if *session == sealed
        )),
        "the bridge forwards the retirement's session and cause: {records:#?}"
    );
    eventually("the unlisting's retirement hook", || {
        (!hook_calls_of(&seen, &alpha.identity).is_empty()).then_some(())
    })
    .await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        hook_calls_of(&seen, &alpha.identity),
        vec!["unlisted".to_string()],
        "the seal's retirement owes the unlisting's side effects, once"
    );
    let _ = boot.runtime.shutdown().await;
}

/// Meta's session bridge forwards the facts Core's journal records of an
/// identity entry: a host's adoption of a member it seated under its own
/// identity before identity entries existed (`EntryAdopted`, with its
/// origin), and the end of an entry's member, whose `Retired` names the entry
/// and no cause. Neither owes a side effect: the hook hears nothing. Alpha is
/// a declared entry from the roster pass's declaration; the adopted member
/// is a host's, outside the roster, labelled with its own identity (the
/// legacy `agent_identity` label).
#[tokio::test(flavor = "multi_thread")]
async fn the_bridge_forwards_an_adoption_and_the_entry_its_member_ends_with() {
    const MOB: &str = "lifecycle-fact-adoption";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = member(ALPHA);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            observer: Some(recording_observer(&seen)),
            ..Wiring::default()
        },
    )
    .await;
    let first = boot.session_of(&alpha.identity).await;
    let legacy = meerkat_mob::AgentIdentity::from("legacy-host-member");
    boot.runtime
        .mob_handle()
        .spawn_spec(
            meerkat_mob::SpawnMemberSpec::host_root("lead", legacy.clone()).with_labels(
                BTreeMap::from([("agent_identity".to_string(), legacy.as_str().to_string())]),
            ),
        )
        .await
        .expect("a host seats its member under its own identity");
    let adoption = boot
        .runtime
        .mob_handle()
        .adopt_legacy_identity_entry(&legacy)
        .await
        .expect("the host adopts its member");
    assert_eq!(adoption, meerkat_mob::LegacyIdentityEntryAdoption::Adopted);
    boot.runtime
        .mob_handle()
        .retire(member_id(&alpha.identity))
        .await
        .expect("a host retires the entry's member");

    let adopted = records_of_member(&boot, &legacy)
        .await
        .into_iter()
        .map(|record| record.fact)
        .collect::<Vec<_>>();
    assert!(
        adopted.iter().any(|fact| matches!(
            fact,
            MemberLifecycleFact::EntryAdopted {
                generation: 0,
                origin: meerkat_mob::IdentityEntryOrigin::Declared,
                ..
            }
        )),
        "the adoption names its incarnation and its origin: {adopted:#?}"
    );
    let facts = member_records(&boot, &alpha.identity)
        .await
        .into_iter()
        .map(|record| record.fact)
        .collect::<Vec<_>>();
    assert!(
        facts.iter().any(|fact| matches!(
            fact,
            MemberLifecycleFact::Retired {
                generation: 0,
                session: Some(session),
                identity_entry: Some(meerkat_mob::IdentityEntryOrigin::Declared),
                cause: None,
                rotation: None,
                ..
            } if *session == first
        )),
        "the entry's member's retirement names its session and the entry: {facts:#?}"
    );
    boot.identities.settle_lifecycle_projection().await;
    tokio::time::sleep(SETTLE).await;
    assert_eq!(
        hook_calls_of(&seen, &alpha.identity),
        Vec::<String>::new(),
        "a host's retire of an entry's member owes nothing"
    );
    let _ = boot.runtime.shutdown().await;
}

/// Meta's session bridge forwards the rows Core's journal holds of members
/// no identity holds: a legacy member reset, a row no current Core writes,
/// read as `LegacyReset` with both generations, and a retirement start that
/// names the seal's cause. Neither owes a side effect: the hook hears
/// nothing. The row writes both into the running mob's journal.
#[tokio::test(flavor = "multi_thread")]
async fn the_bridge_forwards_a_legacy_reset_and_a_retirement_start_s_cause() {
    const MOB: &str = "lifecycle-fact-legacy-reset";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = member(ALPHA);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let boot = boot(
        temp.path(),
        MOB,
        vec![alpha.clone()],
        Wiring {
            observer: Some(recording_observer(&seen)),
            ..Wiring::default()
        },
    )
    .await;
    let legacy = meerkat_mob::AgentIdentity::from("legacy-worker");
    let sealed = meerkat_mob::AgentIdentity::from("sealed-worker");
    {
        use meerkat_mob::MobEventStore as _;
        let events = meerkat_mob::SqliteMobStores::open(temp.path().join("mob.sqlite3"))
            .expect("open the mob's store")
            .event_store();
        events
            .append(meerkat_mob::NewMobEvent::for_test(
                meerkat_mob::MobId::from(MOB),
                meerkat_mob::MobEventKind::MemberReset {
                    agent_identity: legacy.clone(),
                    previous_generation: meerkat_mob::Generation::new(0),
                    new_generation: meerkat_mob::Generation::new(1),
                    fence_token: meerkat_mob::FenceToken::new(2),
                    agent_runtime_id: meerkat_mob::AgentRuntimeId::new(
                        legacy.clone(),
                        meerkat_mob::Generation::new(1),
                    ),
                },
            ))
            .await
            .expect("append a legacy member reset");
        events
            .append(meerkat_mob::NewMobEvent::for_test(
                meerkat_mob::MobId::from(MOB),
                meerkat_mob::MobEventKind::MemberRetirementStarted {
                    agent_identity: sealed.clone(),
                    agent_runtime_id: meerkat_mob::AgentRuntimeId::new(
                        sealed.clone(),
                        meerkat_mob::Generation::new(0),
                    ),
                    generation: meerkat_mob::Generation::new(0),
                    role: meerkat_mob::ProfileName::from("lead"),
                    releasing: None,
                    session_id: None,
                    retiring_peer_endpoint: None,
                    preserve_machine_topology: false,
                    rotation: None,
                    cause: Some(meerkat_mob::MemberRetirementCause::Unlisted),
                },
            ))
            .await
            .expect("append a sealed retirement's start");
    }

    let reset = records_of_member(&boot, &legacy).await;
    assert!(
        reset.iter().any(|record| matches!(
            record.fact,
            MemberLifecycleFact::LegacyReset {
                previous_generation: 0,
                new_generation: 1,
                ..
            }
        )),
        "the legacy member reset reads with both generations: {reset:#?}"
    );
    let started = records_of_member(&boot, &sealed).await;
    assert!(
        started.iter().any(|record| matches!(
            record.fact,
            MemberLifecycleFact::RetirementStarted {
                generation: 0,
                rotation: None,
                cause: Some(meerkat_mob::MemberRetirementCause::Unlisted),
                ..
            }
        )),
        "the retirement start names the seal's cause: {started:#?}"
    );
    boot.identities.settle_lifecycle_projection().await;
    tokio::time::sleep(SETTLE).await;
    assert!(
        seen.lock().unwrap().is_empty(),
        "neither row owes a side effect: {:?}",
        seen.lock().unwrap()
    );
    let _ = boot.runtime.shutdown().await;
}

/// The agent the rows below create while the mob runs: its record is its
/// row in the mob's identity store, and the host's roster never lists it.
const KEEPER: &str = "keeper-1";

/// The operation a row's change of `name` runs under.
fn change_of(what: &str, name: &str) -> meerkat_mob::IdentityOperation {
    let id = format!("{what}-{name}");
    let digest = meerkat_core::approval::decision::Sha256Digest::of(id.as_bytes());
    meerkat_mob::IdentityOperation::new(id.as_str(), digest.as_str())
}

/// The consent every change of the rows below commits under.
fn allowed() -> meerkat_mob::IdentityChangeConsentInput<'static> {
    meerkat_mob::IdentityChangeConsentInput::Policy(meerkat_mob::IdentityPolicyOutcome::Allow)
}

/// Create the agent `name` through Core's change path, on the fixture's one
/// profile: Core seats it, and its row holds its record.
async fn create_agent(boot: &Boot, name: &str) {
    let created = boot
        .runtime
        .mob_handle()
        .create_store_owned_identities(
            meerkat_mob::StoreOwnedIdentityCreate::new(
                change_of("create", name),
                meerkat_mob::IdentityChangeRequesterInput::host("console"),
                vec![meerkat_mob::CreatedIdentityRequest::new(
                    meerkat_mob::CreatedIdentitySpec::new(name, "lead"),
                )],
            ),
            allowed(),
        )
        .await
        .map(|created| created.change);
    assert!(
        matches!(
            created,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "Core creates {name}: {created:?}"
    );
}

/// Archive the agent `name` through Core's change path: Core retires its
/// member and keeps its name and record.
async fn archive_agent(boot: &Boot, name: &str) {
    let archived = boot
        .runtime
        .mob_handle()
        .archive_identity(
            meerkat_mob::IdentityArchiveChange::new(
                change_of("archive", name),
                meerkat_mob::IdentityChangeRequesterInput::host("console"),
                name,
            ),
            allowed(),
        )
        .await;
    assert!(
        matches!(
            archived,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "Core archives {name}: {archived:?}"
    );
}

/// Remove the agent `name` through Core's change path: Core retires the
/// member it holds, if any, and the name is never an agent's again.
async fn remove_agent(boot: &Boot, name: &str) {
    let removed = boot
        .runtime
        .mob_handle()
        .remove_identity(
            meerkat_mob::IdentityRemoval::new(
                change_of("remove", name),
                meerkat_mob::IdentityChangeRequesterInput::host("console"),
                name,
            ),
            allowed(),
        )
        .await;
    assert!(
        matches!(
            removed,
            Ok(meerkat_mob::IdentityChangeOutcome::Committed { .. })
        ),
        "Core removes {name}: {removed:?}"
    );
}

/// Wake `identity`'s member, so its session exists, and answer that
/// session: the one its conversation runs on, as Core's entry names it.
async fn wake(boot: &Boot, identity: &AgentIdentity) -> SessionId {
    let member = member_id(identity);
    boot.runtime
        .mob_handle()
        .ensure_member_live(&member)
        .await
        .expect("the member wakes");
    match boot.runtime.mob_handle().identity_entry(&member) {
        Ok(meerkat_mob::IdentityEntryRead::Entry(meerkat_mob::IdentityEntryView {
            standing: meerkat_mob::EntryStanding::Seated(seated),
            ..
        })) => seated
            .session_id
            .expect("a seated member names its session"),
        other => panic!("{identity} is a seated agent: {other:?}"),
    }
}

/// Whether Core holds `name` as a removed agent's: the name is its tombstone.
fn tombstoned(boot: &Boot, name: &str) -> bool {
    matches!(
        boot.runtime
            .mob_handle()
            .identity_entry(&meerkat_mob::AgentIdentity::from(name)),
        Ok(meerkat_mob::IdentityEntryRead::Removed)
    )
}

/// What the end of an agent's place among the mob's agents ran for it.
#[derive(Debug, PartialEq, Eq)]
struct LeavingEffects {
    /// What was read of its last session, in order: its compaction
    /// `discards` (the memory harvest), then its `transcript` (the
    /// distillation).
    session_reads: Vec<String>,
    /// The exit interviews queued for it, each with its cause.
    exit_interviews: Vec<String>,
    /// Each call of the host's retirement hook: its cause, and whether it
    /// names the agent's last session.
    hook: Vec<(String, bool)>,
}

impl LeavingEffects {
    /// What an agent that leaves is owed: the harvest of its last session's
    /// compactions, that session's distillation, one exit interview and one
    /// call of the retirement hook, which names that session.
    fn owed() -> Self {
        Self {
            session_reads: vec!["discards".to_string(), "transcript".to_string()],
            exit_interviews: vec!["retire".to_string()],
            hook: vec![("unlisted".to_string(), true)],
        }
    }

    /// What ran for `identity`, whose last session was `session`.
    async fn of(
        seen: &Mutex<Vec<RetiredIdentityMember>>,
        reads: &OrderedReads,
        store: &SqliteAgentMemoryStore,
        identity: &AgentIdentity,
        session: &SessionId,
    ) -> Self {
        let suffix = format!(" {session}");
        let hook = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|retired| retired.identity == *identity)
            .map(|retired| {
                (
                    retired.cause.as_str().to_string(),
                    retired.session_id.as_ref() == Some(session),
                )
            })
            .collect();
        Self {
            session_reads: reads
                .of(session)
                .iter()
                .map(|read| read.trim_end_matches(suffix.as_str()).to_string())
                .collect(),
            exit_interviews: pending_harvests_of(store, identity).await,
            hook,
        }
    }
}

/// One boot of the rows below: the memory provider on (a distiller and a
/// steward over the store in the state directory), with every read of a
/// session recorded in order, and the host's retirement hook recording each
/// call.
struct LeavingBoot {
    boot: Boot,
    seen: Arc<Mutex<Vec<RetiredIdentityMember>>>,
    reads: Arc<OrderedReads>,
    store: Arc<SqliteAgentMemoryStore>,
}

impl LeavingBoot {
    async fn over(state: &Path, mob_id: &str, roster: Vec<DurableAgentSpec>) -> Self {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reads = Arc::new(OrderedReads::default());
        let (memory, store) = memory_with_discards(
            &state.join("memory"),
            Arc::clone(&reads) as Arc<dyn TranscriptSource>,
            Some(Arc::clone(&reads) as Arc<dyn CompactionDiscardSource>),
        );
        let boot = boot(
            state,
            mob_id,
            roster,
            Wiring {
                observer: Some(recording_observer(&seen)),
                memory: Some(memory),
                ..Wiring::default()
            },
        )
        .await;
        Self {
            boot,
            seen,
            reads,
            store,
        }
    }

    /// What ran for `identity` once the projection read every step Core
    /// journaled so far.
    async fn effects(&self, identity: &AgentIdentity, session: &SessionId) -> LeavingEffects {
        self.boot.identities.settle_lifecycle_projection().await;
        tokio::time::sleep(SETTLE).await;
        LeavingEffects::of(&self.seen, &self.reads, &self.store, identity, session).await
    }
}

/// An agent created while the mob runs is archived, with the memory
/// provider on. Its archive owes it what a configured agent's leaving the
/// roster owes that agent: the harvest of the compactions its last session
/// holds, that session's distillation, an exit interview and the host's
/// retirement hook. Beta, a configured agent on the same profile, leaves the
/// roster in the same boot and is the measure.
///
/// RED before an archive's retirement owed anything: the configured agent
/// got all four, the archived agent none.
#[tokio::test(flavor = "multi_thread")]
async fn an_archive_owes_a_created_agent_what_leaving_the_roster_owes_a_configured_one() {
    const MOB: &str = "lifecycle-effect-archive-created";
    let alpha = member(ALPHA);
    let beta = member(BETA);
    let keeper = AgentIdentity::parse(KEEPER).expect("identity");
    let temp = tempfile::tempdir().expect("temp dir");
    let rig = LeavingBoot::over(temp.path(), MOB, vec![alpha.clone(), beta.clone()]).await;
    create_agent(&rig.boot, KEEPER).await;
    let configured_session = wake(&rig.boot, &beta.identity).await;
    let created_session = wake(&rig.boot, &keeper).await;

    assert!(rig.boot.roster.remove(&beta.identity));
    let _ = rig.boot.context.refresh_desired_topology_tracked().await;
    archive_agent(&rig.boot, KEEPER).await;

    assert_eq!(
        rig.effects(&beta.identity, &configured_session).await,
        LeavingEffects::owed(),
        "the configured agent that left the roster"
    );
    assert_eq!(
        rig.effects(&keeper, &created_session).await,
        LeavingEffects::owed(),
        "the archived agent is owed what the configured agent got"
    );
    let _ = rig.boot.runtime.shutdown().await;
}

/// An agent created while the mob runs is removed, with the memory provider
/// on. Its removal owes it what a configured agent's leaving the roster owes
/// that agent, on its last session, and its name is a removed agent's.
///
/// RED before a removal's retirement owed anything: the removed agent's last
/// conversation was never harvested or distilled, no exit interview was
/// queued and the host's retirement hook never heard of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_owes_a_created_agent_what_leaving_the_roster_owes_a_configured_one() {
    const MOB: &str = "lifecycle-effect-remove-created";
    let alpha = member(ALPHA);
    let beta = member(BETA);
    let keeper = AgentIdentity::parse(KEEPER).expect("identity");
    let temp = tempfile::tempdir().expect("temp dir");
    let rig = LeavingBoot::over(temp.path(), MOB, vec![alpha.clone(), beta.clone()]).await;
    create_agent(&rig.boot, KEEPER).await;
    let configured_session = wake(&rig.boot, &beta.identity).await;
    let created_session = wake(&rig.boot, &keeper).await;

    assert!(rig.boot.roster.remove(&beta.identity));
    let _ = rig.boot.context.refresh_desired_topology_tracked().await;
    remove_agent(&rig.boot, KEEPER).await;

    assert!(
        tombstoned(&rig.boot, KEEPER),
        "the name is a removed agent's"
    );
    assert_eq!(
        rig.effects(&beta.identity, &configured_session).await,
        LeavingEffects::owed(),
        "the configured agent that left the roster"
    );
    assert_eq!(
        rig.effects(&keeper, &created_session).await,
        LeavingEffects::owed(),
        "the removed agent is owed what the configured agent got, on its last session"
    );
    let _ = rig.boot.runtime.shutdown().await;
}

/// An agent created while the mob runs is removed, and the process is
/// killed inside the first side effect its removal owes (the harvest of its
/// last session's compactions), after Core committed the removal. The next
/// start over the same state runs what the removal owes, once: nothing a
/// removal owes is lost with the process that committed it.
///
/// RED before a removal's retirement owed anything: the child found nothing
/// owed, and the next start ran nothing for the removed agent.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_after_a_removal_runs_what_it_owes_the_created_agent_after_the_restart() {
    const NAME: &str =
        "a_kill_after_a_removal_runs_what_it_owes_the_created_agent_after_the_restart";
    const MOB: &str = "lifecycle-effect-remove-created-kill";
    let alpha = member(ALPHA);
    let keeper = AgentIdentity::parse(KEEPER).expect("identity");
    if let Some(state) = child_state() {
        let boot = boot(
            &state,
            MOB,
            vec![alpha.clone()],
            Wiring {
                memory: Some(
                    memory_with_discards(
                        &state.join("memory"),
                        Arc::new(RecordingTranscripts::default()),
                        Some(Arc::new(ExitOnDiscards)),
                    )
                    .0,
                ),
                ..Wiring::default()
            },
        )
        .await;
        create_agent(&boot, KEEPER).await;
        let session = wake(&boot, &keeper).await;
        std::fs::write(state.join("last-session"), session.to_string())
            .expect("note the removed agent's last session");
        remove_agent(&boot, KEEPER).await;
        // The harvest of the removed agent's last session ends the process.
        boot.identities.settle_lifecycle_projection().await;
        // Nothing was owed: the process ends all the same, and the parent's
        // start decides.
        exit_now::<()>();
    }

    let temp = tempfile::tempdir().expect("temp dir");
    run_child(NAME, temp.path()).await;
    let session = SessionId::parse(
        &std::fs::read_to_string(temp.path().join("last-session"))
            .expect("the child noted the removed agent's last session"),
    )
    .expect("a session id");
    {
        let store = SqliteAgentMemoryStore::open(temp.path().join("memory"))
            .expect("open the memory store");
        assert!(
            pending_harvests_of(&store, &keeper).await.is_empty(),
            "the kill came before the exit interview"
        );
    }

    let rig = LeavingBoot::over(temp.path(), MOB, vec![alpha.clone()]).await;
    assert!(
        tombstoned(&rig.boot, KEEPER),
        "the name is a removed agent's"
    );
    // A predecessor's backlog runs beside the start: wait for its last side
    // effect, bounded.
    let deadline = tokio::time::Instant::now() + EFFECT_DEADLINE;
    while hook_calls_of(&rig.seen, &keeper).is_empty() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        rig.effects(&keeper, &session).await,
        LeavingEffects::owed(),
        "the start after the kill runs what the removal owes, once, on the agent's last session"
    );
    let _ = rig.boot.runtime.shutdown().await;
}

/// An agent created while the mob runs is archived, then removed. The
/// archive ended its member and owed it everything a leaving agent is owed;
/// the removal of the archived agent retires no member and owes nothing
/// more: nothing runs twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_removal_of_an_archived_created_agent_owes_nothing_more() {
    const MOB: &str = "lifecycle-effect-remove-archived";
    let alpha = member(ALPHA);
    let keeper = AgentIdentity::parse(KEEPER).expect("identity");
    let temp = tempfile::tempdir().expect("temp dir");
    let rig = LeavingBoot::over(temp.path(), MOB, vec![alpha.clone()]).await;
    create_agent(&rig.boot, KEEPER).await;
    let session = wake(&rig.boot, &keeper).await;

    archive_agent(&rig.boot, KEEPER).await;
    assert_eq!(
        rig.effects(&keeper, &session).await,
        LeavingEffects::owed(),
        "the archive owes the agent what a leaving agent is owed"
    );

    remove_agent(&rig.boot, KEEPER).await;
    assert!(
        tombstoned(&rig.boot, KEEPER),
        "the name is a removed agent's"
    );
    assert_eq!(
        rig.effects(&keeper, &session).await,
        LeavingEffects::owed(),
        "the removal of the archived agent ran nothing more"
    );
    let _ = rig.boot.runtime.shutdown().await;
}

// ---------------------------------------------------------------------------
// The labels a roster declares, after a restart
// ---------------------------------------------------------------------------

/// A customizer that counts the builds it is asked for and sets the labels
/// it holds on each build's draft.
#[derive(Default)]
struct LabellingBuilds {
    asked: std::sync::atomic::AtomicUsize,
    sets: BTreeMap<String, String>,
}

impl LabellingBuilds {
    fn setting(sets: &[(&str, &str)]) -> Self {
        Self {
            asked: std::sync::atomic::AtomicUsize::new(0),
            sets: label_map(sets),
        }
    }

    fn asked(&self) -> usize {
        self.asked.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl AgentCustomizer for LabellingBuilds {
    async fn customize_build(
        &self,
        _context: &AgentBuildContext,
        _spec: &DurableAgentSpec,
        draft: &mut AgentBuildDraft,
    ) -> Result<(), CustomizerError> {
        self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        for (key, value) in &self.sets {
            draft.labels.insert(key.clone(), value.clone());
        }
        Ok(())
    }
}

/// The labels of `pairs`.
fn label_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// `name` as a roster declares it under `labels`.
fn labelled_member(name: &str, labels: &[(&str, &str)]) -> DurableAgentSpec {
    let mut spec = member(name);
    spec.labels = label_map(labels);
    spec
}

/// The labels Core's roster holds for `identity`'s member.
async fn member_labels(boot: &Boot, identity: &AgentIdentity) -> BTreeMap<String, String> {
    boot.runtime
        .mob_handle()
        .get_member(&member_id(identity))
        .await
        .expect("the roster read answers")
        .expect("the identity has a member")
        .labels
}

/// One boot over `state` whose roster declares alpha under `labels`, with
/// `customizer` as the host's build step.
async fn boot_declaring(
    state: &Path,
    mob_id: &str,
    labels: &[(&str, &str)],
    customizer: &Arc<LabellingBuilds>,
) -> Boot {
    boot(
        state,
        mob_id,
        vec![labelled_member(ALPHA, labels)],
        Wiring {
            customizer: Some(Arc::clone(customizer) as Arc<dyn AgentCustomizer>),
            ..Wiring::default()
        },
    )
    .await
}

/// A roster-declared agent's member follows the labels its declaration names
/// across a restart, with no build composed for it. The roster declares an
/// agent under one group and the runtime stops. The roster then declares the
/// agent under another group and with a label it never carried, and the
/// runtime starts again over the same state. Core's roster holds the
/// declared group and the new label, the two marks of a roster seat are as
/// they were, the agent is on the session and at the generation it had, and
/// the start asked the host's build step for nothing. A third start under
/// the unchanged declaration asks for nothing either and changes nothing,
/// and an edit of the running host's roster is followed at its refresh the
/// same way.
#[tokio::test(flavor = "multi_thread")]
async fn a_declared_agent_s_member_follows_its_changed_labels_after_a_restart() {
    const MOB: &str = "declared-labels-follow";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = AgentIdentity::parse(ALPHA).expect("identity");

    let first_step = Arc::new(LabellingBuilds::default());
    let first = boot_declaring(
        temp.path(),
        MOB,
        &[("group", "Research"), ("team", "Research")],
        &first_step,
    )
    .await;
    let seated = member_labels(&first, &alpha).await;
    assert_eq!(
        (seated.get("group"), seated.get("team")),
        (Some(&"Research".to_string()), Some(&"Research".to_string())),
        "the seat carries the declared labels: {seated:?}"
    );
    assert!(
        seated.contains_key("agent_identity") && seated.contains_key("profile_name"),
        "a roster seat carries its two marks: {seated:?}"
    );
    let session = first.session_of(&alpha).await;
    let generation = first.generation_of(&alpha).await;
    let _ = first.runtime.shutdown().await;

    let moved = [("desk", "north"), ("group", "Field"), ("team", "Field")];
    let mut followed = seated.clone();
    followed.extend(label_map(&moved));
    let step = Arc::new(LabellingBuilds::default());
    let second = boot_declaring(temp.path(), MOB, &moved, &step).await;
    assert_eq!(
        member_labels(&second, &alpha).await,
        followed,
        "the start after the change: the member carries the declared labels and its seat's marks"
    );
    assert_eq!(second.session_of(&alpha).await, session);
    assert_eq!(second.generation_of(&alpha).await, generation);
    assert_eq!(
        step.asked(),
        0,
        "a kept agent's labels are followed with no build composed"
    );
    let _ = second.runtime.shutdown().await;

    let step = Arc::new(LabellingBuilds::default());
    let third = boot_declaring(temp.path(), MOB, &moved, &step).await;
    assert_eq!(
        member_labels(&third, &alpha).await,
        followed,
        "a start with no change changes nothing"
    );
    let later = [("desk", "south"), ("group", "Review"), ("team", "Review")];
    third.roster.upsert(labelled_member(ALPHA, &later));
    let _ = third.context.refresh_desired_topology_tracked().await;
    let mut refreshed = followed.clone();
    refreshed.extend(label_map(&later));
    assert_eq!(
        member_labels(&third, &alpha).await,
        refreshed,
        "an edit of the running host's roster is followed at its refresh"
    );
    assert_eq!(third.session_of(&alpha).await, session);
    assert_eq!(third.generation_of(&alpha).await, generation);
    assert_eq!(
        step.asked(),
        0,
        "neither the start nor the refresh composed a build"
    );
    let _ = third.runtime.shutdown().await;
}

/// A label key the roster declares is the declaration's, also where the
/// host's build step gives it another value. A host whose build step sets
/// another group than its roster declares, and adds a key of its own, seats
/// the agent: the member names the declared group at its first read after
/// the seat and keeps the key only the build step added. It names the same
/// labels after a restart and after a roster refresh of the running host,
/// and neither asks the build step for anything.
#[tokio::test(flavor = "multi_thread")]
async fn a_declared_label_is_the_declaration_s_over_the_build_step_s_value() {
    const MOB: &str = "declared-labels-over-build-step";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = AgentIdentity::parse(ALPHA).expect("identity");
    let declared = [("group", "Research")];
    let build_step = [("built", "yes"), ("group", "Customized")];
    let named = |labels: &BTreeMap<String, String>| {
        (labels.get("group").cloned(), labels.get("built").cloned())
    };
    let as_declared = (Some("Research".to_string()), Some("yes".to_string()));

    let first_step = Arc::new(LabellingBuilds::setting(&build_step));
    let first = boot_declaring(temp.path(), MOB, &declared, &first_step).await;
    assert_eq!(
        named(&member_labels(&first, &alpha).await),
        as_declared,
        "the seat names the declared group and keeps the build step's own key"
    );
    assert!(first_step.asked() > 0, "the seat's build was composed");
    let session = first.session_of(&alpha).await;
    let _ = first.runtime.shutdown().await;

    let second_step = Arc::new(LabellingBuilds::setting(&build_step));
    let second = boot_declaring(temp.path(), MOB, &declared, &second_step).await;
    assert_eq!(
        named(&member_labels(&second, &alpha).await),
        as_declared,
        "after a restart"
    );
    let _ = second.context.refresh_desired_topology_tracked().await;
    assert_eq!(
        named(&member_labels(&second, &alpha).await),
        as_declared,
        "after a roster refresh of the running host"
    );
    assert_eq!(second.session_of(&alpha).await, session);
    assert_eq!(
        second_step.asked(),
        0,
        "neither the start nor the refresh asked the build step for anything"
    );
    let _ = second.runtime.shutdown().await;
}

/// A respawn seats a declared agent again from its roster entry as it
/// stands, on the agent's conversation. The roster stops naming a label
/// between two starts: the member the second start keeps still carries it,
/// since a seat does not record which of its labels the roster named. The
/// agent is then respawned. Its successor is seated with the build the host
/// composes now, so the label the roster stopped naming is gone, and the
/// member names the declared group where the host's build step gives that
/// key another value. The successor is on the agent's session, one
/// generation on.
#[tokio::test(flavor = "multi_thread")]
async fn a_respawn_seats_a_declared_agent_from_its_roster_entry_as_it_stands() {
    const MOB: &str = "declared-labels-respawn";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = AgentIdentity::parse(ALPHA).expect("identity");
    let build_step = [("built", "yes"), ("group", "Customized")];
    let named = |labels: &BTreeMap<String, String>| {
        (
            labels.get("group").cloned(),
            labels.get("team").cloned(),
            labels.get("built").cloned(),
        )
    };
    let text = |value: &str| Some(value.to_string());

    let first_step = Arc::new(LabellingBuilds::setting(&build_step));
    let first = boot_declaring(
        temp.path(),
        MOB,
        &[("group", "Research"), ("team", "Research")],
        &first_step,
    )
    .await;
    assert_eq!(
        named(&member_labels(&first, &alpha).await),
        (text("Research"), text("Research"), text("yes")),
        "the seat names the declared labels and keeps the build step's own key"
    );
    let session = first.session_of(&alpha).await;
    let generation = first.generation_of(&alpha).await;
    let _ = first.runtime.shutdown().await;

    let step = Arc::new(LabellingBuilds::setting(&build_step));
    let second = boot_declaring(temp.path(), MOB, &[("group", "Research")], &step).await;
    assert_eq!(
        named(&member_labels(&second, &alpha).await),
        (text("Research"), text("Research"), text("yes")),
        "a kept member keeps the label its roster entry stopped naming"
    );
    assert_eq!(step.asked(), 0, "the start composed no build");

    // As the gateways compose it: the identity runtime holds the host's
    // build step too, and composes a successor's build with it.
    second
        .identities
        .set_agent_customizer(Some(Arc::clone(&step) as Arc<dyn AgentCustomizer>))
        .await;
    second
        .identities
        .respawn_tracked(&alpha)
        .await
        .expect("the agent respawns");
    assert_eq!(
        named(&member_labels(&second, &alpha).await),
        (text("Research"), None, text("yes")),
        "the successor names the declared group and no longer the label the roster stopped naming"
    );
    assert!(step.asked() > 0, "the successor's build was composed");
    assert_eq!(
        second.session_of(&alpha).await,
        session,
        "the successor is on the agent's session"
    );
    assert_eq!(
        second.generation_of(&alpha).await,
        generation + 1,
        "one generation on"
    );
    let _ = second.runtime.shutdown().await;
}

/// The fresh life of a reset names the declared labels at once. A host
/// whose build step sets another group than its roster declares, and adds
/// a key of its own, resets the agent: the fresh life is seated on a new
/// session with the build the host composes now, and names the declared
/// group and the build step's own key from that seat on, with no roster
/// pass in between.
#[tokio::test(flavor = "multi_thread")]
async fn a_reset_s_fresh_life_names_the_declared_labels_at_once() {
    const MOB: &str = "declared-labels-reset";
    let temp = tempfile::tempdir().expect("temp dir");
    let alpha = AgentIdentity::parse(ALPHA).expect("identity");
    let build_step = [("built", "yes"), ("group", "Customized")];
    let named = |labels: &BTreeMap<String, String>| {
        (labels.get("group").cloned(), labels.get("built").cloned())
    };
    let as_declared = (Some("Research".to_string()), Some("yes".to_string()));

    let step = Arc::new(LabellingBuilds::setting(&build_step));
    let booted = boot_declaring(temp.path(), MOB, &[("group", "Research")], &step).await;
    assert_eq!(named(&member_labels(&booted, &alpha).await), as_declared);
    let session = booted.session_of(&alpha).await;
    let asked = step.asked();

    // As the gateways compose it: the identity runtime holds the host's
    // build step too, and composes a fresh life's build with it.
    booted
        .identities
        .set_agent_customizer(Some(Arc::clone(&step) as Arc<dyn AgentCustomizer>))
        .await;
    booted
        .identities
        .reset_tracked(&alpha)
        .await
        .expect("the agent is reset");
    assert_eq!(
        named(&member_labels(&booted, &alpha).await),
        as_declared,
        "the fresh life names the declared group and keeps the build step's own key"
    );
    assert!(step.asked() > asked, "the fresh life's build was composed");
    assert_ne!(
        booted.session_of(&alpha).await,
        session,
        "the fresh life is on a new session"
    );
    let _ = booted.runtime.shutdown().await;
}
