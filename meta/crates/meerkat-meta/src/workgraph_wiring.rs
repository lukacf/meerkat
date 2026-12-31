//! Wire meerkat's WorkGraph (goals, work items, attention bindings and
//! apply-time attention overlays) into the gateways.
//!
//! A mob profile's `tools.workgraph = true` maps (in `meerkat-mob`) to
//! `override_workgraph = Enable`, but a build with the category enabled and
//! no dispatcher in the agent factory's `default_workgraph_tools` slot is a
//! hard build error on non-wasm surfaces. [`attach_workgraph_tools`] fills
//! that slot from a durable SQLite store; [`attach_workgraph_tools_ephemeral`]
//! is the memory-store variant for non-persistent launches. Both return the
//! realm-scoped [`WorkGraphService`] so the same instance can back the
//! `meta/workgraph/*` RPC surface, mob-runtime attention overlays
//! (`MobBuilder::with_workgraph_service` via `MobBootstrapSpec`), and the
//! schedule host's apply-time overlay injection.
//!
//! The realm id is the mob definition id — mirroring the schedule host's
//! `owner_id` choice. Meerkat hosts refuse to invent a realm, so callers must
//! always pass a real one.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use meerkat::{
    AttentionLedgerHost, AttentionLedgerOptIn, AttentionWitnessPlace, FactoryAgentBuilder,
    MemoryWorkGraphStore, SqliteWorkGraphStore, WorkGraphService, WorkGraphStore,
    WorkGraphToolSurface, WorkNamespace,
};

use crate::workgraph_admission::{
    WorkGraphAdmissionError, WorkGraphAdmissionPermit, WorkGraphAdmissionSlot,
};

/// File name for the durable workgraph store, kept beside the runtime DB so a
/// gateway and a library-mode runtime pointed at the same dir share state.
/// Matches meerkat's `PersistenceBundle` convention.
///
/// Because two PROCESSES may share this file, the duplicate-binding admission
/// guards cannot rely on their per-process gate alone: for SQLite-backed
/// stores the runtime's
/// [`WorkGraphAdmission`](crate::workgraph_admission::WorkGraphAdmission)
/// additionally serializes each
/// check-then-mutate window cross-process through a sidecar lock database
/// ([`WORKGRAPH_ADMISSION_SIDECAR_FILE`](crate::workgraph_admission::WORKGRAPH_ADMISSION_SIDECAR_FILE),
/// created beside this store) — a `BEGIN IMMEDIATE` transaction held for the
/// window's duration. The sidecar is deliberately NOT this store file:
/// holding a write transaction on the real store would deadlock against the
/// service's own writes. Memory-backed runtimes are single-process by
/// construction and keep the in-process gate only.
pub const WORKGRAPH_STORE_FILE: &str = "workgraph.sqlite3";

/// Build a realm-scoped [`WorkGraphService`] over a durable SQLite store
/// under `state_dir`. Returns `None` (with a warning) if the store cannot be
/// opened — the gateway then boots without workgraph rather than failing
/// closed, matching the schedule-tools posture.
#[must_use]
pub fn open_workgraph_service(state_dir: &Path, realm_id: &str) -> Option<WorkGraphService> {
    open_workgraph_service_reporting(state_dir, realm_id).ok()
}

/// [`open_workgraph_service`] with the open failure reported instead of
/// swallowed, so composition sites can record the sanctioned boot-without
/// posture as a health-visible storage-slot degradation (M4) rather than a
/// warn line alone.
///
/// The service is the one of a host that stated nothing: opted out of the
/// attention weighing ledger, with no directory for its continuity witness.
/// A caller that holds what the host's configuration file states opens it
/// with [`open_workgraph_service_for_host`] instead.
pub fn open_workgraph_service_reporting(
    state_dir: &Path,
    realm_id: &str,
) -> Result<WorkGraphService, String> {
    open_workgraph_service_for_host(
        state_dir,
        realm_id,
        &meerkat::WorkGraphAttentionHostKeys::default(),
    )
}

/// The place of the continuity witness of `state_dir`'s WorkGraph store in
/// `directory`: the state directory is the root the witness must lie
/// outside of, and the store's label is the installation's meerkat-level
/// realm id ([`crate::storage_layout::MetaStorageLayout::meerkat_level_realm`]),
/// the same on every start of that state directory.
///
/// A gateway's start and the operator's commands on the same state directory
/// (`meta_gateway storage-declare-restore`, `storage-reconcile-attention`)
/// all build the place here, so they name one witness file. An `Err` is an
/// installation that has no realm id to name (unadopted, or mid-adoption).
/// The directory is not checked here: the store's entry that takes hold of
/// the witness refuses one that is not absolute, is not there, or lies in
/// the state directory.
pub fn attention_continuity_witness_place(
    state_dir: &Path,
    directory: &Path,
) -> Result<AttentionWitnessPlace, String> {
    let layout = crate::storage_layout::MetaStorageLayout::with_injected_roots(
        state_dir.to_path_buf(),
        None,
    );
    let realm = layout.meerkat_level_realm().map_err(|error| {
        format!(
            "the state directory {} names no meerkat-level realm: {error}",
            state_dir.display()
        )
    })?;
    Ok(AttentionWitnessPlace::in_directory(
        directory,
        state_dir,
        realm.as_str(),
    ))
}

/// Why the continuity witness of a state directory's WorkGraph store was
/// not held on a store handle.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum AttentionWitnessHoldRefusal {
    /// The witness has no place: the state directory names no meerkat-level
    /// realm (an unadopted installation, or one mid-adoption). Nothing was
    /// asked of the store.
    NoPlace { detail: String },
    /// The store's entry that takes hold of the witness refused: the
    /// directory is not absolute, is not there, or lies in the state
    /// directory; another holder has the witness open; its lock cannot be
    /// opened; or the handle holds a witness already. `reason` is that
    /// entry's own word, which names no finer kind.
    NotHeld { reason: String },
}

impl AttentionWitnessHoldRefusal {
    /// The refusal's kind, as its serialized form tags it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::NoPlace { .. } => "no_place",
            Self::NotHeld { .. } => "not_held",
        }
    }
}

impl std::fmt::Display for AttentionWitnessHoldRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPlace { detail } => write!(f, "the witness has no place: {detail}"),
            Self::NotHeld { reason } => write!(f, "the witness is not held: {reason}"),
        }
    }
}

/// Take hold of the continuity witness of `state_dir`'s WorkGraph store in
/// `witness_dir` and give it to `store`: what an operator's command does on
/// the handle it opened, with no gateway running, before it declares a
/// restore or reconciles a binding. It opens no store, and writes nothing
/// but the lock beside the witness file (a witness file is written by the
/// ledger's creation and by a declared restore, never by holding). A store
/// handle takes one witness, once; the hold ends when the handle is
/// dropped.
pub fn hold_attention_continuity_witness(
    store: &SqliteWorkGraphStore,
    state_dir: &Path,
    witness_dir: &Path,
) -> Result<(), AttentionWitnessHoldRefusal> {
    let place = attention_continuity_witness_place(state_dir, witness_dir)
        .map_err(|detail| AttentionWitnessHoldRefusal::NoPlace { detail })?;
    place
        .hold_on(store)
        .map_err(|reason| AttentionWitnessHoldRefusal::NotHeld { reason })
}

/// [`open_workgraph_service_reporting`] for a host that holds what its
/// configuration file states about the attention weighing ledger and claims.
///
/// This is the one place a gateway takes up the host's two statements about
/// the attention weighing ledger: the opt-in
/// (`[tools] workgraph_attention_ledger_enabled`, read by
/// [`AttentionLedgerOptIn::from_host_keys`]) and the directory of the
/// continuity witness (`[tools] workgraph_attention_continuity_witness_dir`,
/// placed for this state directory by
/// [`attention_continuity_witness_place`]). `attention` carries these keys
/// and any claim intervals the host configuration file states
/// ([`crate::gateway_composition::load_gateway_host_workgraph_attention`],
/// or the native realm's documents): the typed configuration the gateway's
/// agents are built from does not carry them. The store is opened as for
/// every host: opening hands it nothing. Both are paired with the opened
/// store and
/// put on the returned service
/// ([`WorkGraphService::with_attention_ledger_host`]), from which they reach
/// the places that receive them: the host start step
/// (`run_workgraph_start_steps`, after the realm migration), which gives
/// the store the witness and then the opt-in (a named witness the store
/// refuses fails that step, and with it the launch), and the place a turn
/// start is offered ([`WorkGraphService::attention_ledger_opt_in`]). Nothing
/// here decides anything from either value. A directory whose place cannot be
/// named is logged and the host holds none: an opted-in host then does not
/// start, as one that named no directory (the ledger's step refuses a store
/// that was given no witness).
/// Every other WorkGraph service a Meta host builds carries the same two
/// statements ([`with_host_workgraph_attention`]): the store answers what
/// it keeps.
pub fn open_workgraph_service_for_host(
    state_dir: &Path,
    realm_id: &str,
    attention: &meerkat::WorkGraphAttentionHostKeys,
) -> Result<WorkGraphService, String> {
    Ok(WorkGraphStores::open(state_dir)?.service_for_host(realm_id, Some(state_dir), attention))
}

/// Put what the host states about the attention weighing ledger on a
/// WorkGraph service, whatever store the service was built over: the opt-in
/// and the place of the continuity witness the host named. Apply any
/// default claim lease and staleness threshold independently of the ledger.
///
/// One rule for every WorkGraph service of a Meta host: the host's
/// statement goes with the service, and the STORE answers what it keeps at
/// the host start step (`run_workgraph_start_steps`). A store that keeps
/// an attention ledger (the state directory's own store, and an injected or
/// a storage provider's store that is one of the same kind) takes the
/// opt-in with the witness held, and refuses the start of an opted-in host
/// that named no witness. A store that keeps none (the memory store of an
/// ephemeral launch, any other store) answers `not_taken`, which the
/// service logs as a warning for a host that opted in.
///
/// The witness has a place only where there is a state directory: the
/// place is derived from it ([`attention_continuity_witness_place`]), as
/// for the state directory's own store. A launch with no state directory
/// names none, and a directory whose place cannot be named is logged and
/// the host holds none: an opted-in host over a store that keeps a ledger
/// then does not start.
#[must_use]
pub fn with_host_workgraph_attention(
    service: WorkGraphService,
    state_dir: Option<&Path>,
    attention: &meerkat::WorkGraphAttentionHostKeys,
) -> WorkGraphService {
    let witness_place = match (state_dir, attention.continuity_witness_dir.as_deref()) {
        (Some(state_dir), Some(directory)) => {
            match attention_continuity_witness_place(state_dir, directory) {
                Ok(place) => Some(place),
                Err(error) => {
                    tracing::error!(
                        witness_directory = %directory.display(),
                        error = %error,
                        "the continuity witness of the WorkGraph attention ledger has no place; \
                         nothing is started from the ledger",
                    );
                    None
                }
            }
        }
        (None, Some(directory)) => {
            // Said only for a host that opted in: one that did not never
            // touches the directory it named.
            if attention.ledger_enabled {
                tracing::error!(
                    witness_directory = %directory.display(),
                    "the continuity witness of the WorkGraph attention ledger has no place: \
                     this launch has no state directory to place it for; nothing is started \
                     from the ledger",
                );
            }
            None
        }
        (Some(_) | None, None) => None,
    };
    let host = AttentionLedgerHost::new(AttentionLedgerOptIn::from_host_keys(attention))
        .with_continuity_witness_place(witness_place);
    service
        .with_operational_host_keys(attention)
        .with_attention_ledger_host(host)
}

/// The WorkGraph steps of a runtime's start, in their one order, before any
/// member takes a turn:
///
/// 1. the realm migration
///    ([`crate::workgraph_realm::migrate_member_bindings_to_mob_realms`]),
///    which re-creates member-bound goals and their bindings in the mob
///    realm;
/// 2. the attention ledger's host start step
///    ([`WorkGraphService::run_attention_ledger_host_start`]), which gives
///    the store the host's continuity witness (when the host named a
///    directory for it) and then hands the host's opt-in to the store.
///
/// The order is the point: what the store does at the host start reads the
/// bindings as they stand, so a binding the migration re-creates must exist
/// before it, or a goal that predates the ledger would begin as one created
/// under it. The runtime runs both steps before it creates or loads its
/// mob, so no member is revived before the host holds its witness.
///
/// A failure of the migration is recorded in its report and not raised, as
/// before. A failure of the ledger's step IS raised, and the caller fails
/// its launch on it before any member is revived: an opted-in host that
/// named no witness directory, one whose named witness cannot be held, one
/// whose witness refuses to be enrolled for a new ledger and one over a
/// ledger of a version this release does not know do not start. A ledger
/// that is closed is not a failure (no witness is enrolled for it, or the
/// witness does not carry it, as after a state directory was put back from
/// a copy): the host starts and nothing is started from the ledger until
/// the restore is declared. Which of these a start was is answered typed
/// ([`WorkGraphAttentionLedgerStart`]), kept by the runtime and reported by
/// `meta/capabilities`; it is not read from a log line.
pub(crate) async fn run_workgraph_start_steps(
    service: &WorkGraphService,
    realm_migration: crate::workgraph_realm::WorkGraphRealmMigrationMode,
) -> Result<WorkGraphStartSteps, meerkat::WorkGraphError> {
    let realm_migration =
        crate::workgraph_realm::migrate_member_bindings_to_mob_realms(service, realm_migration)
            .await;
    let outcome = service.run_attention_ledger_host_start().await?;
    Ok(WorkGraphStartSteps {
        realm_migration,
        attention_ledger_start: WorkGraphAttentionLedgerStart::of(
            service.attention_ledger_opt_in(),
            outcome,
        ),
    })
}

/// What the WorkGraph steps of a runtime's start answered: the realm
/// migration's report and how the start left the attention ledger.
#[derive(Debug)]
pub(crate) struct WorkGraphStartSteps {
    pub(crate) realm_migration: crate::workgraph_realm::WorkGraphRealmMigrationReport,
    pub(crate) attention_ledger_start: WorkGraphAttentionLedgerStart,
}

/// How a runtime's start left the attention ledger of its mob's WorkGraph
/// store: the typed answer of the ledger's host start step, set once at the
/// start and never changed after. `meta/capabilities` reports it as
/// `workgraph_attention_ledger_start`, tagged by `outcome`.
///
/// A start that was refused has none: the launch does not exist, and its
/// `meta/init` error is the refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum WorkGraphAttentionLedgerStart {
    /// The host did not opt in to the attention ledger: the step did
    /// nothing, and no attention turn is started by this host.
    NotOptedIn,
    /// The host opted in, its witness is held and carries the ledger:
    /// attention turns start.
    Taken,
    /// The host opted in and goes on with attention turns closed: nothing
    /// is started from the ledger until a restore is declared.
    TakenAttentionTurnsClosed {
        reason: WorkGraphAttentionTurnsClosed,
    },
    /// The host opted in over a store that keeps no attention ledger (the
    /// memory store of an ephemeral launch, a storage provider's store): no
    /// ledger is made and no attention turn is started from one.
    NotTaken,
    /// The host opted in and the store answered its start with an outcome
    /// this build does not know. Nothing is read into it: it is neither
    /// taken nor not taken, and it is reported under a word of its own.
    OutcomeNotKnown,
}

/// Why a host that opted in goes on with attention turns closed: the
/// ledger's own reason, by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorkGraphAttentionTurnsClosed {
    /// The ledger exists and no continuity witness is enrolled for it.
    LedgerExistsClosed,
    /// The store held rows of an earlier ledger whose head was lost, and
    /// the head was made anew, closed, at this start.
    LedgerCreatedClosedOverEarlierRows,
    /// A witness is enrolled for the ledger and does not carry it now (a
    /// state directory put back from a copy, a witness file that is gone).
    ContinuityNotCarried,
    /// The witness carries the ledger and the store was written past the
    /// ledger by a writer that knows no ledger (an earlier build, or a store
    /// object that holds no witness). Nothing starts until a restore is
    /// declared.
    StoreWrittenPastTheLedger,
    /// The store named a reason this build does not know. Attention turns
    /// are closed all the same: an answer that is not understood is never
    /// read as taken.
    ReasonNotKnown,
}

impl WorkGraphAttentionLedgerStart {
    /// The store's answer to the host start step, for a host with this
    /// opt-in. Every reason this build knows is named with its word; a
    /// reason it does not know stays closed, under a word of its own.
    fn of(opt_in: AttentionLedgerOptIn, outcome: meerkat::AttentionLedgerHostStartOutcome) -> Self {
        use meerkat::AttentionLedgerHostStartOutcome as Outcome;
        use meerkat::AttentionTurnsClosed as Closed;
        if !opt_in.is_opted_in() {
            return Self::NotOptedIn;
        }
        match outcome {
            Outcome::NotTaken => Self::NotTaken,
            Outcome::Taken => Self::Taken,
            Outcome::TakenAttentionTurnsClosed { reason } => Self::TakenAttentionTurnsClosed {
                reason: match reason {
                    Closed::LedgerExistsClosed => WorkGraphAttentionTurnsClosed::LedgerExistsClosed,
                    Closed::LedgerCreatedClosedOverEarlierRows => {
                        WorkGraphAttentionTurnsClosed::LedgerCreatedClosedOverEarlierRows
                    }
                    Closed::ContinuityNotCarried => {
                        WorkGraphAttentionTurnsClosed::ContinuityNotCarried
                    }
                    Closed::StoreWrittenPastTheLedger => {
                        WorkGraphAttentionTurnsClosed::StoreWrittenPastTheLedger
                    }
                    // The store's reasons may grow. A reason this build
                    // does not know is closed, never taken.
                    #[allow(unreachable_patterns)]
                    _ => WorkGraphAttentionTurnsClosed::ReasonNotKnown,
                },
            },
            // The store's outcomes may grow. An outcome this build does not
            // know is reported as not known, never as another outcome.
            #[allow(unreachable_patterns)]
            _ => Self::OutcomeNotKnown,
        }
    }
}

/// The two stores of one WorkGraph: the graph's own store, and the store of
/// the responsibility register kept in that same graph (unstable, as the
/// register is in Meerkat).
///
/// A host that offers the register's tools to its members
/// ([`MobBootstrapSpec::with_member_work_register_tools`](crate::MobBootstrapSpec::with_member_work_register_tools))
/// must give the register store of the very graph its WorkGraph service
/// reads: the register reads the work an input stands on from its own graph,
/// inside the commit. Opening both through this value is what keeps them
/// one graph; nothing downstream can check it.
#[derive(Clone)]
#[non_exhaustive]
pub struct WorkGraphStores {
    graph: Arc<dyn WorkGraphStore>,
    register: RegisterBackend,
}

#[derive(Clone)]
enum RegisterBackend {
    Durable(Arc<SqliteWorkGraphStore>),
    Ephemeral(Arc<meerkat::MemoryWorkRegisterStore>),
}

impl WorkGraphStores {
    /// The durable stores under `state_dir`: one SQLite file
    /// ([`WORKGRAPH_STORE_FILE`]) that holds the graph and the register.
    /// The open failure is reported, not swallowed (see
    /// [`open_workgraph_service_reporting`]).
    pub fn open(state_dir: &Path) -> Result<Self, String> {
        let path = state_dir.join(WORKGRAPH_STORE_FILE);
        match SqliteWorkGraphStore::open(&path) {
            Ok(store) => {
                let store = Arc::new(store);
                Ok(Self {
                    graph: Arc::clone(&store) as Arc<dyn WorkGraphStore>,
                    register: RegisterBackend::Durable(store),
                })
            }
            Err(error) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %error,
                    "failed to open workgraph store; workgraph disabled for this gateway",
                );
                Err(format!("{}: {error}", path.display()))
            }
        }
    }

    /// In-memory stores, for a launch that keeps nothing: the register
    /// store is made beside the graph's.
    #[must_use]
    pub fn ephemeral() -> Self {
        let graph = Arc::new(MemoryWorkGraphStore::new());
        Self {
            register: RegisterBackend::Ephemeral(Arc::new(
                meerkat::MemoryWorkRegisterStore::beside(Arc::clone(&graph)),
            )),
            graph,
        }
    }

    /// The WorkGraph service of the mob `mob_id` over the graph's store, in
    /// Meerkat's canonical mob realm (the scope every
    /// `*_workgraph_service` function of this module gives).
    #[must_use]
    pub fn service(&self, mob_id: &str) -> WorkGraphService {
        scoped_workgraph_service(Arc::clone(&self.graph), mob_id)
    }

    /// Scope this graph to the mob with the launch's attention and claim settings.
    /// The register store stays paired with exactly this graph.
    #[must_use]
    pub fn service_for_host(
        &self,
        mob_id: &str,
        state_dir: Option<&Path>,
        attention: &meerkat::WorkGraphAttentionHostKeys,
    ) -> WorkGraphService {
        with_host_workgraph_attention(self.service(mob_id), state_dir, attention)
    }

    /// The WorkGraph service of the mob `mob_id` over the graph's store,
    /// with its tool surface attached to `builder`: what
    /// [`attach_workgraph_tools_reporting`] and
    /// [`attach_workgraph_tools_ephemeral`] give, for a host that keeps the
    /// stores to hand the register's on
    /// ([`MobBootstrapSpec::with_member_work_register_tools`](crate::MobBootstrapSpec::with_member_work_register_tools)).
    /// The returned slot carries the obligation [`install_workgraph_tools`]
    /// states.
    pub fn attach(
        &self,
        builder: &FactoryAgentBuilder,
        mob_id: &str,
    ) -> (WorkGraphService, WorkGraphAdmissionSlot) {
        let service = self.service(mob_id);
        let slot = install_workgraph_tools(builder, &service);
        (service, slot)
    }

    /// The graph's own store.
    #[must_use]
    pub fn graph(&self) -> Arc<dyn WorkGraphStore> {
        Arc::clone(&self.graph)
    }

    /// The store of the register kept in this graph.
    #[must_use]
    pub fn register(&self) -> Arc<dyn meerkat::WorkRegisterStore> {
        match &self.register {
            RegisterBackend::Durable(store) => store.clone(),
            RegisterBackend::Ephemeral(store) => store.clone(),
        }
    }

    /// Take the register for one gateway launch. Only an authoritative
    /// launch with an enabled register surface may enroll a durable writer.
    /// A copy may have lost a withdrawal or spend. Withhold current reads
    /// too if the independent witness cannot establish continuity.
    #[must_use]
    pub fn gateway_register(
        &self,
        authority: crate::mob_composition_manifest::CompositionAuthority,
        member_tools: bool,
        state_dir: &Path,
    ) -> Option<Arc<dyn meerkat::WorkRegisterStore>> {
        self.gateway_register_in(authority, member_tools, state_dir, || {
            std::env::var_os("META_WORK_REGISTER_WITNESS_DIR")
                .map(PathBuf::from)
                .or_else(|| {
                    crate::storage_layout::default_gateway_home()
                        .ok()
                        .map(|home| home.join("work-register-witnesses"))
                })
        })
    }

    fn gateway_register_in(
        &self,
        authority: crate::mob_composition_manifest::CompositionAuthority,
        member_tools: bool,
        state_dir: &Path,
        directory: impl FnOnce() -> Option<PathBuf>,
    ) -> Option<Arc<dyn meerkat::WorkRegisterStore>> {
        if !authority.speaks_for_composition()
            || !(member_tools || crate::console_work_grants::configured())
        {
            return None;
        }
        if let RegisterBackend::Durable(store) = &self.register
            && directory()
                .and_then(|dir| register_witness_path(store.path(), state_dir, &dir))
                .is_none_or(|path| store.claim_register_writer(path).is_err())
        {
            tracing::warn!(
                "work register unavailable: cannot establish continuity with its independent \
                 witness; check META_WORK_REGISTER_WITNESS_DIR and the active writer"
            );
            return None;
        }
        Some(self.register())
    }
}

/// Keep one file per physical database across gateway restarts. An explicit
/// WorkGraph directory can be outside the gateway's own state directory.
/// The witness must survive a restore of either directory.
fn register_witness_path(database: &Path, state: &Path, directory: &Path) -> Option<PathBuf> {
    use crate::storage_layout::canonicalize_storage_root;
    use sha2::{Digest, Sha256};

    if !directory.is_absolute() {
        return None;
    }
    let database = database.canonicalize().ok()?;
    let graph_dir = database.parent()?;
    let state = canonicalize_storage_root(state).ok()?;
    let independent = |dir: &Path| !dir.starts_with(&state) && !dir.starts_with(graph_dir);
    let directory = canonicalize_storage_root(directory).ok()?;
    if !independent(&directory) {
        return None;
    }
    std::fs::create_dir_all(&directory).ok()?;
    let directory = directory.canonicalize().ok()?;
    if !independent(&directory) {
        return None;
    }
    let id = Sha256::digest(database.as_os_str().as_encoded_bytes());
    Some(directory.join(format!("{id:x}.witness")))
}

/// The register store a launch hands on for its members' register tools
/// ([`MobBootstrapSpec::with_member_work_register_tools`](crate::MobBootstrapSpec::with_member_work_register_tools)):
/// `store` where the host turned the tools on, none where it did not.
///
/// A launch whose host turned them on and that has no WorkGraph to keep the
/// register in (`store` is `None`: its WorkGraph store did not open, or the
/// launch composed none) offers its members no register tool. One warning
/// names the option then, so the missing tools are not silent.
#[must_use]
pub fn member_work_register_store(
    turned_on: bool,
    store: Option<Arc<dyn meerkat::WorkRegisterStore>>,
) -> Option<Arc<dyn meerkat::WorkRegisterStore>> {
    if !turned_on {
        return None;
    }
    if store.is_none() {
        tracing::warn!(
            "work_register_tools is on and this launch has no WorkGraph to keep the register \
             in: its members are offered no register tool"
        );
    }
    store
}

/// Build a realm-scoped [`WorkGraphService`] over an in-memory store, for
/// non-persistent launches. Tools stay profile-gated, so nothing changes for
/// members that do not opt in.
#[must_use]
pub fn ephemeral_workgraph_service(realm_id: &str) -> WorkGraphService {
    scoped_workgraph_service(Arc::new(MemoryWorkGraphStore::new()), realm_id)
}

/// Scope a WorkGraph service to a mob, using meerkat's CANONICAL mob realm.
///
/// The parameter is a MOB ID, not a raw realm. `meerkat_core::mob_realm_id`
/// renders it as `mob.<mob_id>`, which is the same realm meerkat derives for
/// every member it builds for that mob (`meerkat-mob/src/build.rs`).
///
/// This matters because 0.8.22 validates the two against each other: a
/// WorkGraph namespace grant whose realm differs from the member's build realm
/// is a typed build refusal ("WorkGraph namespace grant realm '..' does not
/// match build realm '..'"). Meta previously scoped the workgraph with the
/// BARE mob id while every other realm-scoped thing for the same mob used
/// `mob.<id>`, so the two could never agree and any member declaring workgraph
/// tools failed to build. Deriving from one helper is what keeps them equal;
/// do not reintroduce a second spelling of "the realm for this mob".
///
/// If the canonical realm cannot be formed the raw id is used, which lets
/// meerkat's own validation produce its typed error naming BOTH realms rather
/// than this function inventing a worse one.
pub(crate) fn scoped_workgraph_service(
    store: Arc<dyn WorkGraphStore>,
    mob_id: &str,
) -> WorkGraphService {
    let realm = match meerkat_core::mob_realm_id(mob_id) {
        Ok(realm) => realm.as_str().to_string(),
        Err(error) => {
            tracing::error!(
                mob_id,
                %error,
                "could not form the canonical mob realm; workgraph scope falls back to the raw \
                 mob id and member builds declaring workgraph tools will be refused upstream"
            );
            mob_id.to_string()
        }
    };
    WorkGraphService::with_scope(store, realm, WorkNamespace::default())
}

/// Fill `builder`'s default workgraph-tools slot with the full
/// [`WorkGraphToolSurface`] over `service`. After this, any member whose
/// profile resolves workgraph tools on (`tools.workgraph = true`) is built
/// with the `workgraph_*` surface. Call on the `FactoryAgentBuilder` BEFORE
/// it is consumed into a session service (the slot is interior-mutable, but
/// attaching up front matches the schedule-tools wiring).
///
/// Returns the dispatcher's late-bound [`WorkGraphAdmissionSlot`]. Register
/// it on the bootstrap spec
/// ([`MobBootstrapSpec::with_workgraph_admission_slot`](crate::MobBootstrapSpec::with_workgraph_admission_slot))
/// so `MobRuntime::bootstrap` fills it with the runtime-wide admission —
/// otherwise the agent tool plane's `workgraph_attention_reassign` skips the
/// duplicate-binding guard the RPC surfaces enforce.
pub fn install_workgraph_tools(
    builder: &FactoryAgentBuilder,
    service: &WorkGraphService,
) -> WorkGraphAdmissionSlot {
    let tools = ScopePinnedWorkGraphTools::new(service);
    let slot = tools.admission_slot();
    meerkat::surface::set_default_workgraph_tools(builder, Some(Arc::new(tools)));
    // 0.8.16 item 6 / 0.8.22 port requirement. Since 0.8.22 meerkat REFUSES to
    // build any agent whose WorkGraph tools are enabled without a host-issued
    // namespace grant (`meerkat/src/factory.rs`, "WorkGraph tools enabled
    // without a host-issued namespace grant"). Without this line every member
    // that declares workgraph tools fails to build on create, and on resume
    // degrades the identity rather than failing cleanly.
    //
    // The grant is taken from the SERVICE rather than reconstructed from a
    // realm id and a namespace we happen to have nearby, so the grant and the
    // scope the tools are pinned to cannot drift apart: `ScopePinnedWorkGraphTools`
    // above pins every call to this same service's realm+namespace, and a
    // grant naming a different scope would authorise something the tools can
    // never address. One value, one source - that is the whole point of item
    // 6's "mechanism owns scope, agents don't wander realms".
    meerkat::surface::set_default_workgraph_namespace_grant(
        builder,
        Some(service.namespace_grant().clone()),
    );
    slot
}

/// Pin every `workgraph_*` tool call to the service's realm + namespace.
///
/// The upstream tool schema exposes `realm_id`/`namespace` as free parameters
/// and models DO fill them with plausible inventions (live-fire: an agent
/// passed `realm_id = "default", namespace = "<mob id>"` — the exact inverse
/// of the service scope), which strands the work outside every operator
/// surface: the RPC snapshot reads the pinned scope, and CAS actions against
/// the invented scope NotFound. In meta one runtime is one realm (the mob
/// definition id) and one namespace: mechanism owns scope, agents don't
/// wander realms. Pinning uniformly on reads AND writes keeps the agent's
/// view self-consistent whatever values it invents.
///
/// Both dispatch entry points are overridden: the trait-default
/// `dispatch_with_context` funnels through `dispatch`, which would DROP the
/// `ToolDispatchContext` carrying the attention-projection witness
/// (`WORKGRAPH_ATTENTION_DISPATCH_CONTEXT_KEY`) — silently bypassing every
/// attention-scoped enforcement in the inner surface and permanently denying
/// `workgraph_policy_escalate`/`workgraph_attention_reassign` to
/// legitimately-delegated agents.
///
/// Round-3 finding R1: `workgraph_attention_reassign` mints an Active
/// binding on the NEW target, so a coordinate-mode member could land a second
/// occupying binding on an occupied member where an ABAC-granted operator on
/// the RPC surface is refused, and could race the RPC guards. Upstream ask 25
/// closes the exact-key Active/Active half of that in the store
/// (`active_target_occupant_tx`), but not the paused, cross-spelling or
/// session-identity-alias cases, and an admitted duplicate is no longer the
/// hard `MultipleActiveBindings` failure it once was - the turn overlay
/// arbitrates newest-binding-wins and silently starves the loser's goal (see
/// [`crate::workgraph_admission`]'s module docs for the full subsumption
/// split). Both dispatch paths therefore intercept the reassign: when the
/// late-bound [`WorkGraphAdmissionSlot`] is filled (by
/// `MobRuntime::bootstrap` — the wrapper is constructed before the mob
/// exists), the call holds the runtime-wide admission across the forward
/// and runs the same occupancy check as the RPC arms; when unfilled
/// (non-mob embedder) it forwards as before.
///
/// Round-4 Q3: the admission is taken only for a reassign that CARRIES the
/// attention-projection witness. Upstream requires the witness on both
/// dispatch entry points — the trait `dispatch` funnels into
/// `dispatch_with_context` with a default (witness-less) context, and a
/// missing projection is an immediate `access_denied` for
/// `workgraph_attention_reassign` before any store access (meerkat 0.8.22,
/// meerkat-workgraph/src/tool_surface.rs; `WorkGraphToolSurface::new` bakes
/// in no projection). A witness-less reassign therefore forwards directly
/// into that cheap upstream denial instead of queueing on the global gate +
/// cross-process sidecar (up to its 30s busy timeout) — otherwise a
/// retry-looping model plus a wedged co-process would stall every operator
/// binding mutation behind calls that can never succeed.
///
/// Round-4 Q2: an admitted reassign whose session target resolves to a
/// roster member is forwarded with the target lowered to the member's owner
/// form — the same normalize-at-write rule as the RPC arms (see
/// [`crate::workgraph_admission`]'s module docs), so tool-plane writes never
/// mint the session-form member rows that are alias-blind cross-process.
/// Round-6: "session target" includes a session spelled as an owner key
/// (`owner_key.kind == "session"`), which canonicalizes through the same
/// path instead of reaching the store verbatim.
struct ScopePinnedWorkGraphTools {
    inner: Arc<dyn meerkat_core::AgentToolDispatcher>,
    service: WorkGraphService,
    admission: WorkGraphAdmissionSlot,
    realm_id: String,
    namespace: String,
    plane: ToolPlane,
    /// The mob of the member whose build carries these tools, where the
    /// build names one: an offer of that member to an agent key that holds
    /// a name alone names a member of this mob
    /// ([`offer_with_the_acceptor_by_member_id`]). `None` for the factory
    /// default, and for a build that names no mob.
    mob_id: Option<meerkat_mob::MobId>,
}

/// Whose WorkGraph tools a [`ScopePinnedWorkGraphTools`] stands in front of.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolPlane {
    /// The agent factory's default slot: the tools of a build that carries
    /// none of its own. Every call is pinned to the service's scope, and an
    /// unfilled admission slot (an embedder without a mob) forwards.
    FactoryDefault,
    /// The tools a mob member's build carries
    /// ([`MemberWorkGraphTools`]). Every call is guarded and forwarded with
    /// the bytes it was made with, and a call that names another realm or
    /// namespace meets the inner surface's own refusal after the guard.
    /// Two calls are forwarded rewritten, each in one argument: an admitted
    /// reassign whose target is a member's session (lowered to the
    /// member's owner form), and an offer whose acceptor names a member by
    /// its name (named by member id). The admission belongs to the
    /// member's mob runtime, so a guarded call that arrives before the
    /// runtime filled it is refused, never forwarded unguarded.
    Member,
}

/// The subset of the upstream `workgraph_attention_reassign` tool schema the
/// admission guard needs (meerkat 0.8.22, meerkat-workgraph/src/tools.rs
/// `attention_reassign_schema`: `binding_id`, `expected_revision`, `target`
/// all required; `target` is the tagged session/owner `GoalAttentionTarget`).
#[derive(serde::Deserialize)]
struct ReassignAdmissionArgs {
    binding_id: meerkat::WorkAttentionBindingId,
    target: meerkat::GoalAttentionTarget,
}

/// The part of the upstream `workgraph_policy_escalate` tool schema the
/// private-member refusal reads: the completion policy it escalates to
/// (meerkat-workgraph/src/tools.rs `policy_escalate_schema`).
#[derive(serde::Deserialize)]
struct EscalateAdmissionArgs {
    completion_policy: meerkat::WorkCompletionPolicy,
}

impl ScopePinnedWorkGraphTools {
    fn new(service: &WorkGraphService) -> Self {
        Self {
            inner: Arc::new(WorkGraphToolSurface::new(service.clone())),
            service: service.clone(),
            admission: Arc::new(std::sync::RwLock::new(None)),
            realm_id: service.default_realm_id().to_string(),
            namespace: service.default_namespace().as_str().to_string(),
            plane: ToolPlane::FactoryDefault,
            mob_id: None,
        }
    }

    /// `tools`, the WorkGraph tools a member build of a mob carries, behind
    /// the admission of that mob's runtime. `service` is the mob's scoped
    /// service, which the occupancy check reads; the calls themselves go to
    /// `tools`, so whatever the member's own surface answers it still
    /// answers. `mob_id` is the mob the build names for its member, where
    /// it names one.
    fn over_member_tools(
        tools: Arc<dyn meerkat_core::AgentToolDispatcher>,
        service: &WorkGraphService,
        admission: WorkGraphAdmissionSlot,
        mob_id: Option<meerkat_mob::MobId>,
    ) -> Self {
        Self {
            inner: tools,
            service: service.clone(),
            admission,
            realm_id: service.default_realm_id().to_string(),
            namespace: service.default_namespace().as_str().to_string(),
            plane: ToolPlane::Member,
            mob_id,
        }
    }

    fn admission_slot(&self) -> WorkGraphAdmissionSlot {
        Arc::clone(&self.admission)
    }

    /// The admission a guarded call (`name`) is checked by. `Ok(None)`
    /// means no guard applies and the call forwards: the factory default's
    /// unfilled slot. A member's tools never forward a guarded call
    /// unguarded: an unfilled slot there refuses the call.
    fn admission_for(
        &self,
        name: &str,
    ) -> Result<Option<Arc<crate::workgraph_admission::WorkGraphAdmission>>, meerkat_core::ToolError>
    {
        let admission = self
            .admission
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        match (admission, self.plane) {
            (Some(admission), _) => Ok(Some(admission)),
            (None, ToolPlane::FactoryDefault) => Ok(None),
            (None, ToolPlane::Member) => Err(meerkat_core::ToolError::execution_failed(format!(
                "{name} admission check failed: the mob runtime's WorkGraph admission is not \
                 bound; call again once the runtime is up"
            ))),
        }
    }

    /// Guard a `workgraph_attention_reassign` before it reaches the inner
    /// surface: hold the runtime-wide admission and run the occupancy check
    /// on the parsed target. Returns the permit to hold across the forwarded
    /// dispatch — so a racing RPC `goal/create` on the same target cannot
    /// slip between check and mutate — plus the arguments to forward: for an
    /// admitted reassign whose session target addresses a roster member,
    /// the target is rewritten to the member's owner form (normalize at
    /// write, as on the RPC arms); every other call forwards `pinned`
    /// unchanged. A `None` permit means no guard applies: not a reassign, a
    /// witness-less reassign (upstream denies it before any store access on
    /// both entry points — see the struct docs — so taking the global
    /// admission would only let doomed calls stall real mutations), or an
    /// unfilled slot (a non-mob embedder, which forwards exactly as before
    /// the guard existed). A target of this mob's member form that names no
    /// member the tools may bind (a member private to a person, or a name
    /// no member holds) is refused before the admission is taken, with one
    /// answer for both ([`no_bindable_member_denial`]), and so is a
    /// witnessed `workgraph_policy_escalate` whose supervisor key names one
    /// ([`Self::admit_escalation`]).
    ///
    /// An offer takes no permit. Only explicit local agent keys use
    /// [`offer_with_the_acceptor_by_member_id`]. Core binds typed member
    /// addresses to the offering actor's mob.
    async fn admit(
        &self,
        name: &str,
        pinned: Box<serde_json::value::RawValue>,
        witnessed: bool,
    ) -> Result<
        (
            Option<WorkGraphAdmissionPermit>,
            Box<serde_json::value::RawValue>,
        ),
        meerkat_core::ToolError,
    > {
        if name == "workgraph_policy_escalate" && witnessed {
            return self.admit_escalation(name, pinned).await;
        }
        if name == ORDER_OFFER_TOOL {
            // No admission is taken and nothing is judged here: the
            // acceptor is named by member id, and the inner surface decides
            // the offer as it decides one that named the member id.
            let offer = offer_with_the_acceptor_by_member_id(self.mob_id.as_ref(), name, pinned)?;
            return Ok((None, offer));
        }
        if name != "workgraph_attention_reassign" || !witnessed {
            return Ok((None, pinned));
        }
        let Some(admission) = self.admission_for(name)? else {
            return Ok((None, pinned));
        };
        let args: ReassignAdmissionArgs = serde_json::from_str(pinned.get()).map_err(|error| {
            meerkat_core::ToolError::invalid_arguments(
                name,
                format!("invalid workgraph_attention_reassign arguments: {error}"),
            )
        })?;
        let target = admission
            .lower_member_session_target(args.target.clone())
            .await
            .map_err(|error| admission_tool_error(name, error))?;
        // A key of this mob's member form that names no member the tools may
        // bind (a member private to a person, or a name no member holds)
        // takes no binding, in any form of the target, with one answer for
        // both.
        if admission
            .names_no_bindable_member(&target)
            .await
            .map_err(|error| admission_tool_error(name, error))?
        {
            return Err(no_bindable_member_denial(name));
        }
        let permit = admission
            .acquire()
            .await
            .map_err(|error| admission_tool_error(name, error))?;
        // The pinned args force the service's default namespace, so the
        // occupancy check reads the same (default-namespace) binding set the
        // RPC guards do.
        admission
            .check_target_free(
                &self.service,
                None,
                &target.to_attention_target(),
                Some(&args.binding_id),
                "reassigning this binding onto the same target",
            )
            .await
            .map_err(|error| admission_tool_error(name, error))?;
        let forwarded = if target == args.target {
            pinned
        } else {
            let mut value: serde_json::Value =
                serde_json::from_str(pinned.get()).map_err(|error| {
                    meerkat_core::ToolError::invalid_arguments(
                        name,
                        format!("invalid workgraph_attention_reassign arguments: {error}"),
                    )
                })?;
            value["target"] = serde_json::json!(target);
            serde_json::value::RawValue::from_string(value.to_string()).map_err(|error| {
                meerkat_core::ToolError::invalid_arguments(
                    name,
                    format!("failed to encode normalized reassign target: {error}"),
                )
            })?
        };
        Ok((Some(permit), forwarded))
    }

    /// Guard a witnessed `workgraph_policy_escalate`: a supervisor key of
    /// this mob's member form that names no member the tools may bind (a
    /// member private to a person, or a name no member holds), in any form
    /// of the key, is refused with the one denial; every other
    /// escalation forwards unchanged. It binds no attention target, so no
    /// admission permit is taken; an unfilled slot forwards as before.
    async fn admit_escalation(
        &self,
        name: &str,
        pinned: Box<serde_json::value::RawValue>,
    ) -> Result<
        (
            Option<WorkGraphAdmissionPermit>,
            Box<serde_json::value::RawValue>,
        ),
        meerkat_core::ToolError,
    > {
        let Some(admission) = self.admission_for(name)? else {
            return Ok((None, pinned));
        };
        let args: EscalateAdmissionArgs = serde_json::from_str(pinned.get()).map_err(|error| {
            meerkat_core::ToolError::invalid_arguments(
                name,
                format!("invalid workgraph_policy_escalate arguments: {error}"),
            )
        })?;
        if let meerkat::WorkCompletionPolicy::Supervisor { owner_key } = args.completion_policy {
            let supervisor = admission
                .lower_member_session_target(meerkat::GoalAttentionTarget::Owner { owner_key })
                .await
                .map_err(|error| admission_tool_error(name, error))?;
            if admission
                .names_no_bindable_member(&supervisor)
                .await
                .map_err(|error| admission_tool_error(name, error))?
            {
                return Err(no_bindable_member_denial(name));
            }
        }
        Ok((None, pinned))
    }

    /// The arguments a `workgraph_*` call is guarded and forwarded with;
    /// `None` means the call is of another tool and is forwarded as it was
    /// made. On a member's tools ([`ToolPlane::Member`]) every
    /// `workgraph_*` call is guarded with the bytes it was made with,
    /// whatever scope they spell: the guard must not depend on a reading of
    /// the scope arguments that the inner surface may not share, and a call
    /// that names another scope still meets the inner surface's refusal
    /// after the guard. The factory default re-encodes every `workgraph_*`
    /// call with the service scope pinned.
    fn pin_args(
        &self,
        call: &meerkat_core::types::ToolCallView<'_>,
    ) -> Result<Option<Box<serde_json::value::RawValue>>, meerkat_core::ToolError> {
        if !call.name.starts_with("workgraph_") {
            return Ok(None);
        }
        if self.plane == ToolPlane::Member {
            return Ok(Some(call.args.to_owned()));
        }
        let mut args: serde_json::Value =
            serde_json::from_str(call.args.get()).map_err(|error| {
                meerkat_core::ToolError::invalid_arguments(
                    call.name,
                    format!("invalid workgraph tool-call arguments JSON: {error}"),
                )
            })?;
        if let Some(object) = args.as_object_mut() {
            object.insert(
                "realm_id".to_string(),
                serde_json::Value::String(self.realm_id.clone()),
            );
            object.insert(
                "namespace".to_string(),
                serde_json::Value::String(self.namespace.clone()),
            );
            // A pinned namespace makes cross-namespace reads meaningless.
            object.remove("all_namespaces");
        }
        serde_json::value::RawValue::from_string(args.to_string())
            .map(Some)
            .map_err(|error| {
                meerkat_core::ToolError::invalid_arguments(
                    call.name,
                    format!("failed to encode pinned workgraph arguments: {error}"),
                )
            })
    }
}

/// The code of the tool plane's one denial for a key of the mob's member
/// form that names no member WorkGraph work may be bound to.
const NO_BINDABLE_MEMBER_DENIAL: &str = "workgraph_member_not_bindable";

/// The stock tool a member offers a work order with.
const ORDER_OFFER_TOOL: &str = "workgraph_order_offer";

/// Normalize only an explicit local agent key, as the RPC door does
/// ([`crate::rpc::work_order_methods::acceptor_by_member_id`]). A bare
/// agent key takes the mob from the build. Forward all other forms byte
/// for byte. Core resolves `member_id` and `identity` using the bound
/// actor and rejects malformed offers.
fn offer_with_the_acceptor_by_member_id(
    mob: Option<&meerkat_mob::MobId>,
    name: &str,
    pinned: Box<serde_json::value::RawValue>,
) -> Result<Box<serde_json::value::RawValue>, meerkat_core::ToolError> {
    let Ok(mut args) = serde_json::from_str::<serde_json::Value>(pinned.get()) else {
        return Ok(pinned);
    };
    let Some(acceptor) = args
        .get("acceptor")
        .and_then(|acceptor| crate::rpc::work_order_methods::acceptor_by_member_id(mob, acceptor))
    else {
        return Ok(pinned);
    };
    args["acceptor"] = acceptor;
    serde_json::value::RawValue::from_string(args.to_string()).map_err(|error| {
        meerkat_core::ToolError::invalid_arguments(
            name,
            format!("failed to encode the offer with its acceptor named by member id: {error}"),
        )
    })
}

/// The tool plane's answer for a target or supervisor key of this mob's
/// member form that names no member it may bind: a name no member holds
/// and a member private to a person get this one denial, with the same
/// words and no data about any member, so the answer does not tell a
/// hidden name from a free one
/// ([`crate::workgraph_admission::WorkGraphAdmission::names_no_bindable_member`]).
fn no_bindable_member_denial(name: &str) -> meerkat_core::ToolError {
    meerkat_core::ToolError::policy_denied(meerkat_core::ToolConsequenceDenial::new(
        NO_BINDABLE_MEMBER_DENIAL,
        format!(
            "{name} refused: the key names no member of this mob that WorkGraph work may be \
             bound to or that may supervise it"
        ),
    ))
}

/// Project an admission refusal onto the tool plane. The occupancy conflict
/// keeps the RPC surface's `workgraph_conflict` vocabulary in structured
/// data and names the occupying binding plus the way out in the message, so
/// the agent can act on it (close or reassign the occupant) instead of
/// retrying a call that can never succeed.
fn admission_tool_error(name: &str, error: WorkGraphAdmissionError) -> meerkat_core::ToolError {
    match error {
        WorkGraphAdmissionError::Occupied { detail } => {
            meerkat_core::ToolError::execution_failed_with_data(
                format!("workgraph conflict: {detail}"),
                serde_json::json!({
                    "kind": "workgraph_conflict",
                    "detail": detail,
                }),
            )
        }
        WorkGraphAdmissionError::Service(error) => meerkat_core::ToolError::execution_failed(
            format!("{name} admission check failed: {error}"),
        ),
        WorkGraphAdmissionError::Lock(detail) => meerkat_core::ToolError::execution_failed(
            format!("{name} admission lock failed: {detail}"),
        ),
        // A private member is answered on the tool plane only by the one
        // denial of a key it may not bind ([`no_bindable_member_denial`]).
        WorkGraphAdmissionError::PrivateMember { .. } => no_bindable_member_denial(name),
        WorkGraphAdmissionError::MemberUnreadable { member, detail } => {
            meerkat_core::ToolError::execution_failed(format!(
                "{name} admission check failed: the target member '{member}' could not be read: \
                 {detail}"
            ))
        }
    }
}

#[async_trait::async_trait]
impl meerkat_core::AgentToolDispatcher for ScopePinnedWorkGraphTools {
    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        self.inner.tools()
    }

    /// Forward the inner surface's catalog declarations verbatim.
    ///
    /// This wrapper pins dispatch ARGUMENTS and guards reassign admission; it
    /// deliberately does not narrow the surface, and `tools()` above already
    /// forwards unchanged. Leaving these two on the trait defaults silently
    /// downgraded the composed dispatcher to `exact_catalog: false` with an
    /// EMPTY catalog, which is not a conservative choice - it is a different
    /// surface than the one being wrapped.
    ///
    /// Both flags are load-bearing, not decorative. `AgentBuilder` only fills
    /// `deferred_tool_names` when `exact_catalog` holds AND
    /// (`may_require_catalog_control_plane` or a Control-plane entry exists)
    /// AND the catalog mode is `Deferred`. The inner surface declares both and
    /// mints `session_deferred` entries with WorkGraph provenance for
    /// `workgraph_attention_reassign` and `workgraph_policy_escalate`. Dropping
    /// them left the deferred set empty while an attention overlay still
    /// supplied a WorkGraph-provenance authority, so staging the overlay was
    /// rejected and the member's bound turn died before reaching the LLM - a
    /// member that goes silent for exactly as long as a binding is active.
    ///
    /// The dispatch-side surfaces are deliberately NOT forwarded: the default
    /// `dispatch_resolved_with_context` routes Fast-mode calls back through
    /// THIS type's `dispatch_with_context`, so pinning and admission still
    /// apply. Forwarding it to the inner would bypass both.
    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner.tool_catalog()
    }

    /// Pinning the scope changes the arguments, not whether the call writes.
    /// Read-only policies need the inner tool's explicit declaration.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        self.inner.tool_mutation_class(tool_name)
    }

    async fn dispatch(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let Some(pinned) = self.pin_args(&call)? else {
            return self.inner.dispatch(call).await;
        };
        // Plain dispatch carries no context and thus no witness: upstream
        // denies a reassign here regardless, so no admission is taken.
        let (_permit, forwarded) = self.admit(call.name, pinned, false).await?;
        self.inner
            .dispatch(meerkat_core::types::ToolCallView {
                id: call.id,
                name: call.name,
                args: &forwarded,
            })
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
        context: &meerkat_core::agent::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        let Some(pinned) = self.pin_args(&call)? else {
            return self.inner.dispatch_with_context(call, context).await;
        };
        let witnessed = context
            .turn_metadata(meerkat::WORKGRAPH_ATTENTION_DISPATCH_CONTEXT_KEY)
            .is_some();
        let (_permit, forwarded) = self.admit(call.name, pinned, witnessed).await?;
        self.inner
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: call.id,
                    name: call.name,
                    args: &forwarded,
                },
                context,
            )
            .await
    }
}

/// The WorkGraph tools of a mob runtime's members.
///
/// A mob member's build carries WorkGraph tools of its own: Meerkat's mob
/// provisioner puts its surface over the mob's scoped service on every
/// member build, with the mob's namespace grant, so the agent factory's
/// default slot ([`install_workgraph_tools`]) is never read for a member.
/// What the host's `meta/workgraph/*` methods refuse must be refused to a
/// member's own call too, so the base session layer of a bootstrap spec
/// (the layer every member create and rebuild passes once) puts those
/// tools behind the runtime's admission: a `workgraph_attention_reassign`
/// onto a member private to a person, or onto an occupied target, and a
/// `workgraph_policy_escalate` to a supervisor private to a person, are
/// refused, and a member's session target is lowered to its owner form
/// before the write ([`ScopePinnedWorkGraphTools`], [`ToolPlane::Member`]).
/// A member's tools answer a private member as they answer a name no
/// member holds, with one denial, so the answer tells nothing about a
/// member the caller may not see. Only a local agent key in an offer
/// can be rewritten ([`offer_with_the_acceptor_by_member_id`]). Typed
/// member addresses reach Core unchanged.
///
/// The value is late-bound twice. The scope is bound when the runtime
/// prepares its mob, before any member is built ([`Self::bind`]): a member
/// build is guarded when its grant is that scope's. The admission is
/// filled when the runtime has its mob handle; a guarded call that arrives
/// before then is refused.
///
/// That scope and that admission are the launch mob's. A member of a mob
/// the launch composes beside its launch mob
/// ([`Self::refuse_guarded_calls_of_members_of`]) is refused the two
/// guarded calls outright ([`HostedMemberWorkGraphTools`]).
#[derive(Clone, Default)]
pub(crate) struct MemberWorkGraphTools {
    service: Arc<std::sync::RwLock<Option<WorkGraphService>>>,
    admission: WorkGraphAdmissionSlot,
    /// The mobs the launch composes beside its launch mob, once the base
    /// session layer was told them
    /// ([`Self::refuse_guarded_calls_of_members_of`]).
    hosted: Arc<std::sync::RwLock<Option<crate::private_owners::HostedMobs>>>,
}

impl MemberWorkGraphTools {
    /// The mobs `mobs` names, now and as it comes to name more, are the
    /// mobs the launch composes beside its launch mob. The scope and the
    /// admission of this value are the launch mob's, and the members of
    /// those mobs are not judged by it: a member build that names one of
    /// them has its reassign and its escalation refused
    /// ([`HostedMemberWorkGraphTools`]), and the host makes both changes
    /// for that mob.
    pub(crate) fn refuse_guarded_calls_of_members_of(
        &self,
        mobs: crate::private_owners::HostedMobs,
    ) {
        *self
            .hosted
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(mobs);
    }

    /// Bind the scope of the mob `mob_id` over the runtime's `service`: the
    /// service Meerkat scopes for that mob's members
    /// ([`meerkat_mob::mob_scoped_workgraph_service`]), so the grant
    /// compared is the one the provisioner puts on a member build. Without
    /// a service, with a backend that has no WorkGraph, or for a mob id
    /// that forms no realm, no member build carries WorkGraph tools and
    /// nothing is bound.
    pub(crate) fn bind(&self, service: Option<&WorkGraphService>, mob_id: &meerkat_mob::MobId) {
        let scoped = service.and_then(|service| {
            meerkat_mob::mob_scoped_workgraph_service(service, mob_id)
                .ok()
                .flatten()
        });
        *self
            .service
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = scoped;
    }

    /// The slot the runtime fills with its admission.
    pub(crate) fn admission_slot(&self) -> WorkGraphAdmissionSlot {
        Arc::clone(&self.admission)
    }

    /// `hook`, then [`Self::guard`], then, for a member private to a
    /// person, [`Self::hold_bindings_onto_private_build`]: a pre-build hook
    /// of the base session layer.
    pub(crate) fn after_hook(
        &self,
        hook: crate::mob_handle_runtime::PreBuildHook,
    ) -> crate::mob_handle_runtime::PreBuildHook {
        let tools = self.clone();
        Arc::new(
            move |req: &mut meerkat_core::service::CreateSessionRequest| {
                let hook = Arc::clone(&hook);
                let tools = tools.clone();
                Box::pin(async move {
                    hook(&mut *req).await?;
                    tools.guard(req);
                    if let Some((mob_id, member)) = private_member_build(req) {
                        tools
                            .hold_bindings_onto_private_build(&mob_id, &member)
                            .await;
                    }
                    Ok(())
                })
            },
        )
    }

    /// Hold paused every attention binding of the bound scope that names
    /// `member`, a member of the mob `mob_id` that is being built private
    /// to a person
    /// ([`crate::workgraph_admission::WorkGraphAdmission::hold_bindings_onto_private_member_build`]).
    /// Every create and rebuild of such a member asks it, so a binding the
    /// host made onto the name before the member existed does not stay
    /// active on it. The scope and the admission asked are the launch
    /// mob's; for a member of a mob the launch composes beside its launch
    /// mob, that admission has the mob's own admission hold the bindings of
    /// the mob's own realm, once the mob's entry is made.
    ///
    /// The hold fails open, as a start's does: when the bindings cannot be
    /// read the fault is logged as an error and the build goes on, so a
    /// person's member does not fail to be built over a WorkGraph fault. A
    /// build before the runtime has filled its admission holds nothing: the
    /// start's own hold comes after it.
    async fn hold_bindings_onto_private_build(&self, mob_id: &str, member: &str) {
        let service = self
            .service
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let admission = self
            .admission
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let (Some(service), Some(admission)) = (service, admission) else {
            return;
        };
        if let Err(error) = admission
            .hold_bindings_onto_private_member_build(&service, mob_id, member)
            .await
        {
            tracing::error!(
                member,
                error = ?error,
                "the attention bindings that name a member private to a person could not be read \
                 at its build; one that names it stays as it is until the member's next build or \
                 the next start"
            );
        }
    }

    /// Put the WorkGraph tools a member build carries behind the runtime's
    /// admission, when the build's grant is the bound scope. A build with
    /// no WorkGraph tools, or with a grant of another scope (a member of a
    /// mob this runtime does not own), is left as it is.
    ///
    /// A member of a mob the launch composes beside its launch mob is
    /// judged first, by the mob its build names and by nothing that is
    /// bound: its tools go behind [`HostedMemberWorkGraphTools`], which
    /// refuses the two calls this runtime's admission would judge. So such
    /// a member is refused them whether the launch mob's scope is bound yet
    /// or not.
    fn guard(&self, req: &mut meerkat_core::service::CreateSessionRequest) {
        let Some(build) = req.build.as_mut() else {
            return;
        };
        // The mob the build names for its member: a member's offer to an
        // agent key that holds a name alone names a member of that mob.
        let mob_id = build
            .mob_member_binding
            .as_ref()
            .map(|binding| meerkat_mob::MobId::from(binding.mob_id.as_str()));
        if self.of_a_hosted_mob(build) {
            if let Some(tools) = build.workgraph_tools.take() {
                build.workgraph_tools = Some(Arc::new(HostedMemberWorkGraphTools {
                    inner: tools,
                    mob_id,
                }));
            }
            return;
        }
        let service = self
            .service
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let Some(service) = service else {
            return;
        };
        if build.workgraph_namespace_grant.as_ref() != Some(service.namespace_grant()) {
            return;
        }
        if let Some(tools) = build.workgraph_tools.take() {
            build.workgraph_tools = Some(Arc::new(ScopePinnedWorkGraphTools::over_member_tools(
                tools,
                &service,
                self.admission_slot(),
                mob_id,
            )));
        }
    }

    /// Whether the member build `build` is of a mob the launch composes
    /// beside its launch mob: the launch's composition names such a mob
    /// before it is built, at its create and at every load.
    fn of_a_hosted_mob(&self, build: &meerkat_core::service::SessionBuildOptions) -> bool {
        let Some(binding) = build.mob_member_binding.as_ref() else {
            return false;
        };
        self.hosted
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|mobs| mobs.holds(&binding.mob_id))
    }
}

/// The WorkGraph tools of a member of a mob the launch composes beside its
/// launch mob.
///
/// The admission a mob runtime's member tools take
/// ([`MemberWorkGraphTools`]) is the launch mob's, and it judges the launch
/// mob's members. A member of another mob the launch composes is therefore
/// refused the two calls that admission judges,
/// `workgraph_attention_reassign` and `workgraph_policy_escalate`, with or
/// without a goal's attention in the turn: the host makes both changes for
/// that mob with its own WorkGraph methods. As in the launch mob, only
/// explicit local agent keys on offers can be rewritten
/// ([`offer_with_the_acceptor_by_member_id`]). Core handles typed member
/// addresses on the member's own surface.
struct HostedMemberWorkGraphTools {
    inner: Arc<dyn meerkat_core::AgentToolDispatcher>,
    /// The mob the build names for its member.
    mob_id: Option<meerkat_mob::MobId>,
}

impl HostedMemberWorkGraphTools {
    /// The refusal of the call `name`, when it is one of the two.
    fn refusal(name: &str) -> Option<meerkat_core::ToolError> {
        matches!(
            name,
            "workgraph_attention_reassign" | "workgraph_policy_escalate"
        )
        .then(|| {
            meerkat_core::ToolError::execution_failed(format!(
                "{name} is not available to a member of a mob this gateway hosts beside its \
                 launch mob; the host makes this change for the mob with its own WorkGraph \
                 methods"
            ))
        })
    }

    /// The arguments the call `call` forwards with: an offer's with its
    /// acceptor named by member id, and `None` for every other call, which
    /// forwards as it was made.
    fn forwarded_args(
        &self,
        call: &meerkat_core::types::ToolCallView<'_>,
    ) -> Result<Option<Box<serde_json::value::RawValue>>, meerkat_core::ToolError> {
        if call.name != ORDER_OFFER_TOOL {
            return Ok(None);
        }
        offer_with_the_acceptor_by_member_id(self.mob_id.as_ref(), call.name, call.args.to_owned())
            .map(Some)
    }
}

#[async_trait::async_trait]
impl meerkat_core::AgentToolDispatcher for HostedMemberWorkGraphTools {
    fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
        self.inner.tools()
    }

    fn tool_catalog_capabilities(&self) -> meerkat_core::ToolCatalogCapabilities {
        self.inner.tool_catalog_capabilities()
    }

    fn tool_catalog(&self) -> Arc<[meerkat_core::ToolCatalogEntry]> {
        self.inner.tool_catalog()
    }

    /// The member's own tools classify calls. Dispatch still checks the two
    /// guarded calls and resolves the acceptor of an order offer.
    fn tool_mutation_class(&self, tool_name: &str) -> meerkat_core::ToolMutationClass {
        self.inner.tool_mutation_class(tool_name)
    }

    async fn dispatch(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if let Some(refusal) = Self::refusal(call.name) {
            return Err(refusal);
        }
        let Some(forwarded) = self.forwarded_args(&call)? else {
            return self.inner.dispatch(call).await;
        };
        self.inner
            .dispatch(meerkat_core::types::ToolCallView {
                id: call.id,
                name: call.name,
                args: &forwarded,
            })
            .await
    }

    async fn dispatch_with_context(
        &self,
        call: meerkat_core::types::ToolCallView<'_>,
        context: &meerkat_core::agent::ToolDispatchContext,
    ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
        if let Some(refusal) = Self::refusal(call.name) {
            return Err(refusal);
        }
        let Some(forwarded) = self.forwarded_args(&call)? else {
            return self.inner.dispatch_with_context(call, context).await;
        };
        self.inner
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: call.id,
                    name: call.name,
                    args: &forwarded,
                },
                context,
            )
            .await
    }
}

/// The mob and the member of the build, when `req` builds a mob member
/// private to a person (its labels name a private owner).
fn private_member_build(
    req: &meerkat_core::service::CreateSessionRequest,
) -> Option<(String, String)> {
    req.labels.as_ref().and_then(crate::access::private_owner)?;
    let binding = req.build.as_ref()?.mob_member_binding.as_ref()?;
    Some((binding.mob_id.clone(), binding.member.clone()))
}

/// Open the durable store under `state_dir` and attach its tool surface to
/// `builder`. Returns the service and the tool-plane admission slot (see
/// [`install_workgraph_tools`]), or `None` (boot-without) on open failure.
#[must_use]
pub fn attach_workgraph_tools(
    builder: &FactoryAgentBuilder,
    state_dir: &Path,
    realm_id: &str,
) -> Option<(WorkGraphService, WorkGraphAdmissionSlot)> {
    attach_workgraph_tools_reporting(builder, state_dir, realm_id).ok()
}

/// [`attach_workgraph_tools`] with the open failure reported instead of
/// swallowed (see [`open_workgraph_service_reporting`]).
///
/// The store is opened for a host that stated nothing about the attention
/// weighing ledger: the configuration `builder` was created with is the
/// typed one, which does not carry the two keys. A gateway that read them
/// from its host configuration file attaches with
/// [`attach_workgraph_tools_for_host`].
pub fn attach_workgraph_tools_reporting(
    builder: &FactoryAgentBuilder,
    state_dir: &Path,
    realm_id: &str,
) -> Result<(WorkGraphService, WorkGraphAdmissionSlot), String> {
    attach_workgraph_tools_for_host(
        builder,
        state_dir,
        realm_id,
        &meerkat::WorkGraphAttentionHostKeys::default(),
    )
}

/// [`attach_workgraph_tools_reporting`] for a host that states `attention`
/// about the attention weighing ledger: the two keys of its configuration
/// file, taken up by [`open_workgraph_service_for_host`].
pub fn attach_workgraph_tools_for_host(
    builder: &FactoryAgentBuilder,
    state_dir: &Path,
    realm_id: &str,
    attention: &meerkat::WorkGraphAttentionHostKeys,
) -> Result<(WorkGraphService, WorkGraphAdmissionSlot), String> {
    let service = open_workgraph_service_for_host(state_dir, realm_id, attention)?;
    let slot = install_workgraph_tools(builder, &service);
    Ok((service, slot))
}

/// Memory-store variant of [`attach_workgraph_tools`] for ephemeral launches.
#[must_use]
pub fn attach_workgraph_tools_ephemeral(
    builder: &FactoryAgentBuilder,
    realm_id: &str,
) -> (WorkGraphService, WorkGraphAdmissionSlot) {
    let service = ephemeral_workgraph_service(realm_id);
    let slot = install_workgraph_tools(builder, &service);
    (service, slot)
}

/// Per-slot workgraph injection: scope a CALLER-SUPPLIED [`WorkGraphStore`] to
/// `realm_id` and attach its tool surface to `builder`.
///
/// The twin of [`crate::schedule_wiring::attach_schedule_tools_with_store`],
/// and the one seam that lets an embedder put the workgraph on its own
/// durable backend WITHOUT implementing a whole
/// [`MetaStorageProvider`](crate::storage_provider::MetaStorageProvider):
/// the composite provider is a single realm bundle, so routing the workgraph
/// through it drags continuity, lease authority, console, metadata, blobs,
/// agent memory, schedule, runtime and jobs along with it.
///
/// Returns the tool-plane [`WorkGraphAdmissionSlot`] with the SAME obligation
/// [`install_workgraph_tools`] carries: register it on the bootstrap spec
/// ([`MobBootstrapSpec::with_workgraph_admission_slot`](crate::MobBootstrapSpec::with_workgraph_admission_slot))
/// or the agent plane's `workgraph_attention_reassign` skips the
/// duplicate-binding guard the RPC surfaces enforce.
///
/// # Cross-process admission: what an injected store does NOT get
///
/// The duplicate-binding sidecar lock is keyed on the runtime's STATE DIR
/// ([`workgraph_admission_sidecar_path`](crate::workgraph_admission::workgraph_admission_sidecar_path)),
/// not on the store's location, and the injected backend may live anywhere.
/// Two runtimes sharing ONE injected store from DIFFERENT state dirs
/// therefore take two different sidecars and serialize nothing against each
/// other: what survives is each process's in-process gate plus the store's
/// own transactional occupancy guard, which covers only the exact-key
/// Active/Active case (the paused, cross-spelling and session-identity-alias
/// residuals stay check-then-act). Nothing here refuses that topology - the
/// provider-bundle path shares the same state-dir keying - so a caller that
/// shares one backend across state dirs must serialize admissions itself.
/// Co-processes on one state dir - the documented
/// gateway-plus-library-mode shape - are unaffected.
///
/// # Durability posture: this is an injection, not a provider bundle
///
/// A caller-injected slot deliberately does NOT go through
/// `storage_provider::open_provider_meerkat_stores`, so it takes neither
/// `ensure_realm_manifest_pin_with_candidates` nor
/// `enforce_fail_closed_durability`. That is the same ruling the schedule,
/// blob, continuity, lease and console setters already carry, and it is a
/// ruling rather than an oversight.
///
/// `enforce_fail_closed_durability` judges a PROVIDER-DECLARED
/// [`meerkat_core::DurabilityDeclaration`] - a `DurabilityResolution` the
/// provider asserts and meta holds it to. A bare `Arc<dyn WorkGraphStore>`
/// asserts nothing, and meta cannot derive the missing assertion:
/// `WorkGraphStore::kind()` is a BACKEND-SHAPE tag, not a durability oracle.
/// `Custom` covers every third-party backend indistinguishably - a durable
/// Postgres and an in-process test double both report it - and `Sqlite` says
/// nothing about the caller-supplied path behind it (a tmpfs or temp-dir file
/// reports `Sqlite` exactly as a durable one does). Gating on `kind()` would
/// therefore refuse legitimate durable backends and admit non-durable ones,
/// which is worse than not gating. So durability rides with the injector, and
/// the storage census must label the slot caller-injected rather than assert
/// a resolution meta never established. An embedder that wants the
/// fail-closed rule applied to its workgraph has the seam for it: supply a
/// `MetaStorageProvider` whose `meerkat_provider()` declares the `workgraph`
/// domain.
///
/// For the same reason `workgraph` must NOT be added to
/// `storage_provider::REQUIRED_META_DURABILITY_DOMAINS`:
/// that constant enumerates the META-level slots a `MetaStorageProvider`
/// must declare exactly once, and its completeness check would then refuse
/// every existing provider implementation. The workgraph is a MEERKAT-level
/// slot; on the provider path it is already covered by
/// `enforce_fail_closed_durability` over the meerkat `RealmStoreSet`.
#[must_use]
/// `mob_id` is a MOB ID, not a raw realm. It is rendered into meerkat's
/// canonical mob realm (`mob.<mob_id>`) by
/// `scoped_workgraph_service`, because 0.8.22 refuses to build any member
/// whose WorkGraph namespace grant realm differs from its build realm, and
/// meerkat derives that build realm as `mob.<mob_id>`. Pass the mob
/// definition id; passing an already-prefixed realm would double the prefix.
pub fn attach_workgraph_tools_with_store(
    builder: &FactoryAgentBuilder,
    store: Arc<dyn WorkGraphStore>,
    mob_id: &str,
) -> (WorkGraphService, WorkGraphAdmissionSlot) {
    let service = scoped_workgraph_service(store, mob_id);
    let slot = install_workgraph_tools(builder, &service);
    (service, slot)
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat::{AgentFactory, Config, CreateWorkItemRequest, WorkGraphStoreKind};

    #[test]
    fn native_order_addresses_reach_the_actor_bound_tool_unchanged() {
        let mob = meerkat_mob::MobId::from("launch");
        for raw in [
            r#"{ "acceptor": { "kind":"member_id", "member_id":"mk--team_calice" } }"#,
            r#"{ "acceptor": { "kind":"identity", "identity":"mk--team_calice" } }"#,
            r#"{ "acceptor": { "kind":"identity", "identity":"team:alice", "mob_id":"other" } }"#,
            r#"{ "acceptor": { "kind":"member", "member":"team:alice" } }"#,
        ] {
            for scope in [None, Some(&mob)] {
                let pinned =
                    serde_json::value::RawValue::from_string(raw.to_string()).expect("offer");
                let forwarded =
                    offer_with_the_acceptor_by_member_id(scope, ORDER_OFFER_TOOL, pinned)
                        .expect("only Core interprets the address");
                assert_eq!(forwarded.get(), raw);
            }
        }
    }

    fn test_builder(dir: &Path) -> FactoryAgentBuilder {
        FactoryAgentBuilder::new(AgentFactory::new(dir).comms(true), Config::default())
    }

    fn slot_is_filled(builder: &FactoryAgentBuilder) -> bool {
        builder
            .default_workgraph_tools
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
    }

    /// A launch hands its register store on only where its host turned the
    /// register's member tools on; a launch that has no store hands none on
    /// either way.
    #[test]
    fn member_work_register_store_is_handed_on_only_where_the_host_turned_the_tools_on() {
        let stores = WorkGraphStores::ephemeral();
        assert!(member_work_register_store(true, Some(stores.register())).is_some());
        assert!(member_work_register_store(false, Some(stores.register())).is_none());
        assert!(member_work_register_store(true, None).is_none());
        assert!(member_work_register_store(false, None).is_none());
    }

    #[tokio::test]
    async fn gateway_register_requires_an_enabled_authoritative_launch_and_an_external_directory() {
        use crate::mob_composition_manifest::CompositionAuthority::{
            Authoritative, NonAuthoritative,
        };

        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let graph = root.path().join("graph");
        std::fs::create_dir(&state).unwrap();
        std::fs::create_dir(&graph).unwrap();
        let stores = WorkGraphStores::open(&graph).unwrap();
        let disabled = || panic!("a disabled register must not resolve its witness");
        assert!(
            stores
                .gateway_register_in(NonAuthoritative, true, &state, disabled)
                .is_none()
        );
        crate::console_work_grants::with_test_grants("[]", async {
            assert!(
                stores
                    .gateway_register_in(Authoritative, false, &state, disabled)
                    .is_none()
            );
        })
        .await;
        let misplaced = [
            state.join("witness"),
            graph.join("witness"),
            PathBuf::from("relative"),
        ];
        for directory in misplaced {
            assert!(
                stores
                    .gateway_register_in(Authoritative, true, &state, || Some(directory))
                    .is_none()
            );
        }
        assert!(!state.join("witness").exists());
        assert!(!graph.join("witness").exists());
        let external = root.path().join("witness");
        let enabled = || Some(external.clone());
        let writer = stores
            .gateway_register_in(Authoritative, true, &state, enabled)
            .unwrap();
        let second = WorkGraphStores::open(&graph).unwrap();
        assert!(
            second
                .gateway_register_in(Authoritative, true, &state, enabled)
                .is_none()
        );
        let separate = WorkGraphStores::open(&state).unwrap();
        assert!(
            separate
                .gateway_register_in(Authoritative, true, &state, enabled)
                .is_some()
        );
        drop(stores);
        assert!(
            second
                .gateway_register_in(Authoritative, true, &state, enabled)
                .is_none()
        );
        drop(writer);
        assert!(
            second
                .gateway_register_in(Authoritative, true, &state, enabled)
                .is_some()
        );
    }

    #[tokio::test]
    async fn gateway_register_refuses_a_copy_and_a_stale_restore_at_the_same_path() {
        use crate::mob_composition_manifest::CompositionAuthority::Authoritative;
        use meerkat::{
            WorkActor, WorkAdmissionKey, WorkOwnerKey, WorkRegisterInput, WorkRegisterRequest,
            WorkRegisterService,
        };

        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("state");
        let backup = root.path().join("backup");
        std::fs::create_dir(&state).unwrap();
        std::fs::create_dir(&backup).unwrap();
        let database = state.join(WORKGRAPH_STORE_FILE);
        let old = backup.join(WORKGRAPH_STORE_FILE);
        let claim = |stores: &WorkGraphStores, state: &Path| {
            stores.gateway_register_in(Authoritative, true, state, || {
                Some(root.path().join("witness"))
            })
        };
        {
            let stores = WorkGraphStores::open(&state).unwrap();
            let register = claim(&stores, &state).unwrap();
            let graph = stores.service("office");
            let item = graph
                .create(CreateWorkItemRequest {
                    title: "Check totals".into(),
                    ..Default::default()
                })
                .await
                .unwrap();
            let holder = WorkOwnerKey::principal("editor").unwrap();
            graph
                .claim(meerkat::ClaimWorkItemRequest {
                    id: item.id.clone(),
                    expected_revision: item.revision,
                    realm_id: None,
                    namespace: None,
                    owner: meerkat::WorkOwner::new(holder.clone()),
                    lease_seconds: None,
                    lease_expires_at: None,
                })
                .await
                .unwrap();
            rusqlite::Connection::open(&database)
                .unwrap()
                .execute("VACUUM INTO ?1", [old.to_str().unwrap()])
                .unwrap();
            let actor = WorkActor::host_principal(holder).unwrap();
            let result = WorkRegisterService::new(graph, register)
                .bound_to(actor)
                .input(WorkRegisterRequest::new(
                    WorkAdmissionKey::new("check").unwrap(),
                    WorkRegisterInput::open(item.id),
                ))
                .await
                .unwrap();
            assert!(result.receipt().is_some());
        }
        let current = WorkGraphStores::open(&state).unwrap();
        assert!(claim(&current, &state).is_some());
        drop(current);
        let copy = WorkGraphStores::open(&backup).unwrap();
        assert!(claim(&copy, &backup).is_none());
        drop(copy);
        std::fs::copy(old, &database).unwrap();
        let stale = WorkGraphStores::open(&state).unwrap();
        assert!(claim(&stale, &state).is_none());
        assert!(
            stale
                .service("office")
                .create(CreateWorkItemRequest {
                    title: "Unrelated graph work".into(),
                    ..Default::default()
                })
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn attach_workgraph_tools_populates_the_builder_slot_and_opens_the_store() {
        let dir = tempfile::tempdir().expect("temp dir");
        let builder = test_builder(dir.path());
        assert!(!slot_is_filled(&builder));

        let (service, _slot) = attach_workgraph_tools(&builder, dir.path(), "wiring-realm")
            .expect("sqlite workgraph store should open in a writable dir");

        assert!(
            slot_is_filled(&builder),
            "attach must fill the default_workgraph_tools slot"
        );
        // CANONICAL mob realm, `mob.<mob_id>`. Pinned as a literal rather
        // than recomputed from `mob_realm_id`, which would be tautological:
        // the spelling decides where rows physically live, so a change to it
        // is a data migration and must fail this test loudly.
        assert_eq!(service.default_realm_id(), "mob.wiring-realm");
        assert_eq!(service.store().kind(), WorkGraphStoreKind::Sqlite);
        assert!(
            dir.path().join(WORKGRAPH_STORE_FILE).exists(),
            "store file must be created beside the runtime DB"
        );
    }

    #[tokio::test]
    async fn sqlite_store_survives_reopen() {
        let dir = tempfile::tempdir().expect("temp dir");
        let service =
            open_workgraph_service(dir.path(), "reopen-realm").expect("open workgraph store");
        let item = service
            .create(CreateWorkItemRequest {
                title: "persisted item".to_string(),
                ..Default::default()
            })
            .await
            .expect("create item");

        let reopened =
            open_workgraph_service(dir.path(), "reopen-realm").expect("reopen workgraph store");
        let loaded = reopened
            .get(None, None, item.id.clone())
            .await
            .expect("item must survive reopen");
        assert_eq!(loaded.title, "persisted item");
        assert_eq!(loaded.realm_id, "mob.reopen-realm");
    }

    #[tokio::test]
    async fn open_failure_boots_without_workgraph() {
        let dir = tempfile::tempdir().expect("temp dir");
        // A directory occupying the store path makes SQLite open fail.
        std::fs::create_dir_all(dir.path().join(WORKGRAPH_STORE_FILE)).expect("blocker dir");
        assert!(
            open_workgraph_service(dir.path(), "broken-realm").is_none(),
            "open failure must degrade to None, not panic"
        );
    }

    fn builder_with_host_config(dir: &Path, host_config: &str) -> FactoryAgentBuilder {
        let mut config = Config::default();
        config.merge_toml_str(host_config).expect("host config");
        FactoryAgentBuilder::new(AgentFactory::new(dir).comms(true), config)
    }

    /// What a host configuration file with the text `host_config` states
    /// about the attention weighing ledger, as a gateway reads it from the
    /// file.
    fn host_attention(host_config: &str) -> meerkat::WorkGraphAttentionHostKeys {
        meerkat::WorkGraphAttentionHostKeys::from_toml_str(host_config).expect("host config")
    }

    #[tokio::test]
    async fn host_workgraph_intervals_reach_memory_sqlite_and_rescoped_services() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[tools]\nworkgraph_default_claim_lease_seconds = 180\nworkgraph_stale_after_seconds = 60\n",
        )
        .expect("host file");
        crate::gateway_composition::load_gateway_host_config(&path).expect("agent config");
        let keys = crate::gateway_composition::load_gateway_host_workgraph_attention(&path)
            .expect("host keys");
        for service in [
            WorkGraphStores::ephemeral().service_for_host("team", None, &keys),
            open_workgraph_service_for_host(dir.path(), "team", &keys).expect("durable"),
        ] {
            let scoped = meerkat_mob::mob_scoped_workgraph_service(
                &service,
                &meerkat_mob::MobId::from("another"),
            )
            .expect("mob realm")
            .expect("scoped service");
            assert_eq!(scoped.default_claim_lease_seconds(), Some(180));
            assert_eq!(scoped.work_staleness_seconds(), Some(60));
            assert_eq!(
                scoped.attention_ledger_opt_in(),
                AttentionLedgerOptIn::OptedOut
            );
            let item = scoped
                .create(CreateWorkItemRequest {
                    title: "claim me".to_string(),
                    ..Default::default()
                })
                .await
                .expect("create");
            let claimed = scoped
                .claim(meerkat::ClaimWorkItemRequest {
                    id: item.id,
                    expected_revision: item.revision,
                    realm_id: None,
                    namespace: None,
                    owner: meerkat::WorkOwner::new(
                        meerkat::WorkOwnerKey::principal("holder").expect("owner"),
                    ),
                    lease_seconds: None,
                    lease_expires_at: None,
                })
                .await
                .expect("claim");
            let claim = claimed.claim.expect("claim");
            let expiry = claim.lease_expires_at.expect("expiry");
            assert_eq!((expiry - claim.claimed_at).num_seconds(), 180);
            let page = scoped
                .operational_page(Default::default(), None)
                .await
                .expect("read");
            assert_eq!(page.rows.first().expect("row").stale, Some(false));
        }
        let reopened = open_workgraph_service_reporting(dir.path(), "another").expect("reopen");
        assert_eq!(reopened.default_claim_lease_seconds(), None);
        assert_eq!(reopened.work_staleness_seconds(), None);
        let page = reopened
            .operational_page(Default::default(), None)
            .await
            .expect("read after restart");
        assert_eq!(page.rows.first().expect("row").stale, None);
        let item = page.snapshot.items.first().expect("previous claim");
        assert!(
            item.claim
                .as_ref()
                .expect("claim")
                .lease_expires_at
                .is_some()
        );
    }

    #[test]
    fn host_workgraph_intervals_are_checked_before_opening_the_store() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        for key in [
            "workgraph_default_claim_lease_seconds",
            "workgraph_stale_after_seconds",
        ] {
            std::fs::write(&path, format!("[tools]\n{key} = 0\n")).expect("host file");
            let err = crate::gateway_composition::load_gateway_host_workgraph_attention(&path)
                .expect_err("zero interval");
            assert!(err.to_string().contains(key), "{err}");
        }
    }

    /// The objects of the store file that belong to the attention weighing
    /// ledger, by name.
    fn ledger_objects(state_dir: &Path) -> Vec<String> {
        let conn = rusqlite::Connection::open_with_flags(
            state_dir.join(WORKGRAPH_STORE_FILE),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("open the store file read-only");
        let mut statement = conn
            .prepare(
                "SELECT name FROM sqlite_master \
                 WHERE name LIKE 'workgraph_attention_weighing%' ORDER BY name",
            )
            .expect("prepare");
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query")
            .collect::<Result<Vec<_>, _>>()
            .expect("rows")
    }

    /// The host's opt-in to the attention weighing ledger is off unless the
    /// host configuration sets it: a gateway whose configuration does not
    /// name the key, or names it `false`, opens the store as before (the
    /// file holds nothing of the ledger) and its service holds opted out,
    /// as do the service of an ephemeral launch and of an injected store.
    #[tokio::test]
    async fn the_attention_ledger_opt_in_is_off_unless_the_host_configuration_sets_it() {
        for host_config in [
            "",
            "[tools]\nworkgraph_enabled = true\n",
            "[tools]\nworkgraph_attention_ledger_enabled = false\n",
        ] {
            let dir = tempfile::tempdir().expect("temp dir");
            let builder = builder_with_host_config(dir.path(), host_config);
            let (service, _slot) = attach_workgraph_tools_for_host(
                &builder,
                dir.path(),
                "opted-out",
                &host_attention(host_config),
            )
            .expect("the store opens");
            assert_eq!(
                service.attention_ledger_opt_in(),
                meerkat::AttentionLedgerOptIn::OptedOut,
                "{host_config:?}"
            );
            assert_eq!(
                ledger_objects(dir.path()),
                Vec::<String>::new(),
                "{host_config:?}"
            );
            // The runtime's start steps of such a host leave the file so.
            let steps = run_workgraph_start_steps(&service, Default::default())
                .await
                .expect("the start steps of a host that did not opt in");
            assert_eq!(
                steps.attention_ledger_start,
                WorkGraphAttentionLedgerStart::NotOptedIn,
                "{host_config:?}"
            );
            assert_eq!(
                ledger_objects(dir.path()),
                Vec::<String>::new(),
                "after the start steps: {host_config:?}"
            );
        }

        // The entries that are handed no statement state none, over a
        // memory store and over an injected one: the builder's typed
        // configuration does not carry the key. A host puts its statement
        // on such a service itself (`with_host_workgraph_attention`, the
        // rows below), and then the store answers what it keeps.
        let dir = tempfile::tempdir().expect("temp dir");
        let opted_in = builder_with_host_config(
            dir.path(),
            "[tools]\nworkgraph_attention_ledger_enabled = true\n",
        );
        let (ephemeral, _slot) = attach_workgraph_tools_ephemeral(&opted_in, "ephemeral");
        assert_eq!(
            ephemeral.attention_ledger_opt_in(),
            meerkat::AttentionLedgerOptIn::OptedOut
        );
        let injected: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
        let (injected, _slot) = attach_workgraph_tools_with_store(&opted_in, injected, "injected");
        assert_eq!(
            injected.attention_ledger_opt_in(),
            meerkat::AttentionLedgerOptIn::OptedOut
        );
        // The open that takes no configuration states the default, and so
        // does the attach that is handed only the builder: the typed
        // configuration the builder holds does not carry the key.
        let plain = open_workgraph_service_reporting(dir.path(), "plain").expect("the store opens");
        assert_eq!(
            plain.attention_ledger_opt_in(),
            meerkat::AttentionLedgerOptIn::OptedOut
        );
        let (by_builder, _slot) = attach_workgraph_tools_reporting(&opted_in, dir.path(), "plain")
            .expect("the store opens");
        assert_eq!(
            by_builder.attention_ledger_opt_in(),
            meerkat::AttentionLedgerOptIn::OptedOut
        );
        assert_eq!(ledger_objects(dir.path()), Vec::<String>::new());
    }

    /// A gateway whose host configuration sets the key takes the opt-in up
    /// where it opens the store: the service the gateway keeps (and the copy
    /// scoped for a mob's members) answers it where a turn start is offered.
    /// The runtime's start steps refuse a host that opted in and named no
    /// witness directory, and nothing of the ledger is made; the row below
    /// starts one that names it.
    #[tokio::test]
    async fn an_opted_in_host_configuration_reaches_the_service_and_the_start_steps() {
        const HOST_CONFIG: &str = "[tools]\nworkgraph_attention_ledger_enabled = true\n";
        let dir = tempfile::tempdir().expect("temp dir");
        let builder = builder_with_host_config(dir.path(), HOST_CONFIG);
        let attention = host_attention(HOST_CONFIG);
        assert_eq!(
            meerkat::AttentionLedgerOptIn::from_host_keys(&attention),
            meerkat::AttentionLedgerOptIn::OptedIn,
            "what the gateway reads"
        );
        let (service, _slot) =
            attach_workgraph_tools_for_host(&builder, dir.path(), "opted-in", &attention)
                .expect("the store opens");
        assert_eq!(
            service.attention_ledger_opt_in(),
            meerkat::AttentionLedgerOptIn::OptedIn
        );
        assert_eq!(service.store().kind(), WorkGraphStoreKind::Sqlite);
        assert_eq!(
            ledger_objects(dir.path()),
            Vec::<String>::new(),
            "opening hands the store nothing, for an opted-in host too"
        );
        let scoped = meerkat_mob::mob_scoped_workgraph_service(
            &service,
            &meerkat_mob::MobId::from("opted-in"),
        )
        .expect("mob realm")
        .expect("a mob-scoped service");
        assert_eq!(
            scoped.attention_ledger_opt_in(),
            meerkat::AttentionLedgerOptIn::OptedIn
        );

        for start in 0..2 {
            let failed = run_workgraph_start_steps(&service, Default::default())
                .await
                .expect_err("an opted-in host that names no witness directory");
            assert!(
                failed
                    .to_string()
                    .contains("was given no continuity witness"),
                "start {start}: {failed}"
            );
            assert_eq!(
                ledger_objects(dir.path()),
                Vec::<String>::new(),
                "start {start}: no ledger was made"
            );
        }

        let for_host = open_workgraph_service_for_host(dir.path(), "opted-in", &attention)
            .expect("the store opens again");
        assert_eq!(
            for_host.attention_ledger_opt_in(),
            meerkat::AttentionLedgerOptIn::OptedIn
        );
        assert_eq!(
            for_host.attention_ledger_host().continuity_witness_place(),
            None,
            "the opt-in names no directory"
        );
    }

    /// The file names in a directory, sorted.
    fn names_in(directory: &Path) -> Vec<String> {
        let mut names = std::fs::read_dir(directory)
            .expect("read the directory")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    /// A gateway whose host configuration names a directory for the
    /// continuity witness takes it up where it opens the store: the place is
    /// that directory, the state directory and the installation's realm id,
    /// the same place the operator's commands build; opening touches
    /// neither the directory nor the store; the runtime's start steps hold
    /// the witness before the host start step makes the ledger, so the
    /// creation enrolls it. An opted-out host that names the directory does
    /// not touch it and makes no ledger. A directory inside the state
    /// directory is refused at the start steps: they answer an error that
    /// carries the store's reason, and no ledger is made (the runtime fails
    /// its launch on that error before it creates or loads its mob).
    #[tokio::test]
    async fn a_host_configuration_with_a_witness_directory_reaches_the_start_steps() {
        let state = tempfile::tempdir().expect("state dir");
        let witness = tempfile::tempdir().expect("witness dir");
        let both = format!(
            "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = \"{}\"\n",
            witness.path().display()
        );
        let builder = builder_with_host_config(state.path(), &both);
        let (service, _slot) = attach_workgraph_tools_for_host(
            &builder,
            state.path(),
            "witness",
            &host_attention(&both),
        )
        .expect("the store opens");
        let place = attention_continuity_witness_place(state.path(), witness.path())
            .expect("a fresh installation names its realm");
        assert_eq!(place.directory, witness.path());
        assert_eq!(place.state_root, state.path());
        assert!(!place.store_label.is_empty());
        assert_eq!(
            service.attention_ledger_host().continuity_witness_place(),
            Some(&place),
            "the gateway and the operator's commands name one place"
        );
        assert!(names_in(witness.path()).is_empty(), "opening holds nothing");
        assert_eq!(ledger_objects(state.path()), Vec::<String>::new());

        let steps = run_workgraph_start_steps(&service, Default::default())
            .await
            .expect("the start steps of a host whose witness is held");
        assert_eq!(
            steps.attention_ledger_start,
            WorkGraphAttentionLedgerStart::Taken,
            "the witness is held and carries the ledger it was enrolled for"
        );
        assert_eq!(
            serde_json::to_value(steps.attention_ledger_start).expect("the answer's wire form"),
            serde_json::json!({ "outcome": "taken" })
        );
        let report = steps.realm_migration;
        assert_eq!(
            report.outcome,
            crate::workgraph_realm::WorkGraphRealmMigrationOutcome::Completed,
            "the migration ran as the first step: {report:?}"
        );
        assert_eq!(
            report.mode,
            crate::workgraph_realm::WorkGraphRealmMigrationMode::Apply
        );
        let names = names_in(witness.path());
        assert!(
            names.iter().any(|name| name.ends_with(".witness")),
            "the ledger's creation enrolled the witness: {names:?}"
        );
        assert!(
            !ledger_objects(state.path()).is_empty(),
            "the ledger was made"
        );
        // The copy scoped for a mob's members is the same host.
        let scoped = meerkat_mob::mob_scoped_workgraph_service(
            &service,
            &meerkat_mob::MobId::from("witness"),
        )
        .expect("mob realm")
        .expect("a mob-scoped service");
        assert_eq!(
            scoped.attention_ledger_host().continuity_witness_place(),
            Some(&place),
            "the copy carries the host's place"
        );
        // A second runtime's start steps over the same store handle keep the
        // witness the handle took: nothing new is written.
        let again = run_workgraph_start_steps(&scoped, Default::default())
            .await
            .expect("a second runtime's start steps over the same handle");
        assert_eq!(
            again.attention_ledger_start,
            WorkGraphAttentionLedgerStart::Taken
        );
        assert_eq!(names_in(witness.path()), names);
        // The closed answers' wire form (the gateway row reads them from a
        // real restart).
        assert_eq!(
            serde_json::to_value(WorkGraphAttentionLedgerStart::TakenAttentionTurnsClosed {
                reason: WorkGraphAttentionTurnsClosed::ContinuityNotCarried
            })
            .expect("the answer's wire form"),
            serde_json::json!({
                "outcome": "taken_attention_turns_closed",
                "reason": "continuity_not_carried"
            })
        );

        // An opted-out host that names the directory.
        let state_off = tempfile::tempdir().expect("state dir");
        let witness_off = tempfile::tempdir().expect("witness dir");
        let off = format!(
            "[tools]\nworkgraph_attention_continuity_witness_dir = \"{}\"\n",
            witness_off.path().display()
        );
        let builder = builder_with_host_config(state_off.path(), &off);
        let (service, _slot) = attach_workgraph_tools_for_host(
            &builder,
            state_off.path(),
            "off",
            &host_attention(&off),
        )
        .expect("the store opens");
        assert_eq!(
            service.attention_ledger_opt_in(),
            meerkat::AttentionLedgerOptIn::OptedOut
        );
        let off_steps = run_workgraph_start_steps(&service, Default::default())
            .await
            .expect("the start steps of an opted-out host that names a directory");
        assert_eq!(
            off_steps.attention_ledger_start,
            WorkGraphAttentionLedgerStart::NotOptedIn
        );
        assert_eq!(
            serde_json::to_value(off_steps.attention_ledger_start).expect("the answer's wire form"),
            serde_json::json!({ "outcome": "not_opted_in" })
        );
        assert_eq!(ledger_objects(state_off.path()), Vec::<String>::new());
        assert!(
            names_in(witness_off.path()).is_empty(),
            "an opted-out host leaves the witness directory untouched: {:?}",
            names_in(witness_off.path())
        );

        // A directory inside the state directory.
        let state_in = tempfile::tempdir().expect("state dir");
        let inside = state_in.path().join("witness");
        std::fs::create_dir(&inside).expect("a directory inside the state dir");
        let bad = format!(
            "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = \"{}\"\n",
            inside.display()
        );
        let builder = builder_with_host_config(state_in.path(), &bad);
        let (service, _slot) =
            attach_workgraph_tools_for_host(&builder, state_in.path(), "in", &host_attention(&bad))
                .expect("the store opens");
        let failed = run_workgraph_start_steps(&service, Default::default())
            .await
            .expect_err("a named witness the store refuses fails the start steps");
        assert!(
            failed.to_string().contains("inside the restored root"),
            "{failed}"
        );
        assert_eq!(
            ledger_objects(state_in.path()),
            Vec::<String>::new(),
            "no ledger was made without its witness"
        );
        assert!(names_in(&inside).is_empty(), "nothing was written inside");
        // The same directory through the commands' door: refused, typed.
        let store = meerkat::SqliteWorkGraphStore::open(state_in.path().join(WORKGRAPH_STORE_FILE))
            .expect("open");
        let refusal = hold_attention_continuity_witness(&store, state_in.path(), &inside)
            .expect_err("a directory inside the state dir");
        assert_eq!(refusal.kind(), "not_held", "{refusal}");
        assert!(
            refusal.to_string().contains("inside the restored root"),
            "{refusal}"
        );
    }

    /// The host's statement goes with every WorkGraph service a host builds,
    /// and the store answers what it keeps. The memory store of an
    /// ephemeral launch keeps no attention ledger: an opted-in host's start
    /// steps answer `not_taken` over it, with a witness directory named or
    /// not; nothing is made and the named directory is not touched. A host
    /// that states nothing is answered `not_opted_in`.
    #[tokio::test]
    async fn an_opted_in_host_over_a_store_that_keeps_no_ledger_is_answered_not_taken() {
        let witness = tempfile::tempdir().expect("witness dir");
        for host_config in [
            "[tools]\nworkgraph_attention_ledger_enabled = true\n".to_string(),
            format!(
                "[tools]\nworkgraph_attention_ledger_enabled = true\n\
                 workgraph_attention_continuity_witness_dir = \"{}\"\n",
                witness.path().display()
            ),
        ] {
            let service = with_host_workgraph_attention(
                ephemeral_workgraph_service("ephemeral"),
                None,
                &host_attention(&host_config),
            );
            assert_eq!(
                service.attention_ledger_opt_in(),
                meerkat::AttentionLedgerOptIn::OptedIn,
                "the statement goes with the service: {host_config:?}"
            );
            assert_eq!(
                service.attention_ledger_host().continuity_witness_place(),
                None,
                "a launch with no state directory places no witness"
            );
            let steps = run_workgraph_start_steps(&service, Default::default())
                .await
                .expect("the start steps over a store that keeps no ledger");
            assert_eq!(
                steps.attention_ledger_start,
                WorkGraphAttentionLedgerStart::NotTaken,
                "{host_config:?}"
            );
            assert_eq!(
                serde_json::to_value(steps.attention_ledger_start).expect("the answer's wire form"),
                serde_json::json!({ "outcome": "not_taken" })
            );
            assert!(
                names_in(witness.path()).is_empty(),
                "the named directory is not touched"
            );
        }
        let silent = with_host_workgraph_attention(
            ephemeral_workgraph_service("ephemeral"),
            None,
            &meerkat::WorkGraphAttentionHostKeys::default(),
        );
        let steps = run_workgraph_start_steps(&silent, Default::default())
            .await
            .expect("the start steps of a host that states nothing");
        assert_eq!(
            steps.attention_ledger_start,
            WorkGraphAttentionLedgerStart::NotOptedIn
        );
    }

    /// A SQLite WorkGraph store a caller opened in a directory of its own
    /// and handed in, with the host's statement on its service.
    fn injected_sqlite_service(
        stores: &Path,
        state_dir: &Path,
        host_config: &str,
    ) -> WorkGraphService {
        let store: Arc<dyn WorkGraphStore> = Arc::new(
            SqliteWorkGraphStore::open(stores.join(WORKGRAPH_STORE_FILE))
                .expect("open the injected store"),
        );
        with_host_workgraph_attention(
            scoped_workgraph_service(store, "injected"),
            Some(state_dir),
            &host_attention(host_config),
        )
    }

    /// An injected store that keeps an attention ledger is a ledger host
    /// like the state directory's own store: with the witness the host
    /// named, placed for the state directory, the start steps hold the
    /// witness and make the ledger in the injected store.
    #[tokio::test]
    async fn an_opted_in_host_over_an_injected_sqlite_store_keeps_the_ledger_with_its_witness() {
        let state = tempfile::tempdir().expect("state dir");
        let stores = tempfile::tempdir().expect("the injected store's directory");
        let witness = tempfile::tempdir().expect("witness dir");
        let both = format!(
            "[tools]\nworkgraph_attention_ledger_enabled = true\n\
             workgraph_attention_continuity_witness_dir = \"{}\"\n",
            witness.path().display()
        );
        let service = injected_sqlite_service(stores.path(), state.path(), &both);
        let place = attention_continuity_witness_place(state.path(), witness.path())
            .expect("a fresh installation names its realm");
        assert_eq!(
            service.attention_ledger_host().continuity_witness_place(),
            Some(&place),
            "the witness is placed as for the state directory's own store"
        );
        assert_eq!(ledger_objects(stores.path()), Vec::<String>::new());

        let steps = run_workgraph_start_steps(&service, Default::default())
            .await
            .expect("the start steps of a host whose witness is held");
        assert_eq!(
            steps.attention_ledger_start,
            WorkGraphAttentionLedgerStart::Taken
        );
        let names = names_in(witness.path());
        assert!(
            names.iter().any(|name| name.ends_with(".witness")),
            "the ledger's creation enrolled the witness: {names:?}"
        );
        assert!(
            !ledger_objects(stores.path()).is_empty(),
            "the ledger was made in the injected store"
        );
    }

    /// The same store for an opted-in host that named no witness: the start
    /// steps fail with the store's own reason, which is the true one, and
    /// no ledger is made.
    #[tokio::test]
    async fn an_opted_in_host_over_an_injected_sqlite_store_without_a_witness_does_not_start() {
        let state = tempfile::tempdir().expect("state dir");
        let stores = tempfile::tempdir().expect("the injected store's directory");
        let service = injected_sqlite_service(
            stores.path(),
            state.path(),
            "[tools]\nworkgraph_attention_ledger_enabled = true\n",
        );
        let failed = run_workgraph_start_steps(&service, Default::default())
            .await
            .expect_err("an opted-in host that names no witness directory");
        assert!(
            failed
                .to_string()
                .contains("was given no continuity witness"),
            "{failed}"
        );
        assert_eq!(
            ledger_objects(stores.path()),
            Vec::<String>::new(),
            "no ledger was made"
        );
    }

    #[tokio::test]
    async fn ephemeral_variant_fills_slot_with_memory_store() {
        let dir = tempfile::tempdir().expect("temp dir");
        let builder = test_builder(dir.path());

        let (service, _slot) = attach_workgraph_tools_ephemeral(&builder, "ephemeral-realm");

        assert!(slot_is_filled(&builder));
        assert_eq!(service.default_realm_id(), "mob.ephemeral-realm");
        assert_eq!(service.store().kind(), WorkGraphStoreKind::Memory);
        assert!(
            !dir.path().join(WORKGRAPH_STORE_FILE).exists(),
            "ephemeral variant must not create a store file"
        );
    }

    /// Per-slot injection: the caller's own durable store backs the surface,
    /// at the caller's own path - meta neither opens nor names it, and the
    /// conventional store file beside the runtime DB is never created.
    #[tokio::test]
    async fn injected_store_variant_uses_the_callers_backend() {
        let dir = tempfile::tempdir().expect("temp dir");
        let builder = test_builder(dir.path());
        let injected_path = dir.path().join("elsewhere").join("caller-owned.sqlite3");
        std::fs::create_dir_all(injected_path.parent().expect("parent")).expect("caller dir");
        let store: Arc<dyn WorkGraphStore> =
            Arc::new(SqliteWorkGraphStore::open(&injected_path).expect("caller store"));

        let (service, _slot) =
            attach_workgraph_tools_with_store(&builder, store, "injected-realm-slot");

        assert!(slot_is_filled(&builder));
        assert_eq!(service.default_realm_id(), "mob.injected-realm-slot");
        assert_eq!(service.store().kind(), WorkGraphStoreKind::Sqlite);
        assert!(
            injected_path.exists(),
            "the caller's own path backs the slot"
        );
        assert!(
            !dir.path().join(WORKGRAPH_STORE_FILE).exists(),
            "injection must not open meta's conventional store file"
        );
    }

    /// Finding A regression (2026-08-11): the wrapper must declare the SAME
    /// catalog surface as the surface it wraps.
    ///
    /// `ScopePinnedWorkGraphTools` pins dispatch arguments and guards reassign
    /// admission; it does not narrow the surface. When it implemented only
    /// `tools`/`dispatch`/`dispatch_with_context`, these two fell back to the
    /// trait defaults (`exact_catalog: false`, empty catalog) - not a
    /// conservative choice but a DIFFERENT surface than the inner one. That
    /// left `deferred_tool_names` empty while an attention overlay still
    /// supplied a WorkGraph-provenance authority, so staging the overlay was
    /// rejected and a bound member turn died before reaching the LLM.
    ///
    /// Asserts parity rather than literals, so a future inner-only change
    /// cannot silently reopen the gap. The one literal is `exact_catalog`,
    /// because a pure parity test would also pass if BOTH sides regressed to
    /// the default.
    #[tokio::test]
    async fn wrapper_declares_the_same_catalog_surface_as_the_inner() {
        use meerkat_core::AgentToolDispatcher;

        let service = ephemeral_workgraph_service("mob-realm");
        let wrapper = ScopePinnedWorkGraphTools::new(&service);
        let inner = WorkGraphToolSurface::new(service);

        let wrapped = wrapper.tool_catalog_capabilities();
        let direct = inner.tool_catalog_capabilities();
        assert_eq!(
            wrapped.exact_catalog, direct.exact_catalog,
            "wrapper must report the inner surface's exact_catalog"
        );
        assert_eq!(
            wrapped.may_require_catalog_control_plane, direct.may_require_catalog_control_plane,
            "wrapper must report the inner surface's control-plane requirement"
        );
        assert!(
            wrapped.exact_catalog,
            "both sides regressed to the default: an exact catalog is what makes \
             the deferred set reachable at all"
        );

        // `ToolCatalogEntry` is not `PartialEq`, so compare an explicit
        // projection (name, plane, deferred eligibility, provenance) rather
        // than only counting entries.
        fn summarize(entries: &[meerkat_core::ToolCatalogEntry]) -> Vec<String> {
            entries
                .iter()
                .map(|entry| {
                    format!(
                        "{}|{:?}|{:?}|{:?}",
                        entry.tool.name,
                        entry.plane,
                        entry.deferred_eligibility,
                        entry.tool.provenance
                    )
                })
                .collect()
        }

        let wrapped_catalog = wrapper.tool_catalog();
        let direct_catalog = inner.tool_catalog();
        assert_eq!(
            summarize(&wrapped_catalog),
            summarize(&direct_catalog),
            "wrapper must forward the inner catalog entries and their provenance verbatim"
        );
        assert!(
            !wrapped_catalog.is_empty(),
            "an empty catalog is the exact shape of the original defect"
        );
        assert!(
            wrapped_catalog
                .iter()
                .any(|entry| entry.tool.name.as_str() == "workgraph_policy_escalate"),
            "the tool at the centre of Finding A must appear in the forwarded catalog: {:?}",
            wrapped_catalog
                .iter()
                .map(|entry| entry.tool.name.as_str())
                .collect::<Vec<_>>()
        );
    }

    /// The same rule for what a call is declared as to a tool access policy:
    /// each wrapper this module puts in front of WorkGraph tools answers the
    /// mutation class of the tools it wraps, for every tool it lists. A
    /// wrapper that leaves the question to the trait's default answers
    /// "unknown" for every call, and a read-only policy then refuses its
    /// member every WorkGraph call, the reads included, whatever the wrapped
    /// tools declare.
    ///
    /// Parity alone would pass if the wrapped tools declared nothing, so the
    /// row holds two literals for each wrapper as well: a call that only
    /// reads is read-only, and a call that writes is mutating.
    #[test]
    fn each_wrapper_declares_the_mutation_class_of_the_tools_it_wraps() {
        use meerkat_core::{AgentToolDispatcher, ToolMutationClass};

        let service = ephemeral_workgraph_service("mob-realm");
        let members_own: Arc<dyn AgentToolDispatcher> =
            Arc::new(WorkGraphToolSurface::new(service.clone()).with_order_tools());
        let factory_default = ScopePinnedWorkGraphTools::new(&service);
        let member = ScopePinnedWorkGraphTools::over_member_tools(
            Arc::clone(&members_own),
            &service,
            Arc::new(std::sync::RwLock::new(None)),
            None,
        );
        let hosted_member = HostedMemberWorkGraphTools {
            inner: Arc::clone(&members_own),
            mob_id: None,
        };
        let wrappers: [(&str, &dyn AgentToolDispatcher, &dyn AgentToolDispatcher); 3] = [
            (
                "the factory default",
                &factory_default,
                factory_default.inner.as_ref(),
            ),
            ("a launch mob member's tools", &member, members_own.as_ref()),
            (
                "a hosted mob member's tools",
                &hosted_member,
                members_own.as_ref(),
            ),
        ];
        for (which, wrapper, wrapped) in wrappers {
            let tools = wrapper.tools();
            assert!(!tools.is_empty(), "{which} lists the wrapped tools");
            for tool in tools.iter() {
                assert_eq!(
                    wrapper.tool_mutation_class(tool.name.as_str()),
                    wrapped.tool_mutation_class(tool.name.as_str()),
                    "{which}: {}",
                    tool.name
                );
            }
            assert_eq!(
                wrapper.tool_mutation_class("workgraph_list"),
                ToolMutationClass::ReadOnly,
                "{which}: a call that only reads"
            );
            assert_eq!(
                wrapper.tool_mutation_class("workgraph_create"),
                ToolMutationClass::Mutating,
                "{which}: a call that writes"
            );
        }
        // A member's own tools hold the work order tools too.
        for (which, wrapper) in [
            (
                "a launch mob member's tools",
                &member as &dyn AgentToolDispatcher,
            ),
            ("a hosted mob member's tools", &hosted_member),
        ] {
            assert_eq!(
                wrapper.tool_mutation_class("workgraph_order_pending"),
                ToolMutationClass::ReadOnly,
                "{which}: an order read"
            );
            assert_eq!(
                wrapper.tool_mutation_class("workgraph_order_offer"),
                ToolMutationClass::Mutating,
                "{which}: an order write"
            );
        }
    }

    /// Live-fire regression (2026-07-08): the upstream tool schema exposes
    /// realm_id/namespace and a real model invented `realm_id = "default",
    /// namespace = "<mob id>"` — the inverse of the service scope — stranding
    /// its items outside every operator surface. The dispatcher must pin both
    /// on every workgraph_* call, reads and writes alike.
    #[tokio::test]
    async fn tool_calls_with_invented_scope_are_pinned_to_the_service_scope() {
        use meerkat_core::AgentToolDispatcher;
        use serde_json::value::RawValue;

        let service = ephemeral_workgraph_service("mob-realm");
        let tools = ScopePinnedWorkGraphTools::new(&service);

        let create_args = RawValue::from_string(
            serde_json::json!({
                "title": "invented scope",
                "realm_id": "default",
                "namespace": "mob-realm"
            })
            .to_string(),
        )
        .expect("args");
        tools
            .dispatch(meerkat_core::types::ToolCallView {
                id: "call-1",
                name: "workgraph_create",
                args: &create_args,
            })
            .await
            .expect("create dispatch");

        // The item must be visible in the SERVICE scope (what the RPC and
        // console read), not the invented one.
        let items = service
            .list(meerkat::WorkItemFilter::default())
            .await
            .expect("list");
        assert_eq!(items.len(), 1, "item must land in the pinned scope");
        assert_eq!(items[0].realm_id, "mob.mob-realm");
        assert_eq!(items[0].namespace.as_str(), "default");

        // Reads with invented scope must see the same world (self-consistent
        // agent view): snapshot with the inverted scope still returns the item.
        let snap_args = RawValue::from_string(
            serde_json::json!({
                "realm_id": "default",
                "namespace": "mob-realm",
                "all_namespaces": false
            })
            .to_string(),
        )
        .expect("snap args");
        let outcome = tools
            .dispatch(meerkat_core::types::ToolCallView {
                id: "call-2",
                name: "workgraph_snapshot",
                args: &snap_args,
            })
            .await
            .expect("snapshot dispatch");
        let rendered = format!("{outcome:?}");
        assert!(
            rendered.contains("invented scope"),
            "pinned snapshot must see the pinned item: {rendered}"
        );
    }

    /// Regression (adversarial finding F1): the trait-default
    /// `dispatch_with_context` funnels through `dispatch` and drops the
    /// dispatch context carrying the attention-projection witness. The wrapper
    /// must forward the context so the inner surface's attention-scoped
    /// enforcement (item-id pinning et al.) still fires on member turns.
    #[tokio::test]
    async fn dispatch_with_context_forwards_the_attention_witness_to_the_surface() {
        use std::collections::BTreeMap;

        use meerkat::{
            AttentionProjectionRequest, GoalAttentionTarget, GoalCreateRequest,
            WORKGRAPH_ATTENTION_DISPATCH_CONTEXT_KEY, WorkOwnerKey,
        };
        use meerkat_core::AgentToolDispatcher;
        use serde_json::value::RawValue;

        let service = ephemeral_workgraph_service("mob-realm");
        let tools = ScopePinnedWorkGraphTools::new(&service);

        let goal = service
            .create_goal(GoalCreateRequest {
                realm_id: None,
                namespace: None,
                title: "attention-scoped goal".to_string(),
                description: None,
                target: GoalAttentionTarget::Owner {
                    owner_key: WorkOwnerKey::principal("operator@example.test").expect("owner key"),
                },
                mode: Default::default(),
                completion_policy: Default::default(),
                // meerkat 0.8.22 promoted the item-shaping fields of
                // `CreateWorkItemRequest` onto `GoalCreateRequest`. Eight of
                // the ten already existed on `CreateWorkItemRequest` in
                // 0.8.21, where `create_goal` filled them from
                // `..CreateWorkItemRequest::default()`; the two join policies
                // are new in 0.8.22 and so had no prior value to preserve.
                // The values below therefore reproduce the pre-port item
                // exactly. Both join policies are inert here in any case:
                // this fixture creates no `parent` edges, so no child can
                // fail or cancel into this goal.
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
                delegated_authority: Default::default(),
                projection_policy: Default::default(),
            })
            .await
            .expect("create goal");
        let projection = service
            .attention_projection(AttentionProjectionRequest {
                binding_id: goal.attention.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("attention projection")
            .projection;
        let decoy = service
            .create(CreateWorkItemRequest {
                title: "outside the attention scope".to_string(),
                ..Default::default()
            })
            .await
            .expect("decoy item");
        let context = meerkat_core::agent::ToolDispatchContext::default().with_turn_metadata(
            BTreeMap::from([(
                WORKGRAPH_ATTENTION_DISPATCH_CONTEXT_KEY.to_string(),
                serde_json::to_value(&projection).expect("projection json"),
            )]),
        );

        // A mutation against a DIFFERENT item must hit the upstream
        // attention-scope rejection — proof the witness reached the surface.
        let foreign_args = RawValue::from_string(
            serde_json::json!({
                "id": decoy.id,
                "expected_revision": decoy.revision,
                "evidence": { "kind": "note", "id": "n-1", "summary": "smuggled" },
            })
            .to_string(),
        )
        .expect("foreign args");
        let error = tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-scope-1",
                    name: "workgraph_add_evidence",
                    args: &foreign_args,
                },
                &context,
            )
            .await
            .expect_err("attention scope must pin the item id");
        assert!(
            error.to_string().contains("scoped to attention work item"),
            "upstream attention-scope rejection must surface: {error}"
        );

        // The same mutation against the bound item passes the scope checks.
        let scoped_args = RawValue::from_string(
            serde_json::json!({
                "id": goal.item.id,
                "expected_revision": goal.item.revision,
                "evidence": { "kind": "note", "id": "n-2", "summary": "in scope" },
            })
            .to_string(),
        )
        .expect("scoped args");
        tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-scope-2",
                    name: "workgraph_add_evidence",
                    args: &scoped_args,
                },
                &context,
            )
            .await
            .expect("attention-scoped call on the bound item succeeds");
    }

    // -- Round-3 R1: the agent tool plane shares the RPC admission guard ----

    const SESSION_OCCUPIED: &str = "019e63c2-0000-7000-8000-0000000000a1";
    const SESSION_MOVER: &str = "019e63c2-0000-7000-8000-0000000000a2";
    const SESSION_FREE: &str = "019e63c2-0000-7000-8000-0000000000a3";

    /// Per-test mob id: same-name supervisor routes in the process-global
    /// in-proc registry collide across concurrently running tests now that
    /// meerkat 0.8.23 refuses displacement, so each plane gets its own id.
    fn unique_admission_mob_id() -> String {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        format!(
            "wiring-admission-mob-{}",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    }

    fn admission_definition(mob_id: &str) -> meerkat_mob::MobDefinition {
        meerkat_mob::MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{mob_id}"

[profiles.worker]
model = "gpt-5.5"
runtime_mode = "autonomous_host"

[profiles.worker.tools]
comms = true
"#
        ))
        .expect("parse admission test definition")
    }

    /// The WorkGraph tools the build of a member carried when its session
    /// was created, as the session service below the runtime's own layers
    /// received it: after everything Meerkat and the runtime put on the
    /// build, before the agent is made from it.
    type MemberBuildTools =
        Arc<std::sync::Mutex<Option<Arc<dyn meerkat_core::AgentToolDispatcher>>>>;

    /// `inner` behind a layer that keeps the WorkGraph tools of the member
    /// build created last.
    fn keeping_member_build_tools(
        inner: Arc<dyn meerkat_mob::MobSessionService>,
    ) -> (Arc<dyn meerkat_mob::MobSessionService>, MemberBuildTools) {
        let kept = MemberBuildTools::default();
        let keep = Arc::clone(&kept);
        let hook: crate::mob_handle_runtime::PreBuildHook = Arc::new(
            move |req: &mut meerkat_core::service::CreateSessionRequest| {
                if let Some(tools) = req
                    .build
                    .as_ref()
                    .and_then(|build| build.workgraph_tools.clone())
                {
                    *keep
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tools);
                }
                Box::pin(async { Ok(()) })
            },
        );
        (
            crate::mob_handle_runtime::with_pre_build_hook(inner, hook),
            kept,
        )
    }

    /// The tool plane of a member of `runtime`: a member is spawned, and
    /// the WorkGraph tools its build carried are the plane. The rows below
    /// call what a member's model would call, never the dispatcher the
    /// agent factory keeps for a build that carries none.
    async fn member_tool_plane(
        runtime: &crate::MobRuntime,
        kept: &MemberBuildTools,
    ) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let name = format!(
            "tool-plane-member-{}",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        runtime
            .handle()
            .spawn_spec(meerkat_mob::SpawnMemberSpec::new("worker", name.as_str()))
            .await
            .expect("spawn the member whose tool plane the row calls");
        kept.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .expect("a member build of a mob with a WorkGraph carries WorkGraph tools")
    }

    /// Build the REAL tool plane the runtime installs: attach the dispatcher
    /// to a builder, feed the builder into a session service, register the
    /// admission slot on the bootstrap spec, and let `MobRuntime::bootstrap`
    /// fill it - the exact wiring a gateway gets. The plane returned is the
    /// one a member of that runtime is built with ([`member_tool_plane`]).
    async fn bootstrapped_tool_plane() -> (
        crate::MobRuntime,
        WorkGraphService,
        Arc<dyn meerkat_core::AgentToolDispatcher>,
        tempfile::TempDir,
        String,
    ) {
        let mob_id = unique_admission_mob_id();
        let (runtime, service, dispatcher, dir) = tool_plane_for(&mob_id).await;
        (runtime, service, dispatcher, dir, mob_id)
    }

    /// Durable variant of [`tool_plane_for`] for the twin-plane succession
    /// tests: the roster-owning incumbent and the roster-blind successor are
    /// SEPARATE PROCESSES sharing a durable state dir in production, so the
    /// twin tests model them as two runtimes over one SQLite session store.
    /// The incumbent stands down terminally (releasing its supervisor route -
    /// meerkat 0.8.23 refuses displacement) before the successor bootstraps
    /// the SAME mob id ordinarily; the member session's binding survives in
    /// the shared store, which is exactly what blind resolution reads.
    async fn durable_tool_plane_for(
        mob_id: &str,
        state: &Path,
    ) -> (
        crate::MobRuntime,
        WorkGraphService,
        Arc<dyn meerkat_core::AgentToolDispatcher>,
    ) {
        let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(
            meerkat_store::SqliteSessionStore::open(state.join("sessions.db"))
                .expect("session store"),
        );
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new(state.join("runtime.sqlite"))
                .expect("runtime store"),
        );
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let mut builder = test_builder(state);
        // The service must be scoped to the definition's own mob realm: member
        // owner keys `mob/<mob_id>/agent/<identity>` are refused in any other
        // realm (meerkat 0.8.41), exactly as the gateways scope it.
        let (service, slot) = attach_workgraph_tools_ephemeral(&builder, mob_id);
        builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
            session_store.clone(),
        )));
        builder.default_blob_store = Some(blob_store.clone());
        let concrete: Arc<dyn meerkat_mob::MobSessionService> =
            Arc::new(meerkat_session::PersistentSessionService::new(
                builder,
                8,
                session_store,
                runtime_store,
                blob_store,
            ));
        let (concrete, kept) = keeping_member_build_tools(concrete);
        let spec = crate::MobBootstrapSpec::new(
            admission_definition(mob_id),
            meerkat_mob::MobStorage::in_memory(),
            concrete,
        )
        .with_workgraph_service(Some(service.clone()))
        .with_workgraph_admission_slot(slot)
        .with_options(crate::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
        });
        let runtime = crate::MobRuntime::bootstrap(spec)
            .await
            .expect("bootstrap mob runtime");
        let dispatcher = member_tool_plane(&runtime, &kept).await;
        (runtime, service, dispatcher)
    }

    async fn tool_plane_for(
        mob_id: &str,
    ) -> (
        crate::MobRuntime,
        WorkGraphService,
        Arc<dyn meerkat_core::AgentToolDispatcher>,
        tempfile::TempDir,
    ) {
        let dir = tempfile::tempdir().expect("temp dir");
        let builder = test_builder(dir.path());
        // The service must be scoped to the definition's own mob realm: member
        // owner keys `mob/<mob_id>/agent/<identity>` are refused in any other
        // realm (meerkat 0.8.41), exactly as the gateways scope it.
        let (service, slot) = attach_workgraph_tools_ephemeral(&builder, mob_id);
        let session_service: Arc<dyn meerkat_mob::MobSessionService> =
            Arc::new(meerkat_session::EphemeralSessionService::new(builder, 8));
        let (session_service, kept) = keeping_member_build_tools(session_service);
        let spec = crate::MobBootstrapSpec::new(
            admission_definition(mob_id),
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_workgraph_service(Some(service.clone()))
        .with_workgraph_admission_slot(slot)
        .with_options(crate::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
        });
        let runtime = crate::MobRuntime::bootstrap(spec)
            .await
            .expect("bootstrap mob runtime");
        let dispatcher = member_tool_plane(&runtime, &kept).await;
        (runtime, service, dispatcher, dir)
    }

    async fn create_session_goal(
        service: &WorkGraphService,
        title: &str,
        session_id: &str,
        mode: meerkat::WorkAttentionMode,
    ) -> meerkat::GoalCreateResult {
        service
            .create_goal(meerkat::GoalCreateRequest {
                realm_id: None,
                namespace: None,
                title: title.to_string(),
                description: None,
                target: meerkat::GoalAttentionTarget::Session {
                    session_id: meerkat_core::SessionId::parse(session_id).expect("session id"),
                },
                mode,
                completion_policy: Default::default(),
                // meerkat 0.8.22 item-shaping passthrough (see the note on the
                // other fixture above): eight of these came from
                // `CreateWorkItemRequest::default()` in 0.8.21, the two join
                // policies are new in 0.8.22, and both join policies are inert
                // for a fixture that builds no `parent` edges.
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
                delegated_authority: Default::default(),
                projection_policy: Default::default(),
            })
            .await
            .expect("create goal")
    }

    /// A dispatch context carrying the binding's attention witness — how a
    /// legitimately-delegated coordinate-mode member's turns arrive.
    async fn witness_context(
        service: &WorkGraphService,
        binding_id: &meerkat::WorkAttentionBindingId,
    ) -> meerkat_core::agent::ToolDispatchContext {
        use std::collections::BTreeMap;
        let projection = service
            .attention_projection(meerkat::AttentionProjectionRequest {
                binding_id: binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("attention projection")
            .projection;
        meerkat_core::agent::ToolDispatchContext::default().with_turn_metadata(BTreeMap::from([(
            meerkat::WORKGRAPH_ATTENTION_DISPATCH_CONTEXT_KEY.to_string(),
            serde_json::to_value(&projection).expect("projection json"),
        )]))
    }

    fn reassign_args(
        goal: &meerkat::GoalCreateResult,
        target_session: &str,
    ) -> Box<serde_json::value::RawValue> {
        serde_json::value::RawValue::from_string(
            serde_json::json!({
                "binding_id": goal.attention.binding_id,
                "expected_revision": goal.attention.machine_state.revision,
                "target": { "kind": "session", "session_id": target_session },
            })
            .to_string(),
        )
        .expect("reassign args")
    }

    /// Round-3 R1: a coordinate-mode member's `workgraph_attention_reassign`
    /// onto an occupied member must be refused with a conflict that names
    /// the occupying binding, exactly as the RPC surfaces refuse it to an
    /// ABAC-granted operator. The refusal must come from META here: the
    /// message asserted below is the admission's, taken before the forward,
    /// so this test pins the tool plane's interception rather than the
    /// upstream store guard (ask 25) that would also catch this particular
    /// Active-vs-Active, same-target-key case. A free target must still
    /// forward and succeed.
    #[tokio::test(flavor = "multi_thread")]
    async fn tool_plane_reassign_onto_an_occupied_target_names_the_occupant() {
        let (runtime, service, dispatcher, _dir, _mob_id) = bootstrapped_tool_plane().await;
        let occupant = create_session_goal(
            &service,
            "occupant",
            SESSION_OCCUPIED,
            meerkat::WorkAttentionMode::Pursue,
        )
        .await;
        let mover = create_session_goal(
            &service,
            "mover",
            SESSION_MOVER,
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
        let context = witness_context(&service, &mover.attention.binding_id).await;

        let onto_occupied = reassign_args(&mover, SESSION_OCCUPIED);
        let error = dispatcher
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-occupied",
                    name: "workgraph_attention_reassign",
                    args: &onto_occupied,
                },
                &context,
            )
            .await
            .expect_err("occupied target must be refused at admission");
        let message = error.to_string();
        assert!(
            message.contains(occupant.attention.binding_id.as_str()),
            "conflict must name the occupying binding: {message}"
        );
        assert!(
            message.contains("close its goal"),
            "conflict must be actionable for the agent: {message}"
        );
        assert_eq!(
            error.structured_data().expect("structured conflict data")["kind"],
            serde_json::json!("workgraph_conflict"),
            "tool plane keeps the RPC conflict vocabulary"
        );

        // The refused move must not have touched the mover binding: the same
        // witness and revision reassign cleanly onto a FREE target.
        let onto_free = reassign_args(&mover, SESSION_FREE);
        dispatcher
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-free",
                    name: "workgraph_attention_reassign",
                    args: &onto_free,
                },
                &context,
            )
            .await
            .expect("free target forwards and succeeds");
        runtime.handle().stop().await.expect("stop");
    }

    /// A member private to a person is built without WorkGraph tools, so the
    /// agent tool plane binds no WorkGraph work to one, as the RPC methods
    /// refuse it: a coordinate-mode agent's witnessed
    /// `workgraph_attention_reassign` onto such a member's session, and its
    /// `workgraph_policy_escalate` naming the member as supervisor, are both
    /// refused (`workgraph_member_not_bindable`, the tool plane's one answer for a
    /// member key it may not bind). The binding stays where
    /// it was: the same witness and revision still reassign onto a free
    /// target.
    #[tokio::test(flavor = "multi_thread")]
    async fn tool_plane_binds_no_workgraph_work_to_a_private_member() {
        let (runtime, service, dispatcher, _dir, mob_id) = bootstrapped_tool_plane().await;
        runtime
            .handle()
            .spawn_spec(
                meerkat_mob::SpawnMemberSpec::new("worker", "private-helper").with_labels(
                    std::collections::BTreeMap::from([(
                        crate::access::PRIVATE_TO_LABEL.to_string(),
                        "console-caller:v1:someone".to_string(),
                    )]),
                ),
            )
            .await
            .expect("spawn a member private to a person");
        let private = meerkat_mob::ids::AgentIdentity::from("private-helper");
        let private_session = runtime
            .handle()
            .resolve_bridge_session_id_observation(&private)
            .await
            .expect("member bridge session id");
        let mover = create_session_goal(
            &service,
            "mover",
            SESSION_MOVER,
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
        let context = witness_context(&service, &mover.attention.binding_id).await;
        let refused =
            |answer: &Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>| {
                matches!(
                    answer,
                    Err(meerkat_core::ToolError::PolicyDenied { denial })
                        if denial.code == "workgraph_member_not_bindable"
                )
            };

        let onto_private = reassign_args(&mover, &private_session.to_string());
        let reassigned = dispatcher
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-private-target",
                    name: "workgraph_attention_reassign",
                    args: &onto_private,
                },
                &context,
            )
            .await;
        assert!(
            refused(&reassigned),
            "a reassign onto a member private to a person is refused: {reassigned:?}"
        );
        let escalate = serde_json::value::RawValue::from_string(
            serde_json::json!({
                "id": mover.item.id,
                "expected_revision": mover.item.revision,
                "completion_policy": {
                    "kind": "supervisor",
                    "owner_key": {
                        "kind": "agent",
                        "id": format!("mob/{mob_id}/agent/private-helper"),
                    },
                },
            })
            .to_string(),
        )
        .expect("escalate args");
        let escalated = dispatcher
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-private-supervisor",
                    name: "workgraph_policy_escalate",
                    args: &escalate,
                },
                &context,
            )
            .await;
        assert!(
            refused(&escalated),
            "an escalation naming a member private to a person as supervisor is refused: \
             {escalated:?}"
        );
        let bindings = service
            .list_attention(meerkat::AttentionListRequest::default())
            .await
            .expect("list attention");
        assert!(
            !bindings.attention.iter().any(|binding| {
                binding
                    .target
                    .owner_key()
                    .is_ok_and(|key| key.canonical().contains("private-helper"))
            }),
            "no binding names the private member"
        );

        let onto_free = reassign_args(&mover, SESSION_FREE);
        dispatcher
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-free-after-private",
                    name: "workgraph_attention_reassign",
                    args: &onto_free,
                },
                &context,
            )
            .await
            .expect("the binding stays where it was and still reassigns onto a free target");
        runtime.handle().stop().await.expect("stop");
    }

    /// The build of a member private to a person holds the bindings that
    /// name it, and that hold fails open: when the bindings cannot be read
    /// (here the admission's cross-process lock cannot be taken), the build
    /// goes on as it was asked and the fault is logged as an error.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_private_members_build_goes_on_when_its_bindings_cannot_be_read() {
        let (runtime, service, _dispatcher, dir, mob_id) = bootstrapped_tool_plane().await;
        let tools = MemberWorkGraphTools::default();
        tools.bind(Some(&service), &meerkat_mob::MobId::from(mob_id.as_str()));
        // The lock file's path is a directory: no admission can be taken.
        *tools
            .admission_slot()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(
            crate::workgraph_admission::WorkGraphAdmission::new(
                runtime.handle(),
                None,
                Some(dir.path().to_path_buf()),
            ),
        ));
        let noop: crate::mob_handle_runtime::PreBuildHook =
            Arc::new(|_req: &mut meerkat_core::service::CreateSessionRequest| {
                Box::pin(async { Ok(()) })
            });
        let hook = tools.after_hook(noop);
        let mut request = meerkat_core::service::CreateSessionRequest {
            model: "gpt-5.5".to_string(),
            prompt: meerkat_core::types::ContentInput::Text("hello".to_string()),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            build: Some(meerkat_core::service::SessionBuildOptions {
                mob_member_binding: Some(meerkat_core::MobMemberBinding {
                    mob_id: mob_id.clone(),
                    role: "worker".to_string(),
                    member: "private-helper".to_string(),
                }),
                ..Default::default()
            }),
            labels: Some(std::collections::BTreeMap::from([(
                crate::access::PRIVATE_TO_LABEL.to_string(),
                "console-caller:v1:someone".to_string(),
            )])),
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::default(),
            injected_context: Vec::new(),
        };

        let (answer, log) = crate::test_diagnostics::capture_warnings(hook(&mut request)).await;

        answer.expect("the build of the private member goes on");
        assert!(
            log.contains("ERROR") && log.contains("private-helper"),
            "the fault is logged as an error that names the member: {log}"
        );
        runtime.handle().stop().await.expect("stop");
    }

    /// A member of a mob the launch composes beside its launch mob is
    /// refused a reassign and an escalation by the WorkGraph tools its build
    /// carries, with the goal's attention in the call, whether a scope is
    /// bound for the launch mob or not; every other call reaches the
    /// member's own surface. The binding it would have moved stays where it
    /// was.
    #[tokio::test]
    async fn a_hosted_mobs_member_is_refused_a_reassign_and_an_escalation_whatever_is_bound() {
        const NOT_FOR_A_HOSTED_MOBS_MEMBER: &str =
            "is not available to a member of a mob this gateway hosts beside its launch mob";
        let hosted_mob = unique_admission_mob_id();
        let hosted_mobs = crate::private_owners::HostedMobs::default();
        hosted_mobs.name(&hosted_mob);
        let tools = MemberWorkGraphTools::default();
        tools.refuse_guarded_calls_of_members_of(hosted_mobs);
        // The member's own surface, over its own mob's realm, as Meerkat's
        // provisioner puts it on the build.
        let service = ephemeral_workgraph_service(&hosted_mob);
        let mover = create_session_goal(
            &service,
            "mover",
            SESSION_MOVER,
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
        let context = witness_context(&service, &mover.attention.binding_id).await;
        let noop: crate::mob_handle_runtime::PreBuildHook =
            Arc::new(|_req: &mut meerkat_core::service::CreateSessionRequest| {
                Box::pin(async { Ok(()) })
            });
        let hook = tools.after_hook(noop);

        let mut wrong = Vec::new();
        for launch_scope_bound in [false, true] {
            if launch_scope_bound {
                let launch_mob = unique_admission_mob_id();
                tools.bind(
                    Some(&ephemeral_workgraph_service(&launch_mob)),
                    &meerkat_mob::MobId::from(launch_mob.as_str()),
                );
            }
            let mut request = meerkat_core::service::CreateSessionRequest {
                model: "gpt-5.5".to_string(),
                prompt: meerkat_core::types::ContentInput::Text("hello".to_string()),
                system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
                max_tokens: None,
                event_tx: None,
                initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
                build: Some(meerkat_core::service::SessionBuildOptions {
                    mob_member_binding: Some(meerkat_core::MobMemberBinding {
                        mob_id: hosted_mob.clone(),
                        role: "worker".to_string(),
                        member: "desk".to_string(),
                    }),
                    workgraph_namespace_grant: Some(service.namespace_grant().clone()),
                    workgraph_tools: Some(Arc::new(WorkGraphToolSurface::new(service.clone()))),
                    ..Default::default()
                }),
                labels: None,
                deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::default(),
                injected_context: Vec::new(),
            };
            hook(&mut request)
                .await
                .expect("the member's build goes on");
            let plane = request
                .build
                .as_ref()
                .and_then(|build| build.workgraph_tools.clone())
                .expect("the build keeps its WorkGraph tools");

            let onto_free = reassign_args(&mover, SESSION_FREE);
            let escalate = serde_json::value::RawValue::from_string(
                serde_json::json!({
                    "id": mover.item.id,
                    "expected_revision": mover.item.revision,
                    "completion_policy": {"kind": "host_confirmed"},
                })
                .to_string(),
            )
            .expect("escalate args");
            for (name, args) in [
                ("workgraph_attention_reassign", &onto_free),
                ("workgraph_policy_escalate", &escalate),
            ] {
                let answer = plane
                    .dispatch_with_context(
                        meerkat_core::types::ToolCallView {
                            id: "call-of-a-hosted-member",
                            name,
                            args,
                        },
                        &context,
                    )
                    .await;
                let refused = answer
                    .as_ref()
                    .err()
                    .is_some_and(|error| error.to_string().contains(NOT_FOR_A_HOSTED_MOBS_MEMBER));
                if !refused {
                    wrong.push(format!(
                        "{name} of a hosted mob's member is not refused (the launch mob's scope \
                         bound: {launch_scope_bound}): {answer:?}"
                    ));
                }
            }
            let title = format!("an item of the hosted mob's member ({launch_scope_bound})");
            let create = serde_json::value::RawValue::from_string(
                serde_json::json!({ "title": title }).to_string(),
            )
            .expect("create args");
            let created = plane
                .dispatch_with_context(
                    meerkat_core::types::ToolCallView {
                        id: "call-create",
                        name: "workgraph_create",
                        args: &create,
                    },
                    &meerkat_core::agent::ToolDispatchContext::default(),
                )
                .await;
            if created.is_err() {
                wrong.push(format!(
                    "a create of a hosted mob's member does not reach its own surface: {created:?}"
                ));
            }
        }
        let bindings = service
            .list_attention(meerkat::AttentionListRequest::default())
            .await
            .expect("list attention");
        let moved = bindings.attention.iter().any(|binding| {
            binding.binding_id != mover.attention.binding_id
                || !matches!(binding.status, meerkat::WorkAttentionStatus::Active)
        });
        if moved {
            wrong.push(format!(
                "the goal's binding did not stay as it was: {:?}",
                bindings.attention
            ));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// An UNFILLED admission slot (non-mob embedder: no runtime, no roster)
    /// forwards without any meta-side occupancy check. Since meerkat
    /// 0.7.25 (ask 25) the STORE owns binding uniqueness, so the forwarded
    /// duplicate-target reassign is rejected UPSTREAM with a typed conflict
    /// naming the occupant — the invariant holds even where meta's
    /// defense-in-depth admission is absent. (Pre-0.7.25 this test asserted
    /// the opposite: the unguarded forward LANDED, which is why the
    /// admission layer was load-bearing.)
    #[tokio::test]
    async fn unfilled_admission_slot_forwards_reassign_unguarded() {
        use meerkat_core::AgentToolDispatcher as _;

        let service = ephemeral_workgraph_service("unfilled-realm");
        let tools = ScopePinnedWorkGraphTools::new(&service);
        create_session_goal(
            &service,
            "occupant",
            SESSION_OCCUPIED,
            meerkat::WorkAttentionMode::Pursue,
        )
        .await;
        let mover = create_session_goal(
            &service,
            "mover",
            SESSION_MOVER,
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
        let context = witness_context(&service, &mover.attention.binding_id).await;

        let onto_occupied = reassign_args(&mover, SESSION_OCCUPIED);
        let error = tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-unguarded",
                    name: "workgraph_attention_reassign",
                    args: &onto_occupied,
                },
                &context,
            )
            .await
            .expect_err("store-owned uniqueness (0.7.25) rejects the unguarded duplicate");
        let detail = error.to_string();
        assert!(
            detail.contains("conflict"),
            "upstream rejection must be the typed uniqueness conflict: {detail}"
        );
        assert!(
            detail.contains("already targets"),
            "conflict must name the occupant binding: {detail}"
        );

        // A FREE target still forwards and lands — the unfilled slot only
        // means no meta-side pre-check, not a dead surface.
        let onto_free = reassign_args(&mover, SESSION_FREE);
        tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-unguarded-free",
                    name: "workgraph_attention_reassign",
                    args: &onto_free,
                },
                &context,
            )
            .await
            .expect("free-target reassign forwards through the unfilled slot");
    }

    /// Round-3 R1 (race): a tool-plane reassign and an RPC `goal/create`
    /// aimed at the same free target must admit exactly one — both sides
    /// hold the SAME runtime-wide admission across their check-then-act
    /// windows, so whichever acquires second sees the other's binding.
    #[tokio::test(flavor = "multi_thread")]
    async fn tool_reassign_and_rpc_goal_create_racing_admit_exactly_one() {
        let (runtime, service, dispatcher, _dir, _mob_id) = bootstrapped_tool_plane().await;
        let mover = create_session_goal(
            &service,
            "mover",
            SESSION_MOVER,
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
        let context = witness_context(&service, &mover.attention.binding_id).await;
        let admission = runtime.workgraph_admission();

        let tool_side = {
            let dispatcher = Arc::clone(&dispatcher);
            let args = reassign_args(&mover, SESSION_FREE);
            tokio::spawn(async move {
                dispatcher
                    .dispatch_with_context(
                        meerkat_core::types::ToolCallView {
                            id: "call-race",
                            name: "workgraph_attention_reassign",
                            args: &args,
                        },
                        &context,
                    )
                    .await
            })
        };
        let rpc_side = {
            let service = service.clone();
            tokio::spawn(async move {
                crate::rpc::workgraph_methods::handle_workgraph_method(
                    Some(&service),
                    &admission,
                    crate::rpc::workgraph_methods::WorkgraphSurface::HostStdin,
                    "meta/workgraph/goal/create",
                    &serde_json::json!({
                        "title": "racer",
                        "target": { "kind": "session", "session_id": SESSION_FREE },
                    }),
                )
                .await
            })
        };
        let (tool_result, rpc_result) = tokio::join!(tool_side, rpc_side);
        let (tool_result, rpc_result) = (tool_result.expect("join"), rpc_result.expect("join"));

        let successes = usize::from(tool_result.is_ok()) + usize::from(rpc_result.is_ok());
        assert_eq!(
            successes,
            1,
            "exactly one side wins the target: tool={:?} rpc={rpc_result:?}",
            tool_result
                .as_ref()
                .map(|_| "ok")
                .map_err(ToString::to_string),
        );
        // The loser lost to the occupancy check, not to some other failure.
        match (&tool_result, &rpc_result) {
            (Err(error), Ok(_)) => {
                assert_eq!(
                    error.structured_data().expect("conflict data")["kind"],
                    serde_json::json!("workgraph_conflict"),
                    "{error}"
                );
            }
            (Ok(_), Err(error)) => {
                assert_eq!(error.code, crate::rpc::WORKGRAPH_CONFLICT_CODE, "{error:?}");
            }
            other => panic!("exactly one winner expected: {other:?}"),
        }
        runtime.handle().stop().await.expect("stop");
    }

    // -- Round-3 R3: cross-process serialization on shared sqlite stores ----

    /// Two admission instances (two processes in real life) sharing one
    /// sidecar serialize: the second `acquire` waits until the first permit
    /// drops. The in-process gates are DISJOINT here, so only the sidecar
    /// can be providing the exclusion.
    #[tokio::test(flavor = "multi_thread")]
    async fn admissions_sharing_a_sidecar_serialize_like_two_processes() {
        let (runtime, _service, _dispatcher, dir, _mob_id) = bootstrapped_tool_plane().await;
        let sidecar = crate::workgraph_admission::workgraph_admission_sidecar_path(dir.path());
        let first = crate::workgraph_admission::WorkGraphAdmission::new(
            runtime.handle(),
            runtime.session_service().cloned(),
            Some(sidecar.clone()),
        );
        let second = crate::workgraph_admission::WorkGraphAdmission::new(
            runtime.handle(),
            runtime.session_service().cloned(),
            Some(sidecar),
        );

        let permit = first.acquire().await.expect("first admission");
        let waiter = tokio::spawn(async move { second.acquire().await.map(|_| ()) });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            !waiter.is_finished(),
            "second admission must wait on the sidecar while the first permit is held"
        );

        drop(permit);
        waiter
            .await
            .expect("join")
            .expect("released sidecar admits the waiter");
        runtime.handle().stop().await.expect("stop");
    }

    // -- Round-4 Q2: normalize member targets to owner form at write --------

    async fn spawn_helper_member(runtime: &crate::MobRuntime) -> meerkat_core::types::SessionId {
        runtime
            .handle()
            .spawn_spec(meerkat_mob::SpawnMemberSpec::new("worker", "helper"))
            .await
            .expect("spawn member");
        runtime
            .handle()
            .resolve_bridge_session_id_observation(&meerkat_mob::ids::AgentIdentity::from("helper"))
            .await
            .expect("member bridge session id")
    }

    async fn rpc_goal_create(
        service: &WorkGraphService,
        admission: &crate::workgraph_admission::WorkGraphAdmission,
        title: &str,
        target: serde_json::Value,
    ) -> Result<serde_json::Value, crate::rpc::JsonRpcError> {
        crate::rpc::workgraph_methods::handle_workgraph_method(
            Some(service),
            admission,
            crate::rpc::workgraph_methods::WorkgraphSurface::HostStdin,
            "meta/workgraph/goal/create",
            &serde_json::json!({ "title": title, "target": target }),
        )
        .await
    }

    /// Round-4 Q2 + round-5 S1: the roster is PROCESS-local, so in the
    /// documented two-process deployment (gateway + library-mode runtime on
    /// one state dir) a co-process whose roster has never seen the member
    /// used to write raw SESSION-form rows for it — invisible to every
    /// identity-form occupancy check. The admission now resolves session →
    /// member through the SHARED session store's
    /// `session_metadata.mob_member_binding` when the roster misses, so the
    /// blind co-process (a) lowers its own session-form create to the
    /// member's OWNER form, (b) refuses duplicates against that owner-form
    /// row in BOTH spellings, and (c) still leaves a genuinely non-member
    /// session in session form (no aliasing exists for it).
    #[tokio::test(flavor = "multi_thread")]
    async fn blind_roster_admission_resolves_members_through_the_shared_session_store() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mob_id = unique_admission_mob_id();
        let (runtime_knows, service, _dispatcher) =
            durable_tool_plane_for(&mob_id, dir.path()).await;
        let session_id = spawn_helper_member(&runtime_knows).await;
        // Succession through the real lifecycle: the roster-owning incumbent
        // stands down (terminal shutdown releases its supervisor route), then
        // the roster-blind co-runtime bootstraps the SAME mob id ordinarily.
        // The blind plane must share the id - store-based member resolution
        // filters bindings by the resolving runtime's own mob id.
        let knows_service = runtime_knows.session_service().cloned();
        runtime_knows
            .handle()
            .shutdown()
            .await
            .expect("incumbent stands down before the blind co-runtime boots");

        // The "co-process": same mob definition, no members ever spawned.
        let (runtime_blind, _service_b, _dispatcher_b) =
            durable_tool_plane_for(&mob_id, dir.path()).await;
        assert!(
            runtime_blind
                .handle()
                .resolve_bridge_session_id_observation(&meerkat_mob::ids::AgentIdentity::from(
                    "helper"
                ))
                .await
                .is_none(),
            "the co-process fixture must not know the member"
        );
        let sidecar = crate::workgraph_admission::workgraph_admission_sidecar_path(dir.path());
        // The blind admission reads the member-knowing runtime's session
        // service: in the real deployment both processes hold their own
        // service instance over ONE shared session store, and
        // `load_persisted_session` is the store read this models.
        let blind = crate::workgraph_admission::WorkGraphAdmission::new(
            runtime_blind.handle(),
            knows_service.clone(),
            Some(sidecar),
        );

        // (a) The blind process's OWN session-form create resolves the
        // member through the shared store and lands owner-form.
        let created = rpc_goal_create(
            &service,
            &blind,
            "session-form in from the blind co-process, owner-form stored",
            serde_json::json!({ "kind": "session", "session_id": session_id.to_string() }),
        )
        .await
        .expect("the blind admission lowers via the shared session store");
        assert_eq!(
            created["attention"]["target"]["kind"],
            serde_json::json!("lowered_owner"),
            "{created:#?}"
        );
        assert_eq!(
            created["attention"]["target"]["owner_key"]["id"],
            serde_json::json!(format!("mob/{mob_id}/agent/helper")),
        );
        let occupant = created["attention"]["binding_id"].as_str().unwrap();

        // (b) Duplicates are refused against the owner-form row in both
        // spellings, still roster-blind.
        let error = rpc_goal_create(
            &service,
            &blind,
            "identity-form duplicate via the blind co-process",
            serde_json::json!({ "kind": "identity", "identity": "helper" }),
        )
        .await
        .expect_err("the blind admission must refuse the identity-form duplicate");
        assert_eq!(error.code, crate::rpc::WORKGRAPH_CONFLICT_CODE, "{error:?}");
        assert!(
            error.message.contains(occupant),
            "conflict must name the occupying binding: {error:?}"
        );
        let error = rpc_goal_create(
            &service,
            &blind,
            "session-form duplicate via the blind co-process",
            serde_json::json!({ "kind": "session", "session_id": session_id.to_string() }),
        )
        .await
        .expect_err("the blind admission must refuse the session-form duplicate");
        assert_eq!(error.code, crate::rpc::WORKGRAPH_CONFLICT_CODE, "{error:?}");

        // (c) A session neither roster nor store knows keeps its session
        // form: it is genuinely not a member, so no aliasing exists.
        let non_member = rpc_goal_create(
            &service,
            &blind,
            "non-member session goal",
            serde_json::json!({ "kind": "session", "session_id": SESSION_FREE }),
        )
        .await
        .expect("a non-member session create is admitted");
        assert_eq!(
            non_member["attention"]["target"]["kind"],
            serde_json::json!("session"),
            "{non_member:#?}"
        );

        runtime_blind.handle().stop().await.expect("stop");
    }

    /// Round-4 Q2 (mid-respawn): the same blind window exists IN-process
    /// while a member is absent from the roster. The owner-form row written
    /// while the member existed must still refuse an identity-form duplicate
    /// after the member has left the roster.
    #[tokio::test(flavor = "multi_thread")]
    async fn occupancy_check_holds_while_the_member_is_absent_from_the_roster() {
        let (runtime, service, _dispatcher, _dir, _mob_id) = bootstrapped_tool_plane().await;
        let session_id = spawn_helper_member(&runtime).await;
        let admission = runtime.workgraph_admission();

        let created = rpc_goal_create(
            &service,
            &admission,
            "written while the member was rostered",
            serde_json::json!({ "kind": "session", "session_id": session_id.to_string() }),
        )
        .await
        .expect("create goal");
        assert_eq!(
            created["attention"]["target"]["kind"],
            serde_json::json!("lowered_owner"),
            "{created:#?}"
        );

        // The respawn window: the member leaves the roster, its binding
        // stays. An idle member disposes promptly after retire.
        runtime
            .handle()
            .retire(meerkat_mob::ids::AgentIdentity::from("helper"))
            .await
            .expect("retire member");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while runtime
            .handle()
            .resolve_bridge_session_id_observation(&meerkat_mob::ids::AgentIdentity::from("helper"))
            .await
            .is_some()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "retired member should leave the roster"
            );
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }

        let error = rpc_goal_create(
            &service,
            &admission,
            "duplicate during the respawn window",
            serde_json::json!({ "kind": "identity", "identity": "helper" }),
        )
        .await
        .expect_err("the occupancy check must not depend on the roster");
        assert_eq!(error.code, crate::rpc::WORKGRAPH_CONFLICT_CODE, "{error:?}");
        runtime.handle().stop().await.expect("stop");
    }

    /// Round-4 Q2 (tool plane): a witnessed reassign whose session target
    /// addresses a roster member forwards with the target lowered to owner
    /// form — the tool plane writes the same spelling as the RPC arms.
    #[tokio::test(flavor = "multi_thread")]
    async fn tool_plane_reassign_lowers_member_session_targets_to_owner_form() {
        let (runtime, service, dispatcher, _dir, mob_id) = bootstrapped_tool_plane().await;
        let session_id = spawn_helper_member(&runtime).await;
        let mover = create_session_goal(
            &service,
            "mover",
            SESSION_MOVER,
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
        let context = witness_context(&service, &mover.attention.binding_id).await;

        let onto_member = reassign_args(&mover, &session_id.to_string());
        dispatcher
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-member-target",
                    name: "workgraph_attention_reassign",
                    args: &onto_member,
                },
                &context,
            )
            .await
            .expect("reassign onto the member succeeds");

        let bindings = service
            .list_attention(meerkat::AttentionListRequest::default())
            .await
            .expect("list attention");
        let member_binding = bindings
            .attention
            .iter()
            .find(|binding| matches!(binding.status, meerkat::WorkAttentionStatus::Active))
            .expect("the moved binding is active");
        assert_eq!(
            member_binding
                .target
                .owner_key()
                .expect("owner key")
                .canonical(),
            format!("agent:mob/{mob_id}/agent/helper"),
            "tool-plane writes must store the owner form for members"
        );
        runtime.handle().stop().await.expect("stop");
    }

    // -- Round-4 Q3: witness-less reassigns never take the admission --------

    /// Round-4 Q3: upstream denies a witness-less
    /// `workgraph_attention_reassign` before any store access, on BOTH entry
    /// points (plain `dispatch` funnels into a default, witness-less
    /// context). The wrapper must forward such calls WITHOUT taking the
    /// runtime-wide admission — proven by holding the admission for the
    /// whole test: the witness-less call still completes with upstream's
    /// denial, while a witnessed call queues on the held gate.
    #[tokio::test(flavor = "multi_thread")]
    async fn witnessless_reassign_forwards_without_taking_the_admission() {
        let (runtime, service, dispatcher, _dir, _mob_id) = bootstrapped_tool_plane().await;
        let mover = create_session_goal(
            &service,
            "mover",
            SESSION_MOVER,
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
        let admission = runtime.workgraph_admission();
        let held = admission.acquire().await.expect("hold the admission");

        let args = reassign_args(&mover, SESSION_FREE);
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            dispatcher.dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-no-witness-context",
                    name: "workgraph_attention_reassign",
                    args: &args,
                },
                &meerkat_core::agent::ToolDispatchContext::default(),
            ),
        )
        .await
        .expect("witness-less reassign must not wait on the held admission")
        .expect_err("upstream denies a witness-less reassign");
        assert!(
            matches!(error, meerkat_core::ToolError::AccessDenied { .. }),
            "expected upstream's access denial, got: {error}"
        );

        let error = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            dispatcher.dispatch(meerkat_core::types::ToolCallView {
                id: "call-no-witness-plain",
                name: "workgraph_attention_reassign",
                args: &args,
            }),
        )
        .await
        .expect("plain dispatch must not wait on the held admission either")
        .expect_err("upstream denies the witness-less plain dispatch too");
        assert!(
            matches!(error, meerkat_core::ToolError::AccessDenied { .. }),
            "expected upstream's access denial, got: {error}"
        );

        // A WITNESSED reassign still admits: it must wait on the held gate,
        // then complete once the permit drops.
        let witnessed = {
            let dispatcher = Arc::clone(&dispatcher);
            let context = witness_context(&service, &mover.attention.binding_id).await;
            let args = reassign_args(&mover, SESSION_FREE);
            tokio::spawn(async move {
                dispatcher
                    .dispatch_with_context(
                        meerkat_core::types::ToolCallView {
                            id: "call-witnessed",
                            name: "workgraph_attention_reassign",
                            args: &args,
                        },
                        &context,
                    )
                    .await
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            !witnessed.is_finished(),
            "a witnessed reassign must wait on the held admission"
        );
        drop(held);
        witnessed
            .await
            .expect("join")
            .expect("witnessed reassign admits and succeeds onto the free target");
        runtime.handle().stop().await.expect("stop");
    }

    // -- Round-6: owner-spelled session targets + resolution cost ----------

    /// A member session spelled as an OWNER key — the round-6 bypass form:
    /// same canonical occupancy key as `{kind:"session"}`, different target
    /// variant.
    fn owner_spelled_session_target(session_id: &str) -> serde_json::Value {
        serde_json::json!({
            "kind": "owner",
            "owner_key": { "kind": "session", "id": session_id },
        })
    }

    /// Session-service stand-in for the admission's ONE read seam,
    /// `load_persisted_session`: counts store reads and either delegates to
    /// a real service (the round-6 resolution-cache tests) or fails every
    /// read (the fail-closed tests). Every other session-service surface is
    /// inert — the admission never touches it.
    struct AdmissionStoreProbe {
        delegate: Option<Arc<dyn meerkat_mob::MobSessionService>>,
        loads: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::service::SessionService for AdmissionStoreProbe {
        async fn create_session(
            &self,
            _req: meerkat_core::service::CreateSessionRequest,
        ) -> Result<meerkat_core::types::RunResult, meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::Unsupported(
                "create_session".to_string(),
            ))
        }

        async fn start_turn(
            &self,
            _id: &meerkat_core::types::SessionId,
            _req: meerkat_core::service::StartTurnRequest,
        ) -> Result<meerkat_core::types::RunResult, meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::Unsupported(
                "start_turn".to_string(),
            ))
        }

        async fn interrupt(
            &self,
            _id: &meerkat_core::types::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }

        async fn read(
            &self,
            id: &meerkat_core::types::SessionId,
        ) -> Result<meerkat_core::service::SessionView, meerkat_core::service::SessionError>
        {
            Err(meerkat_core::service::SessionError::NotFound { id: id.clone() })
        }

        async fn list(
            &self,
            _query: meerkat_core::service::SessionQuery,
        ) -> Result<Vec<meerkat_core::service::SessionSummary>, meerkat_core::service::SessionError>
        {
            Ok(Vec::new())
        }

        async fn archive(
            &self,
            _id: &meerkat_core::types::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl meerkat_core::service::SessionServiceCommsExt for AdmissionStoreProbe {}

    #[async_trait::async_trait]
    impl meerkat_core::service::SessionServiceControlExt for AdmissionStoreProbe {
        async fn append_system_context(
            &self,
            _id: &meerkat_core::types::SessionId,
            _req: meerkat_core::service::AppendSystemContextRequest,
        ) -> Result<
            meerkat_core::service::AppendSystemContextResult,
            meerkat_core::service::SessionControlError,
        > {
            Err(meerkat_core::service::SessionError::Unsupported(
                "append_system_context".to_string(),
            )
            .into())
        }

        async fn stage_tool_results(
            &self,
            _id: &meerkat_core::types::SessionId,
            _req: meerkat_core::service::StageToolResultsRequest,
        ) -> Result<
            meerkat_core::service::StageToolResultsResult,
            meerkat_core::service::SessionError,
        > {
            Err(meerkat_core::service::SessionError::Unsupported(
                "stage_tool_results".to_string(),
            ))
        }
    }

    #[async_trait::async_trait]
    impl meerkat_core::service::SessionServiceHistoryExt for AdmissionStoreProbe {
        async fn read_history(
            &self,
            id: &meerkat_core::types::SessionId,
            _query: meerkat_core::service::SessionHistoryQuery,
        ) -> Result<meerkat_core::service::SessionHistoryPage, meerkat_core::service::SessionError>
        {
            Err(meerkat_core::service::SessionError::NotFound { id: id.clone() })
        }
    }

    #[async_trait::async_trait]
    impl meerkat_mob::MobSessionService for AdmissionStoreProbe {
        // This double builds no comms of its own.
        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn subscribe_session_activity(
            &self,
            _session_id: &meerkat_core::SessionId,
        ) -> Result<meerkat_mob::MemberSessionActivity, meerkat_core::SessionError> {
            // This double's sessions never report an active turn.
            Ok(meerkat_mob::MemberSessionActivity::inactive())
        }

        // In-memory double (meerkat 0.8.47): export visibility is its durable source.
        async fn observe_live_durable_source(
            &self,
            session_id: &meerkat_core::SessionId,
        ) -> Result<meerkat_mob::LiveDurableSourceObservation, meerkat_core::SessionError> {
            meerkat_mob::observe_live_durable_source_via_projection_visibility(self, session_id)
                .await
        }

        // In-memory double: `read` is its published state (meerkat 0.8.45).
        async fn observe_member_status_view(
            &self,
            session_id: &meerkat_core::SessionId,
        ) -> Result<meerkat_mob::MemberStatusSessionView, meerkat_core::SessionError> {
            meerkat_mob::observe_member_status_view_via_read(self, session_id).await
        }

        async fn commit_live_delegation_final_transcript(
            &self,
            _machine: &meerkat_runtime::MeerkatMachine,
            _session_id: &meerkat_core::SessionId,
            _provisional: meerkat_core::ProvisionalLiveHandoff,
            _final_event: meerkat_core::RealtimeTranscriptEvent,
        ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, meerkat_core::SessionError>
        {
            Err(meerkat_core::SessionError::Unsupported(
                "admission probe has no Live commit authority".into(),
            ))
        }

        // meerkat 0.8.41 made `fork_persisted_session_at_turn_boundary` REQUIRED.
        // This double owns no durable transcript, so it refuses explicitly rather
        // than inheriting a forward it cannot honour.
        async fn commit_live_delegation_final_transcript_at_turn_boundary(
            &self,
            _machine: &meerkat_runtime::MeerkatMachine,
            _session_id: &meerkat_core::types::SessionId,
            _provisional: meerkat_core::ProvisionalLiveHandoff,
            _final_event: meerkat_core::RealtimeTranscriptEvent,
            _bound: std::time::Duration,
        ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, meerkat_core::SessionError>
        {
            Err(meerkat_core::SessionError::Unsupported(
                "admission probe has no live final transcript turn-boundary commit authority"
                    .into(),
            ))
        }

        async fn fork_persisted_session_at_turn_boundary(
            &self,
            _source_session_id: &meerkat_core::types::SessionId,
            _message_count: Option<usize>,
            _tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
            _target: meerkat_core::DurableSessionForkTarget,
            _bound: std::time::Duration,
        ) -> Result<meerkat_core::DurableForkAtTurnBoundary, meerkat_core::SessionError> {
            Err(meerkat_core::SessionError::Unsupported(
                "admission probe has no durable turn-boundary fork authority".into(),
            ))
        }

        // meerkat 0.8.30 made `enqueue_committed_parent_session_boundary_after_runtime_turn`
        // REQUIRED, deleting the default that returned `Unsupported` for a
        // persistent profile and `Ok(0)` otherwise. That default is exactly how
        // production wrappers silently inherited a hole that only a Turbo S
        // execution red found. This double is non-persistent, so `Ok(0)` is the
        // correct behaviour - but it is guarded rather than bare: a bare `Ok(0)`
        // is indistinguishable at the call site from "projected nothing because
        // there was nothing to project", so nothing could ever assert the
        // difference if this double later became persistent.
        async fn enqueue_committed_parent_session_boundary_after_runtime_turn(
            &self,
            session_id: &meerkat_core::types::SessionId,
            _runtime_adapter: &meerkat_runtime::MeerkatMachine,
        ) -> Result<usize, meerkat_core::service::SessionError> {
            if self.supports_persistent_sessions() {
                return Err(meerkat_core::service::SessionError::Unsupported(format!(
                    "AdmissionStoreProbe became persistent and must project the committed \
                     parent-session boundary through canonical session ownership \
                     for {session_id}"
                )));
            }
            Ok(0)
        }

        // 0.8.22 made `materialize_session_resume_verdict` REQUIRED, deliberately
        // without a default, so that a PERSISTENT decorator cannot inherit a
        // composition that converges nothing and silently resume from stale
        // committed authority after a power cut. This probe is non-persistent, so
        // it opts in EXPLICITLY through the public helper rather than hand-rolling
        // the composition. The helper is fail-closed: it refuses if
        // `supports_persistent_sessions()` is ever true here.
        async fn materialize_session_resume_verdict(
            &self,
            session_id: &meerkat_core::types::SessionId,
        ) -> Result<meerkat_mob::SessionResumeVerdict, meerkat_core::service::SessionError>
        {
            meerkat_mob::materialize_nonpersistent_session_resume_verdict(self, session_id).await
        }
        // meerkat 0.8.22 deleted `prepare_session_for_resume` from this trait.
        // Durable-tail convergence now lives inside `PersistentSessionService`'s
        // OVERRIDE of `materialize_session_resume_verdict`; the trait default
        // routes to `materialize_nonpersistent_session_resume_verdict`, which
        // only re-observes authority around `load_session_for_resume`.
        //
        // Inheriting that default is TRUTHFUL here, and only here, because this
        // probe is a direct implementer with no durable tail of its own: its
        // `delegate` is consulted for `load_persisted_session` alone, and every
        // construction site passes an `EphemeralSessionService`. A wrapper over
        // a persistent inner service must NOT inherit the default - it would
        // compile while silently dropping convergence.
        async fn observe_session_resume_authority(
            &self,
            _session_id: &meerkat_core::types::SessionId,
        ) -> Result<meerkat_mob::SessionResumeAuthority, meerkat_core::service::SessionError>
        {
            // Test double: truthfully an empty authority bundle (the ephemeral
            // arm of the meerkat 0.8.22 resume-verdict contract).
            Ok(meerkat_mob::SessionResumeAuthority::default())
        }
        async fn acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
            &self,
            _session_id: &meerkat_core::types::SessionId,
            _authority: &meerkat_core::CommittedSessionBoundaryAuthority,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::Unsupported(
                "test double does not acknowledge store-owned runtime boundaries".to_string(),
            ))
        }
        async fn load_session_for_resume(
            &self,
            session_id: &meerkat_core::types::SessionId,
        ) -> Result<meerkat_mob::ResumeSessionLoad, meerkat_core::service::SessionError> {
            // Truthful derived answer: this double's resume visibility IS its
            // typed reads' visibility (the meerkat-mob test-double idiom).
            if let Some(session) = self.load_persisted_session(session_id).await? {
                return Ok(meerkat_mob::ResumeSessionLoad::Active(Box::new(session)));
            }
            if let Some(session) = self.load_revivable_retired_session(session_id).await? {
                return Ok(meerkat_mob::ResumeSessionLoad::Revivable(Box::new(session)));
            }
            Ok(meerkat_mob::ResumeSessionLoad::Absent)
        }

        async fn create_session_under_runtime_turn_boundary(
            &self,
            req: meerkat_core::service::CreateSessionRequest,
        ) -> Result<meerkat_core::types::RunResult, meerkat_core::service::SessionError> {
            meerkat_core::SessionService::create_session(self, req).await
        }

        async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(
            &self,
            session_id: &meerkat_core::types::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            meerkat_core::SessionService::archive(self, session_id).await
        }

        async fn discard_live_session_under_runtime_turn_boundary(
            &self,
            _session_id: &meerkat_core::types::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }

        async fn load_persisted_session(
            &self,
            session_id: &meerkat_core::types::SessionId,
        ) -> Result<Option<meerkat_core::session::Session>, meerkat_core::service::SessionError>
        {
            self.loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match &self.delegate {
                Some(inner) => inner.load_persisted_session(session_id).await,
                None => Err(meerkat_core::service::SessionError::Unsupported(
                    "simulated session-store outage".to_string(),
                )),
            }
        }
    }

    /// Adoption simulator for the round-7 memo test: routes
    /// `load_persisted_session` to one of two probes based on a flag, so a
    /// single session id can flip non-member → member (and back) exactly the
    /// way `resume_session` adoption re-stamps the binding.
    struct SwitchableStore {
        probe_pre: AdmissionStoreProbe,
        probe_post: AdmissionStoreProbe,
        adopted: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::service::SessionService for SwitchableStore {
        async fn create_session(
            &self,
            _req: meerkat_core::service::CreateSessionRequest,
        ) -> Result<meerkat_core::types::RunResult, meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::Unsupported(
                "create_session".to_string(),
            ))
        }

        async fn start_turn(
            &self,
            _id: &meerkat_core::types::SessionId,
            _req: meerkat_core::service::StartTurnRequest,
        ) -> Result<meerkat_core::types::RunResult, meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::Unsupported(
                "start_turn".to_string(),
            ))
        }

        async fn interrupt(
            &self,
            _id: &meerkat_core::types::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }

        async fn read(
            &self,
            id: &meerkat_core::types::SessionId,
        ) -> Result<meerkat_core::service::SessionView, meerkat_core::service::SessionError>
        {
            Err(meerkat_core::service::SessionError::NotFound { id: id.clone() })
        }

        async fn list(
            &self,
            _query: meerkat_core::service::SessionQuery,
        ) -> Result<Vec<meerkat_core::service::SessionSummary>, meerkat_core::service::SessionError>
        {
            Ok(Vec::new())
        }

        async fn archive(
            &self,
            _id: &meerkat_core::types::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }
    }

    #[async_trait::async_trait]
    impl meerkat_core::service::SessionServiceCommsExt for SwitchableStore {}

    #[async_trait::async_trait]
    impl meerkat_core::service::SessionServiceControlExt for SwitchableStore {
        async fn append_system_context(
            &self,
            _id: &meerkat_core::types::SessionId,
            _req: meerkat_core::service::AppendSystemContextRequest,
        ) -> Result<
            meerkat_core::service::AppendSystemContextResult,
            meerkat_core::service::SessionControlError,
        > {
            Err(meerkat_core::service::SessionError::Unsupported(
                "append_system_context".to_string(),
            )
            .into())
        }

        async fn stage_tool_results(
            &self,
            _id: &meerkat_core::types::SessionId,
            _req: meerkat_core::service::StageToolResultsRequest,
        ) -> Result<
            meerkat_core::service::StageToolResultsResult,
            meerkat_core::service::SessionError,
        > {
            Err(meerkat_core::service::SessionError::Unsupported(
                "stage_tool_results".to_string(),
            ))
        }
    }

    #[async_trait::async_trait]
    impl meerkat_core::service::SessionServiceHistoryExt for SwitchableStore {
        async fn read_history(
            &self,
            id: &meerkat_core::types::SessionId,
            _query: meerkat_core::service::SessionHistoryQuery,
        ) -> Result<meerkat_core::service::SessionHistoryPage, meerkat_core::service::SessionError>
        {
            Err(meerkat_core::service::SessionError::NotFound { id: id.clone() })
        }
    }

    #[async_trait::async_trait]
    impl meerkat_mob::MobSessionService for SwitchableStore {
        // This double builds no comms of its own.
        fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
            meerkat_core::SessionCommsIdentityRoot::NotKept
        }

        async fn subscribe_session_activity(
            &self,
            _session_id: &meerkat_core::SessionId,
        ) -> Result<meerkat_mob::MemberSessionActivity, meerkat_core::SessionError> {
            // This double's sessions never report an active turn.
            Ok(meerkat_mob::MemberSessionActivity::inactive())
        }

        // In-memory double (meerkat 0.8.47): export visibility is its durable source.
        async fn observe_live_durable_source(
            &self,
            session_id: &meerkat_core::SessionId,
        ) -> Result<meerkat_mob::LiveDurableSourceObservation, meerkat_core::SessionError> {
            meerkat_mob::observe_live_durable_source_via_projection_visibility(self, session_id)
                .await
        }

        // In-memory double: `read` is its published state (meerkat 0.8.45).
        async fn observe_member_status_view(
            &self,
            session_id: &meerkat_core::SessionId,
        ) -> Result<meerkat_mob::MemberStatusSessionView, meerkat_core::SessionError> {
            meerkat_mob::observe_member_status_view_via_read(self, session_id).await
        }

        async fn commit_live_delegation_final_transcript(
            &self,
            _machine: &meerkat_runtime::MeerkatMachine,
            _session_id: &meerkat_core::SessionId,
            _provisional: meerkat_core::ProvisionalLiveHandoff,
            _final_event: meerkat_core::RealtimeTranscriptEvent,
        ) -> Result<meerkat_core::FinalLiveUserTranscriptCommitEvidence, meerkat_core::SessionError>
        {
            Err(meerkat_core::SessionError::Unsupported(
                "switchable store has no Live commit authority".into(),
            ))
        }

        // meerkat 0.8.41 made `fork_persisted_session_at_turn_boundary` REQUIRED.
        // This double owns no durable transcript, so it refuses explicitly rather
        // than inheriting a forward it cannot honour.
        async fn commit_live_delegation_final_transcript_at_turn_boundary(
            &self,
            _machine: &meerkat_runtime::MeerkatMachine,
            _session_id: &meerkat_core::types::SessionId,
            _provisional: meerkat_core::ProvisionalLiveHandoff,
            _final_event: meerkat_core::RealtimeTranscriptEvent,
            _bound: std::time::Duration,
        ) -> Result<meerkat_core::LiveFinalTranscriptCommitAtTurnBoundary, meerkat_core::SessionError>
        {
            Err(meerkat_core::SessionError::Unsupported(
                "switchable store has no live final transcript turn-boundary commit authority"
                    .into(),
            ))
        }

        async fn fork_persisted_session_at_turn_boundary(
            &self,
            _source_session_id: &meerkat_core::types::SessionId,
            _message_count: Option<usize>,
            _tool_access_policy: Option<meerkat_core::ops::ToolAccessPolicy>,
            _target: meerkat_core::DurableSessionForkTarget,
            _bound: std::time::Duration,
        ) -> Result<meerkat_core::DurableForkAtTurnBoundary, meerkat_core::SessionError> {
            Err(meerkat_core::SessionError::Unsupported(
                "switchable store has no durable turn-boundary fork authority".into(),
            ))
        }

        // meerkat 0.8.30 made `enqueue_committed_parent_session_boundary_after_runtime_turn`
        // REQUIRED, deleting the default that returned `Unsupported` for a
        // persistent profile and `Ok(0)` otherwise. That default is exactly how
        // production wrappers silently inherited a hole that only a Turbo S
        // execution red found. This double is non-persistent, so `Ok(0)` is the
        // correct behaviour - but it is guarded rather than bare: a bare `Ok(0)`
        // is indistinguishable at the call site from "projected nothing because
        // there was nothing to project", so nothing could ever assert the
        // difference if this double later became persistent.
        async fn enqueue_committed_parent_session_boundary_after_runtime_turn(
            &self,
            session_id: &meerkat_core::types::SessionId,
            _runtime_adapter: &meerkat_runtime::MeerkatMachine,
        ) -> Result<usize, meerkat_core::service::SessionError> {
            if self.supports_persistent_sessions() {
                return Err(meerkat_core::service::SessionError::Unsupported(format!(
                    "SwitchableStore became persistent and must project the committed \
                     parent-session boundary through canonical session ownership \
                     for {session_id}"
                )));
            }
            Ok(0)
        }

        // 0.8.22 made `materialize_session_resume_verdict` REQUIRED, deliberately
        // without a default, so that a PERSISTENT decorator cannot inherit a
        // composition that converges nothing and silently resume from stale
        // committed authority after a power cut. This probe is non-persistent, so
        // it opts in EXPLICITLY through the public helper rather than hand-rolling
        // the composition. The helper is fail-closed: it refuses if
        // `supports_persistent_sessions()` is ever true here.
        async fn materialize_session_resume_verdict(
            &self,
            session_id: &meerkat_core::types::SessionId,
        ) -> Result<meerkat_mob::SessionResumeVerdict, meerkat_core::service::SessionError>
        {
            meerkat_mob::materialize_nonpersistent_session_resume_verdict(self, session_id).await
        }
        // Same 0.8.22 transition as `AdmissionStoreProbe` above:
        // `prepare_session_for_resume` is gone from the trait, and inheriting
        // the non-persistent `materialize_session_resume_verdict` default is
        // truthful because this switch only routes `load_persisted_session`
        // between two ephemeral-backed probes - it owns no durable tail to
        // converge.
        async fn observe_session_resume_authority(
            &self,
            _session_id: &meerkat_core::types::SessionId,
        ) -> Result<meerkat_mob::SessionResumeAuthority, meerkat_core::service::SessionError>
        {
            // Test double: truthfully an empty authority bundle (the ephemeral
            // arm of the meerkat 0.8.22 resume-verdict contract).
            Ok(meerkat_mob::SessionResumeAuthority::default())
        }
        async fn acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary(
            &self,
            _session_id: &meerkat_core::types::SessionId,
            _authority: &meerkat_core::CommittedSessionBoundaryAuthority,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::Unsupported(
                "test double does not acknowledge store-owned runtime boundaries".to_string(),
            ))
        }
        async fn load_session_for_resume(
            &self,
            session_id: &meerkat_core::types::SessionId,
        ) -> Result<meerkat_mob::ResumeSessionLoad, meerkat_core::service::SessionError> {
            // Truthful derived answer: this double's resume visibility IS its
            // typed reads' visibility (the meerkat-mob test-double idiom).
            if let Some(session) = self.load_persisted_session(session_id).await? {
                return Ok(meerkat_mob::ResumeSessionLoad::Active(Box::new(session)));
            }
            if let Some(session) = self.load_revivable_retired_session(session_id).await? {
                return Ok(meerkat_mob::ResumeSessionLoad::Revivable(Box::new(session)));
            }
            Ok(meerkat_mob::ResumeSessionLoad::Absent)
        }

        async fn create_session_under_runtime_turn_boundary(
            &self,
            req: meerkat_core::service::CreateSessionRequest,
        ) -> Result<meerkat_core::types::RunResult, meerkat_core::service::SessionError> {
            meerkat_core::SessionService::create_session(self, req).await
        }

        async fn archive_with_mob_lifecycle_authority_under_runtime_turn_boundary(
            &self,
            session_id: &meerkat_core::types::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            meerkat_core::SessionService::archive(self, session_id).await
        }

        async fn discard_live_session_under_runtime_turn_boundary(
            &self,
            _session_id: &meerkat_core::types::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }

        async fn load_persisted_session(
            &self,
            session_id: &meerkat_core::types::SessionId,
        ) -> Result<Option<meerkat_core::session::Session>, meerkat_core::service::SessionError>
        {
            if self.adopted.load(std::sync::atomic::Ordering::SeqCst) {
                self.probe_post.load_persisted_session(session_id).await
            } else {
                self.probe_pre.load_persisted_session(session_id).await
            }
        }
    }

    /// Round-6 T1 (RPC write side): a member session spelled as an owner key
    /// must lower to the member's agent-owner form on `goal/create` — stored
    /// verbatim it would be a session-spelled `LoweredOwner` row invisible
    /// to identity-form occupancy checks in a roster-blind process. The
    /// lowered row then conflicts with an identity-form duplicate.
    #[tokio::test(flavor = "multi_thread")]
    async fn owner_spelled_member_session_lowers_to_owner_form_on_goal_create() {
        let (runtime, service, _dispatcher, _dir, mob_id) = bootstrapped_tool_plane().await;
        let session_id = spawn_helper_member(&runtime).await;
        let admission = runtime.workgraph_admission();

        let created = rpc_goal_create(
            &service,
            &admission,
            "owner-spelled member session in, owner form stored",
            owner_spelled_session_target(&session_id.to_string()),
        )
        .await
        .expect("an owner-spelled member session target is admitted");
        assert_eq!(
            created["attention"]["target"]["kind"],
            serde_json::json!("lowered_owner"),
            "{created:#?}"
        );
        assert_eq!(
            created["attention"]["target"]["owner_key"]["kind"],
            serde_json::json!("agent"),
            "{created:#?}"
        );
        assert_eq!(
            created["attention"]["target"]["owner_key"]["id"],
            serde_json::json!(format!("mob/{mob_id}/agent/helper")),
        );

        let error = rpc_goal_create(
            &service,
            &admission,
            "identity-form duplicate",
            serde_json::json!({ "kind": "identity", "identity": "helper" }),
        )
        .await
        .expect_err("the lowered row must conflict with an identity-form duplicate");
        assert_eq!(error.code, crate::rpc::WORKGRAPH_CONFLICT_CODE, "{error:?}");
        runtime.handle().stop().await.expect("stop");
    }

    /// Round-6 T1 (tool plane): the same owner-spelled bypass through
    /// `workgraph_attention_reassign`'s target args must forward with the
    /// target lowered to the member's agent-owner form.
    #[tokio::test(flavor = "multi_thread")]
    async fn tool_plane_reassign_lowers_owner_spelled_member_session_targets() {
        let (runtime, service, dispatcher, _dir, mob_id) = bootstrapped_tool_plane().await;
        let session_id = spawn_helper_member(&runtime).await;
        let mover = create_session_goal(
            &service,
            "mover",
            SESSION_MOVER,
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
        let context = witness_context(&service, &mover.attention.binding_id).await;

        let onto_owner_spelled = serde_json::value::RawValue::from_string(
            serde_json::json!({
                "binding_id": mover.attention.binding_id,
                "expected_revision": mover.attention.machine_state.revision,
                "target": owner_spelled_session_target(&session_id.to_string()),
            })
            .to_string(),
        )
        .expect("reassign args");
        dispatcher
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "call-owner-spelled-member",
                    name: "workgraph_attention_reassign",
                    args: &onto_owner_spelled,
                },
                &context,
            )
            .await
            .expect("reassign onto the owner-spelled member session succeeds");

        let bindings = service
            .list_attention(meerkat::AttentionListRequest::default())
            .await
            .expect("list attention");
        let member_binding = bindings
            .attention
            .iter()
            .find(|binding| matches!(binding.status, meerkat::WorkAttentionStatus::Active))
            .expect("the moved binding is active");
        assert_eq!(
            member_binding
                .target
                .owner_key()
                .expect("owner key")
                .canonical(),
            format!("agent:mob/{mob_id}/agent/helper"),
            "the owner-spelled session key must not reach the store verbatim"
        );
        runtime.handle().stop().await.expect("stop");
    }

    /// Round-6 T1 (the two-row duplicate): before the fix, an owner-spelled
    /// member session row was stored session-spelled, and a roster-BLIND
    /// admission then admitted an identity-form create for the same member -
    /// two occupying rows on one member. That is exactly the cross-spelling
    /// residual the upstream store guard does NOT catch (its two `target_key`
    /// spellings differ), so meta still owns this refusal; since ask 25 the
    /// consequence of losing it is a silently starved goal rather than the
    /// former hard turn failure. Both writes now normalize through the shared
    /// session store, so the second conflicts. Uses the `lowered_owner` wire
    /// alias for the first row - both owner spellings must canonicalize.
    #[tokio::test(flavor = "multi_thread")]
    async fn owner_spelled_session_rows_cannot_reopen_the_blind_duplicate_window() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mob_id = unique_admission_mob_id();
        let (runtime_knows, service, _dispatcher) =
            durable_tool_plane_for(&mob_id, dir.path()).await;
        let session_id = spawn_helper_member(&runtime_knows).await;
        // Succession through the real lifecycle: the roster-owning incumbent
        // stands down (terminal shutdown releases its supervisor route), then
        // the roster-blind co-runtime bootstraps the SAME mob id ordinarily.
        // The blind plane must share the id - store-based member resolution
        // filters bindings by the resolving runtime's own mob id.
        let knows_service = runtime_knows.session_service().cloned();
        runtime_knows
            .handle()
            .shutdown()
            .await
            .expect("incumbent stands down before the blind co-runtime boots");
        let (runtime_blind, _service_b, _dispatcher_b) =
            durable_tool_plane_for(&mob_id, dir.path()).await;
        let blind = crate::workgraph_admission::WorkGraphAdmission::new(
            runtime_blind.handle(),
            knows_service.clone(),
            None,
        );

        let created = rpc_goal_create(
            &service,
            &blind,
            "owner-spelled member session via the blind co-process",
            serde_json::json!({
                "kind": "lowered_owner",
                "owner_key": { "kind": "session", "id": session_id.to_string() },
            }),
        )
        .await
        .expect("the blind admission canonicalizes the owner-spelled session key");
        assert_eq!(
            created["attention"]["target"]["owner_key"]["id"],
            serde_json::json!(format!("mob/{mob_id}/agent/helper")),
            "{created:#?}"
        );
        let occupant = created["attention"]["binding_id"].as_str().unwrap();

        let error = rpc_goal_create(
            &service,
            &blind,
            "identity-form second row of the round-6 duplicate",
            serde_json::json!({ "kind": "identity", "identity": "helper" }),
        )
        .await
        .expect_err("the identity-form create must conflict, not duplicate the binding");
        assert_eq!(error.code, crate::rpc::WORKGRAPH_CONFLICT_CODE, "{error:?}");
        assert!(
            error.message.contains(occupant),
            "conflict must name the occupying binding: {error:?}"
        );

        runtime_blind.handle().stop().await.expect("stop");
    }

    /// Round-6 T1 (non-member): a session-kind owner key for a session
    /// neither roster nor store knows behaves exactly like a plain session
    /// target — stored in the canonical `{kind:"session"}` arm (same
    /// occupancy key, so the plain spelling conflicts against it), and a
    /// session-kind owner key whose id is not a session id is refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn non_member_session_kind_owner_keys_canonicalize_to_plain_session_targets() {
        let (runtime, service, _dispatcher, _dir, _mob_id) = bootstrapped_tool_plane().await;
        let admission = runtime.workgraph_admission();

        let created = rpc_goal_create(
            &service,
            &admission,
            "non-member owner-spelled session goal",
            owner_spelled_session_target(SESSION_FREE),
        )
        .await
        .expect("a non-member owner-spelled session create is admitted");
        assert_eq!(
            created["attention"]["target"]["kind"],
            serde_json::json!("session"),
            "{created:#?}"
        );
        assert_eq!(
            created["attention"]["target"]["session_id"],
            serde_json::json!(SESSION_FREE),
        );

        let error = rpc_goal_create(
            &service,
            &admission,
            "plain session duplicate",
            serde_json::json!({ "kind": "session", "session_id": SESSION_FREE }),
        )
        .await
        .expect_err("the plain spelling must conflict with the canonicalized row");
        assert_eq!(error.code, crate::rpc::WORKGRAPH_CONFLICT_CODE, "{error:?}");

        let error = rpc_goal_create(
            &service,
            &admission,
            "session-kind owner key with a garbage id",
            serde_json::json!({
                "kind": "owner",
                "owner_key": { "kind": "session", "id": "not-a-session-id" },
            }),
        )
        .await
        .expect_err("an unparseable session-kind owner id must be refused");
        assert_eq!(error.code, -32602, "{error:?}");
        assert!(
            error.message.contains("does not parse as a session id"),
            "{error:?}"
        );
        runtime.handle().stop().await.expect("stop");
    }

    /// Round-6 T2 + round-7 correction: `load_persisted_session`
    /// deserializes the FULL session — multi-GB for production-profile eternal
    /// members — under the runtime-wide gate, so POSITIVE resolutions are
    /// memoized (TTL-bounded). Session ADOPTION is legitimate (a
    /// free-floating session, or another mob's member, resumed into a
    /// member build re-stamps the binding), so NEGATIVE results are never
    /// cached: each non-member lookup re-reads the store and immediately
    /// observes an adoption.
    #[tokio::test(flavor = "multi_thread")]
    async fn member_resolution_is_cached_after_the_first_store_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mob_id = unique_admission_mob_id();
        let (runtime_knows, _service, _dispatcher) =
            durable_tool_plane_for(&mob_id, dir.path()).await;
        let session_id = spawn_helper_member(&runtime_knows).await;
        // Succession through the real lifecycle: the roster-owning incumbent
        // stands down (terminal shutdown releases its supervisor route), then
        // the roster-blind co-runtime bootstraps the SAME mob id ordinarily.
        // The blind plane must share the id - store-based member resolution
        // filters bindings by the resolving runtime's own mob id.
        let knows_service = runtime_knows.session_service().cloned();
        runtime_knows
            .handle()
            .shutdown()
            .await
            .expect("incumbent stands down before the blind co-runtime boots");
        let (runtime_blind, _service_b, _dispatcher_b) =
            durable_tool_plane_for(&mob_id, dir.path()).await;
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let probe: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(AdmissionStoreProbe {
            delegate: knows_service.clone(),
            loads: Arc::clone(&loads),
        });
        let admission = crate::workgraph_admission::WorkGraphAdmission::new(
            runtime_blind.handle(),
            Some(probe),
            None,
        );

        let member_target = meerkat::GoalAttentionTarget::Session {
            session_id: session_id.clone(),
        };
        let first = admission
            .lower_member_session_target(member_target.clone())
            .await
            .expect("first resolution lowers through the store");
        assert!(
            matches!(
                &first,
                meerkat::GoalAttentionTarget::Owner { owner_key }
                    if owner_key.id == format!("mob/{mob_id}/agent/helper")
            ),
            "{first:?}"
        );
        assert_eq!(loads.load(std::sync::atomic::Ordering::SeqCst), 1);

        let second = admission
            .lower_member_session_target(member_target)
            .await
            .expect("second resolution lowers from the cache");
        assert_eq!(second, first);
        assert_eq!(
            loads.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the second resolution must not call load_persisted_session"
        );

        let non_member_target = meerkat::GoalAttentionTarget::Session {
            session_id: meerkat_core::SessionId::parse(SESSION_FREE).expect("session id"),
        };
        for _ in 0..2 {
            let kept = admission
                .lower_member_session_target(non_member_target.clone())
                .await
                .expect("a non-member session keeps its session form");
            assert_eq!(kept, non_member_target);
        }
        assert_eq!(
            loads.load(std::sync::atomic::Ordering::SeqCst),
            3,
            "negative resolutions are NEVER cached — adoption can turn a \
             non-member session into a member session at any moment"
        );

        runtime_blind.handle().stop().await.expect("stop");
    }

    /// Round-7 (final gate): the adoption-resume flow is legitimate — a
    /// plain session (or another mob's member session) can be resumed INTO a
    /// member build, re-stamping `mob_member_binding`. A stale negative memo
    /// would pin it as non-member and re-open the roster-blind duplicate
    /// window; a stale positive would lower to an outdated identity after an
    /// adoption-away. Negatives are uncached (adoption observed on the very
    /// next lookup); positives expire after the TTL.
    #[tokio::test(flavor = "multi_thread")]
    async fn adoption_flips_are_observed_because_negatives_are_uncached_and_positives_expire() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mob_id = unique_admission_mob_id();
        let (runtime_knows, _service, _dispatcher) =
            durable_tool_plane_for(&mob_id, dir.path()).await;
        let member_session = spawn_helper_member(&runtime_knows).await;
        // Succession through the real lifecycle: the roster-owning incumbent
        // stands down (terminal shutdown releases its supervisor route), then
        // the roster-blind co-runtime bootstraps the SAME mob id ordinarily.
        // The blind plane must share the id - store-based member resolution
        // filters bindings by the resolving runtime's own mob id.
        let knows_service = runtime_knows.session_service().cloned();
        runtime_knows
            .handle()
            .shutdown()
            .await
            .expect("incumbent stands down before the blind co-runtime boots");
        let (runtime_blind, _service_b, _dispatcher_b) =
            durable_tool_plane_for(&mob_id, dir.path()).await;
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        // Switchable delegate: starts BLANK (session unknown = non-member),
        // then "adopts" by switching to the member-knowing store — the same
        // session id transitions non-member → member, as resume_session does.
        let adopted = Arc::new(std::sync::atomic::AtomicBool::new(false));
        // Pre-adoption blankness must be a service that has never seen the
        // session. The blind plane now shares the durable store with the
        // stood-down incumbent (that sharing IS the co-process wiring), so
        // its own service already reads the binding; a fresh empty ephemeral
        // service is the honest "not adopted yet" view.
        let blank_pre_adoption: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(
            meerkat_session::EphemeralSessionService::new(test_builder(dir.path()), 4),
        );
        let store: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(SwitchableStore {
            probe_pre: AdmissionStoreProbe {
                delegate: Some(blank_pre_adoption),
                loads: Arc::clone(&loads),
            },
            probe_post: AdmissionStoreProbe {
                delegate: knows_service.clone(),
                loads: Arc::clone(&loads),
            },
            adopted: Arc::clone(&adopted),
        });
        let admission = crate::workgraph_admission::WorkGraphAdmission::new(
            runtime_blind.handle(),
            Some(store),
            None,
        )
        .with_member_resolution_ttl(std::time::Duration::ZERO);

        let target = meerkat::GoalAttentionTarget::Session {
            session_id: member_session.clone(),
        };
        // Pre-adoption: non-member, stays session-form.
        let kept = admission
            .lower_member_session_target(target.clone())
            .await
            .expect("pre-adoption lookup");
        assert_eq!(kept, target, "not yet a member of this mob");

        // Adoption happens (same session id now carries the binding).
        adopted.store(true, std::sync::atomic::Ordering::SeqCst);
        let lowered = admission
            .lower_member_session_target(target.clone())
            .await
            .expect("post-adoption lookup");
        assert!(
            matches!(
                &lowered,
                meerkat::GoalAttentionTarget::Owner { owner_key }
                    if owner_key.id == format!("mob/{mob_id}/agent/helper")
            ),
            "the very next lookup observes the adoption: {lowered:?}"
        );

        // Adoption-away: with a zero TTL the positive entry expires
        // immediately, so the reverse flip is observed on the next lookup
        // too (a real deployment bounds this by MEMBER_RESOLUTION_TTL).
        adopted.store(false, std::sync::atomic::Ordering::SeqCst);
        let reverted = admission
            .lower_member_session_target(target.clone())
            .await
            .expect("post-adoption-away lookup");
        assert_eq!(reverted, target, "expired positive re-reads the store");

        runtime_blind.handle().stop().await.expect("stop");
    }

    /// Round-6 T4: pins the fail-closed posture. A session-store read
    /// failure on a roster-miss session target must REFUSE `goal/create`
    /// and `attention/reassign` with the store error — admitting in session
    /// form instead would silently re-open the roster-blind aliasing hole
    /// the store fallback exists to plug.
    #[tokio::test(flavor = "multi_thread")]
    async fn session_store_read_failure_refuses_admission_instead_of_writing_session_form() {
        let (runtime, service, _dispatcher, _dir, _mob_id) = bootstrapped_tool_plane().await;
        let probe: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(AdmissionStoreProbe {
            delegate: None,
            loads: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let admission = crate::workgraph_admission::WorkGraphAdmission::new(
            runtime.handle(),
            Some(probe),
            None,
        );

        for target in [
            serde_json::json!({ "kind": "session", "session_id": SESSION_FREE }),
            owner_spelled_session_target(SESSION_FREE),
        ] {
            let error = rpc_goal_create(
                &service,
                &admission,
                "create against a failing session store",
                target,
            )
            .await
            .expect_err("a store read failure must refuse the create");
            assert_eq!(error.code, crate::rpc::WORKGRAPH_ERROR_CODE, "{error:?}");
            assert!(
                error.message.contains("could not read session"),
                "{error:?}"
            );
            assert!(
                error.message.contains("simulated session-store outage"),
                "the refusal must carry the store error: {error:?}"
            );
        }
        let bindings = service
            .list_attention(meerkat::AttentionListRequest::default())
            .await
            .expect("list attention");
        assert!(
            bindings.attention.is_empty(),
            "a refused create must not write any binding: {:?}",
            bindings.attention
        );

        let mover = create_session_goal(
            &service,
            "mover",
            SESSION_MOVER,
            meerkat::WorkAttentionMode::Coordinate,
        )
        .await;
        let error = crate::rpc::workgraph_methods::handle_workgraph_method(
            Some(&service),
            &admission,
            crate::rpc::workgraph_methods::WorkgraphSurface::HostStdin,
            "meta/workgraph/attention/reassign",
            &serde_json::json!({
                "binding_id": mover.attention.binding_id,
                "expected_revision": mover.attention.machine_state.revision,
                "target": { "kind": "session", "session_id": SESSION_FREE },
            }),
        )
        .await
        .expect_err("a store read failure must refuse the reassign");
        assert_eq!(error.code, crate::rpc::WORKGRAPH_ERROR_CODE, "{error:?}");
        assert!(
            error.message.contains("could not read session"),
            "{error:?}"
        );
        let bindings = service
            .list_attention(meerkat::AttentionListRequest::default())
            .await
            .expect("list attention");
        assert_eq!(bindings.attention.len(), 1, "{:?}", bindings.attention);
        assert_eq!(
            bindings.attention[0]
                .target
                .owner_key()
                .expect("owner key")
                .canonical(),
            format!("session:{SESSION_MOVER}"),
            "the refused reassign must not have moved the binding"
        );
        runtime.handle().stop().await.expect("stop");
    }

    /// The persistent spec (SQLite-backed store, shareable across processes)
    /// must place the admission sidecar beside the store and register the
    /// tool-plane slot; ephemeral (memory-backed, single-process) specs must
    /// register the slot but NOT the sidecar.
    #[tokio::test]
    async fn spec_constructors_configure_the_admission_sidecar_per_store_kind() {
        let dir = tempfile::tempdir().expect("temp dir");
        let spec = crate::MobBootstrapSpec::persistent(
            admission_definition(&unique_admission_mob_id()),
            meerkat_mob::MobStorage::in_memory(),
            crate::mob_composition_manifest::MobStorageProvenance::declared_ephemeral(),
            dir.path().to_path_buf(),
            8,
        )
        .await
        .expect("persistent spec");
        assert_eq!(
            spec.workgraph_admission_sidecar,
            Some(crate::workgraph_admission::workgraph_admission_sidecar_path(dir.path())),
            "sqlite-backed store gets the sidecar beside it"
        );
        assert_eq!(
            spec.workgraph_admission_slots.len(),
            1,
            "the tool-plane admission slot must travel on the spec"
        );

        let builder = test_builder(dir.path());
        let (service, slot) = attach_workgraph_tools_ephemeral(&builder, "spec-check-realm");
        let session_service: Arc<dyn meerkat_mob::MobSessionService> =
            Arc::new(meerkat_session::EphemeralSessionService::new(builder, 8));
        let ephemeral_spec = crate::MobBootstrapSpec::new(
            admission_definition(&unique_admission_mob_id()),
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_workgraph_service(Some(service))
        .with_workgraph_admission_slot(slot);
        assert_eq!(
            ephemeral_spec.workgraph_admission_sidecar, None,
            "memory-backed runtimes are single-process; no sidecar"
        );
        assert_eq!(ephemeral_spec.workgraph_admission_slots.len(), 1);
    }

    /// Keeps the origin of every commit notice it is told, in order.
    #[derive(Default)]
    struct ToldOrigins {
        origins: std::sync::Mutex<Vec<meerkat::WorkGraphCommitOrigin>>,
    }

    impl meerkat::WorkGraphCommitObserver for ToldOrigins {
        fn committed(&self, notice: meerkat::WorkGraphCommitNotice) {
            self.origins
                .lock()
                .expect("told origins")
                .push(notice.origin().clone());
        }
    }

    /// WHO A WORKGRAPH WRITE IS ATTRIBUTED TO, BY THE DOOR IT CAME THROUGH.
    /// The handler of the WorkGraph methods is the one place a host
    /// operator is named as the origin of a write, and the name is the
    /// principal the console authenticated for the connection. A write
    /// through a console that authenticated a principal is told with that
    /// principal as its operator. A console whose caller presented no
    /// token, one whose principal is blank, and the host's stdin door name
    /// nobody. Members of the request that spell a principal or an origin
    /// change none of it: the request is not where the name comes from.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_workgraph_write_names_the_principal_its_door_authenticated_and_nobody_else() {
        use crate::rpc::workgraph_methods::{WorkgraphSurface, handle_workgraph_method};
        use meerkat::WorkGraphCommitOrigin as Origin;

        async fn created(
            service: &WorkGraphService,
            admission: &crate::workgraph_admission::WorkGraphAdmission,
            told: &ToldOrigins,
            surface: WorkgraphSurface<'_>,
            params: serde_json::Value,
        ) -> Vec<Origin> {
            handle_workgraph_method(
                Some(service),
                admission,
                surface,
                "meta/workgraph/create",
                &params,
            )
            .await
            .expect("the item is created");
            std::mem::take(&mut *told.origins.lock().expect("told origins"))
        }

        let (runtime, service, _dispatcher, _dir, _mob_id) = bootstrapped_tool_plane().await;
        let told = Arc::new(ToldOrigins::default());
        let service = service.with_commit_observer(told.clone());
        let admission = runtime.workgraph_admission();
        let signed_in = WorkgraphSurface::Console {
            authenticated_principal: Some("operator-alice"),
            person: None,
            access: None,
        };
        let alice = Origin::Operator {
            principal: "operator-alice".to_string(),
        };
        // What a caller could type to name somebody else.
        let naming_another = serde_json::json!({
            "title": "made by a caller that names another",
            "principal": "operator-mallory",
            "authenticated_principal": "operator-mallory",
            "origin": { "operator": { "principal": "operator-mallory" } },
            "commit_origin": { "operator": { "principal": "operator-mallory" } },
        });

        assert_eq!(
            created(
                &service,
                &admission,
                &told,
                signed_in,
                serde_json::json!({ "title": "made by a signed-in operator" }),
            )
            .await,
            vec![alice.clone()],
            "a console write is attributed to the principal the console authenticated"
        );
        assert_eq!(
            created(
                &service,
                &admission,
                &told,
                signed_in,
                naming_another.clone()
            )
            .await,
            vec![alice],
            "nothing in the request changes who the write is attributed to"
        );
        for (authenticated_principal, why) in [
            (None, "a console whose caller presented no token"),
            (Some("   "), "a console whose principal is blank"),
        ] {
            assert_eq!(
                created(
                    &service,
                    &admission,
                    &told,
                    WorkgraphSurface::Console {
                        authenticated_principal,
                        person: None,
                        access: None,
                    },
                    naming_another.clone(),
                )
                .await,
                vec![Origin::Unattributed],
                "{why} names nobody, whatever its request says"
            );
        }
        assert_eq!(
            created(
                &service,
                &admission,
                &told,
                WorkgraphSurface::HostStdin,
                naming_another,
            )
            .await,
            vec![Origin::Unattributed],
            "the host's stdin door names nobody, whatever its request says"
        );
        runtime.handle().stop().await.expect("stop");
    }

    // -- An item and its targets come from one store read ---------------------

    const FINISH_BY: &str = "2030-01-02T03:04:05Z";

    /// A write that lands between an item read and the read of its targets.
    type WriteBetween = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;

    /// A view of a work store that forwards to it and holds the read of
    /// targets alone (`read_item_targets`, the second read of an answer made
    /// by two) until a write of the row's has landed. An answer the store
    /// gives from one read never asks that second read, so nothing can land
    /// between its item and its targets. It can also be told to fail that
    /// read: a write that reads the targets after its commit then meets a
    /// failed read, and one that answers from itself does not.
    struct HeldSecondRead {
        inner: Arc<dyn meerkat::WorkGraphStore>,
        between: tokio::sync::Mutex<Option<WriteBetween>>,
        second_reads: std::sync::atomic::AtomicUsize,
        second_reads_fail: std::sync::atomic::AtomicBool,
    }

    impl HeldSecondRead {
        fn over(inner: Arc<dyn meerkat::WorkGraphStore>) -> Arc<Self> {
            Arc::new(Self {
                inner,
                between: tokio::sync::Mutex::new(None),
                second_reads: std::sync::atomic::AtomicUsize::new(0),
                second_reads_fail: std::sync::atomic::AtomicBool::new(false),
            })
        }

        /// The write that lands when the next read of targets alone is asked.
        async fn land_between(&self, write: WriteBetween) {
            *self.between.lock().await = Some(write);
        }

        /// From now on a read of targets alone fails.
        fn fail_second_reads(&self) {
            self.second_reads_fail
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }

        /// How many reads of targets alone were asked.
        fn second_reads(&self) -> usize {
            self.second_reads.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl meerkat::WorkGraphStore for HeldSecondRead {
        fn keeps_audiences(&self) -> bool {
            self.inner.keeps_audiences()
        }

        fn audience_keeping(&self) -> meerkat::WorkGraphAudienceKeeping {
            self.inner.audience_keeping()
        }

        fn attention_ledger_host_stated(&self, statement: &meerkat::AttentionLedgerHostStart) {
            self.inner.attention_ledger_host_stated(statement);
        }

        async fn attention_ledger_host_start(
            &self,
            start: &meerkat::AttentionLedgerHostStart,
        ) -> Result<meerkat::AttentionLedgerHostStartOutcome, meerkat::WorkGraphError> {
            self.inner.attention_ledger_host_start(start).await
        }

        fn kind(&self) -> WorkGraphStoreKind {
            self.inner.kind()
        }

        async fn get_store_time_utc(
            &self,
        ) -> Result<chrono::DateTime<chrono::Utc>, meerkat::WorkGraphError> {
            self.inner.get_store_time_utc().await
        }

        async fn insert_item(
            &self,
            item: meerkat::WorkItem,
            event: meerkat::WorkGraphEvent,
        ) -> Result<meerkat::WorkItem, meerkat::WorkGraphError> {
            self.inner.insert_item(item, event).await
        }

        async fn update_item_cas(
            &self,
            item: meerkat::WorkItem,
            expected_previous_revision: u64,
            event: meerkat::WorkGraphEvent,
        ) -> Result<meerkat::WorkItem, meerkat::WorkGraphError> {
            self.inner
                .update_item_cas(item, expected_previous_revision, event)
                .await
        }

        async fn update_item_and_attention_cas(
            &self,
            item: meerkat::WorkItem,
            expected_previous_revision: u64,
            item_event: meerkat::WorkGraphEvent,
            attention_updates: Vec<(meerkat::WorkAttentionBinding, u64, meerkat::WorkGraphEvent)>,
        ) -> Result<meerkat::WorkItem, meerkat::WorkGraphError> {
            self.inner
                .update_item_and_attention_cas(
                    item,
                    expected_previous_revision,
                    item_event,
                    attention_updates,
                )
                .await
        }

        async fn get_item(
            &self,
            realm_id: &str,
            namespace: &meerkat::WorkNamespace,
            id: &meerkat::WorkItemId,
        ) -> Result<Option<meerkat::WorkItem>, meerkat::WorkGraphError> {
            self.inner.get_item(realm_id, namespace, id).await
        }

        async fn list_items(
            &self,
            filter: meerkat::WorkItemFilter,
        ) -> Result<Vec<meerkat::WorkItem>, meerkat::WorkGraphError> {
            self.inner.list_items(filter).await
        }

        async fn insert_goal(
            &self,
            item: meerkat::WorkItem,
            item_event: meerkat::WorkGraphEvent,
            attention: meerkat::WorkAttentionBinding,
            attention_event: meerkat::WorkGraphEvent,
        ) -> Result<(meerkat::WorkItem, meerkat::WorkAttentionBinding), meerkat::WorkGraphError>
        {
            self.inner
                .insert_goal(item, item_event, attention, attention_event)
                .await
        }

        async fn insert_goal_recreated(
            &self,
            item: meerkat::WorkItem,
            item_event: meerkat::WorkGraphEvent,
            attention: meerkat::WorkAttentionBinding,
            attention_event: meerkat::WorkGraphEvent,
        ) -> Result<(meerkat::WorkItem, meerkat::WorkAttentionBinding), meerkat::WorkGraphError>
        {
            self.inner
                .insert_goal_recreated(item, item_event, attention, attention_event)
                .await
        }

        async fn get_attention(
            &self,
            realm_id: &str,
            namespace: &meerkat::WorkNamespace,
            binding_id: &meerkat::WorkAttentionBindingId,
        ) -> Result<Option<meerkat::WorkAttentionBinding>, meerkat::WorkGraphError> {
            self.inner
                .get_attention(realm_id, namespace, binding_id)
                .await
        }

        async fn list_attention(
            &self,
            filter: meerkat::AttentionListRequest,
        ) -> Result<Vec<meerkat::WorkAttentionBinding>, meerkat::WorkGraphError> {
            self.inner.list_attention(filter).await
        }

        async fn list_attention_matching_bounded(
            &self,
            filter: meerkat::AttentionListRequest,
            observed_at: chrono::DateTime<chrono::Utc>,
            limit: usize,
        ) -> Result<Vec<meerkat::WorkAttentionBinding>, meerkat::WorkGraphError> {
            self.inner
                .list_attention_matching_bounded(filter, observed_at, limit)
                .await
        }

        async fn insert_edge(
            &self,
            edge: meerkat::WorkEdge,
            event: meerkat::WorkGraphEvent,
        ) -> Result<meerkat::WorkEdge, meerkat::WorkGraphError> {
            self.inner.insert_edge(edge, event).await
        }

        async fn list_edges(
            &self,
            realm_id: &str,
            namespace: &meerkat::WorkNamespace,
        ) -> Result<Vec<meerkat::WorkEdge>, meerkat::WorkGraphError> {
            self.inner.list_edges(realm_id, namespace).await
        }

        async fn list_events(
            &self,
            filter: meerkat::WorkGraphEventFilter,
        ) -> Result<Vec<meerkat::WorkGraphEvent>, meerkat::WorkGraphError> {
            self.inner.list_events(filter).await
        }

        async fn latest_event_seq(
            &self,
            filter: meerkat::WorkGraphEventFilter,
        ) -> Result<Option<i64>, meerkat::WorkGraphError> {
            self.inner.latest_event_seq(filter).await
        }

        fn keeps_item_targets(&self) -> bool {
            self.inner.keeps_item_targets()
        }

        async fn read_item_targets(
            &self,
            items: &[meerkat::WorkItemRef],
        ) -> Result<Vec<meerkat::WorkItemTargets>, meerkat::WorkGraphError> {
            self.second_reads
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self
                .second_reads_fail
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err(meerkat::WorkGraphError::Store(
                    "this view cannot read targets alone".to_string(),
                ));
            }
            let between = self.between.lock().await.take();
            if let Some(write) = between {
                write.await;
            }
            self.inner.read_item_targets(items).await
        }

        async fn update_item_with_targets_cas(
            &self,
            item: meerkat::WorkItem,
            expected_previous_revision: u64,
            event: meerkat::WorkGraphEvent,
            targets: meerkat::WorkItemTargetsUpdate,
        ) -> Result<(meerkat::WorkItem, meerkat::WorkItemTargets), meerkat::WorkGraphError>
        {
            self.inner
                .update_item_with_targets_cas(item, expected_previous_revision, event, targets)
                .await
        }

        async fn claim_item_atomically(
            &self,
            realm_id: &str,
            namespace: &meerkat::WorkNamespace,
            request: meerkat::ClaimWorkItemRequest,
            observed_at: chrono::DateTime<chrono::Utc>,
        ) -> Result<Option<meerkat::WorkItem>, meerkat::WorkGraphError> {
            self.inner
                .claim_item_atomically(realm_id, namespace, request, observed_at)
                .await
        }

        async fn reconcile_child_join_atomically(
            &self,
            realm_id: &str,
            namespace: &meerkat::WorkNamespace,
            parent_id: &meerkat::WorkItemId,
            expected_revision: u64,
            observed_at: chrono::DateTime<chrono::Utc>,
        ) -> Result<Option<meerkat::WorkItem>, meerkat::WorkGraphError> {
            self.inner
                .reconcile_child_join_atomically(
                    realm_id,
                    namespace,
                    parent_id,
                    expected_revision,
                    observed_at,
                )
                .await
        }

        async fn get_item_with_targets(
            &self,
            realm_id: &str,
            namespace: &meerkat::WorkNamespace,
            id: &meerkat::WorkItemId,
        ) -> Result<Option<(meerkat::WorkItem, meerkat::WorkItemTargets)>, meerkat::WorkGraphError>
        {
            self.inner
                .get_item_with_targets(realm_id, namespace, id)
                .await
        }

        async fn insert_goal_with_targets(
            &self,
            item: meerkat::WorkItem,
            item_event: meerkat::WorkGraphEvent,
            attention: meerkat::WorkAttentionBinding,
            attention_event: meerkat::WorkGraphEvent,
            targets: meerkat::WorkItemTargets,
        ) -> Result<(meerkat::WorkItem, meerkat::WorkAttentionBinding), meerkat::WorkGraphError>
        {
            self.inner
                .insert_goal_with_targets(item, item_event, attention, attention_event, targets)
                .await
        }

        async fn insert_goal_with_targets_recreated(
            &self,
            item: meerkat::WorkItem,
            item_event: meerkat::WorkGraphEvent,
            attention: meerkat::WorkAttentionBinding,
            attention_event: meerkat::WorkGraphEvent,
            targets: meerkat::WorkItemTargets,
        ) -> Result<(meerkat::WorkItem, meerkat::WorkAttentionBinding), meerkat::WorkGraphError>
        {
            self.inner
                .insert_goal_with_targets_recreated(
                    item,
                    item_event,
                    attention,
                    attention_event,
                    targets,
                )
                .await
        }
    }

    /// An update of `item` that only sets or clears its finish-by target,
    /// written by another caller straight to `store`.
    fn target_write(
        store: Arc<dyn meerkat::WorkGraphStore>,
        item: meerkat::WorkItem,
        finish_by: serde_json::Value,
    ) -> WriteBetween {
        Box::pin(async move {
            let writer =
                WorkGraphService::with_scope(store, item.realm_id.clone(), item.namespace.clone());
            let update: meerkat::UpdateWorkItemWithTargets =
                serde_json::from_value(serde_json::json!({
                    "id": item.id,
                    "expected_revision": item.revision,
                    "finish_by": finish_by,
                }))
                .expect("update arguments");
            writer
                .update_with_targets(update.request, update.targets)
                .await
                .expect("the target write lands between the two reads");
        })
    }

    /// `meta/workgraph/get` answers an item and its targets from one store
    /// read: a clear of the target that would land between an item read and
    /// a read of its targets finds no such read, and the answer is the item
    /// as its write left it beside the target that write gave it.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_get_method_answers_an_item_and_its_target_from_one_store_read() {
        let (runtime, service, _dispatcher, _dir, _mob_id) = bootstrapped_tool_plane().await;
        let admission = runtime.workgraph_admission();
        let create: meerkat::CreateWorkItemWithTargets =
            serde_json::from_value(serde_json::json!({
                "title": "read once",
                "finish_by": FINISH_BY,
            }))
            .expect("create arguments");
        let created = service
            .create_with_targets(create.request, create.targets)
            .await
            .expect("create");

        let held = HeldSecondRead::over(Arc::clone(service.store()));
        held.land_between(target_write(
            Arc::clone(service.store()),
            created.item.clone(),
            serde_json::json!({ "op": "clear" }),
        ))
        .await;
        let reader = WorkGraphService::with_scope(
            held.clone(),
            service.default_realm_id().to_string(),
            service.default_namespace().clone(),
        );
        let answer = crate::rpc::workgraph_methods::handle_workgraph_method(
            Some(&reader),
            &admission,
            crate::rpc::workgraph_methods::WorkgraphSurface::HostStdin,
            "meta/workgraph/get",
            &serde_json::json!({ "id": created.item.id }),
        )
        .await
        .expect("get");
        assert_eq!(
            answer["item"],
            serde_json::to_value(&created).expect("the created item"),
            "the item as its write left it, beside the target that write gave it"
        );
        assert_eq!(
            held.second_reads(),
            0,
            "one store read answered the item and its targets"
        );
        runtime.handle().stop().await.expect("stop");
    }

    /// A COMMITTED WRITE IS NEVER ANSWERED AS A FAILURE FOR A READ MADE
    /// AFTER IT. The methods that write an item and are no create and no
    /// update read the item's targets after the write, for their answer.
    /// Over a store view that fails that read each still succeeds: it
    /// answers the item as the write left it, its released members exactly
    /// and no target, and `targets_not_read` with the one cause beside it.
    /// A goal method answers its attention binding whole as well. An update
    /// asks no read after its write and answers the target the item keeps.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_committed_write_is_answered_when_its_targets_cannot_be_read() {
        let (runtime, service, _dispatcher, _dir, _mob_id) = bootstrapped_tool_plane().await;
        let admission = runtime.workgraph_admission();
        let create: meerkat::CreateWorkItemWithTargets =
            serde_json::from_value(serde_json::json!({
                "title": "written while the targets cannot be read",
                "finish_by": FINISH_BY,
            }))
            .expect("create arguments");
        let created = service
            .create_with_targets(create.request, create.targets)
            .await
            .expect("create");
        let goal = rpc_goal_create(
            &service,
            &admission,
            "a goal written while the targets cannot be read",
            serde_json::json!({ "kind": "session", "session_id": SESSION_FREE }),
        )
        .await
        .expect("goal create");
        let binding_id = goal["attention"]["binding_id"].clone();
        let goal_id: meerkat::WorkItemId =
            serde_json::from_value(goal["item"]["id"].clone()).expect("the goal's item id");

        let held = HeldSecondRead::over(Arc::clone(service.store()));
        held.fail_second_reads();
        let writer = WorkGraphService::with_scope(
            held.clone(),
            service.default_realm_id().to_string(),
            service.default_namespace().clone(),
        );
        let not_read = serde_json::json!({ "cause": "read_failed_after_write" });

        let item_id = created.item.id.clone();
        let mut revision = created.item.revision;
        for (method, params) in [
            (
                "meta/workgraph/evidence/add",
                serde_json::json!({ "evidence": { "kind": "finding", "id": "e1" } }),
            ),
            (
                "meta/workgraph/claim",
                serde_json::json!({ "owner": { "kind": "agent", "id": "a-worker" } }),
            ),
            ("meta/workgraph/release", serde_json::json!({})),
            ("meta/workgraph/block", serde_json::json!({})),
            ("meta/workgraph/unblock", serde_json::json!({})),
            (
                "meta/workgraph/close",
                serde_json::json!({ "status": "cancelled" }),
            ),
        ] {
            let mut params = params;
            params["id"] = serde_json::to_value(&item_id).expect("item id");
            params["expected_revision"] = serde_json::json!(revision);
            let answer = crate::rpc::workgraph_methods::handle_workgraph_method(
                Some(&writer),
                &admission,
                crate::rpc::workgraph_methods::WorkgraphSurface::HostStdin,
                method,
                &params,
            )
            .await
            .unwrap_or_else(|error| panic!("{method}: a committed write is answered: {error:?}"));
            assert_eq!(answer["targets_not_read"], not_read, "{method}: {answer}");
            assert_eq!(
                answer.as_object().map(serde_json::Map::len),
                Some(2),
                "{method} answers the item and the one typed member: {answer}"
            );
            assert!(
                answer["item"].get("finish_by").is_none(),
                "{method} names no target it could not read: {answer}"
            );
            let written = service
                .get(None, None, item_id.clone())
                .await
                .unwrap_or_else(|error| panic!("{method}: get: {error}"));
            assert_eq!(
                answer["item"],
                serde_json::to_value(&written).expect("item"),
                "{method} answers the item as the write left it"
            );
            assert!(written.revision > revision, "{method} moved the item");
            revision = written.revision;
        }

        // The two goal methods: the item, the binding whole, and the member.
        let mut goal_revision = goal["item"]["revision"].as_u64().expect("goal revision");
        for (method, params) in [
            (
                "meta/workgraph/goal/confirm",
                serde_json::json!({ "evidence": { "kind": "finding", "id": "e-goal" } }),
            ),
            (
                "meta/workgraph/goal/request_close",
                serde_json::json!({ "status": "cancelled" }),
            ),
        ] {
            let mut params = params;
            params["binding_id"] = binding_id.clone();
            params["expected_revision"] = serde_json::json!(goal_revision);
            let answer = crate::rpc::workgraph_methods::handle_workgraph_method(
                Some(&writer),
                &admission,
                crate::rpc::workgraph_methods::WorkgraphSurface::HostStdin,
                method,
                &params,
            )
            .await
            .unwrap_or_else(|error| panic!("{method}: a committed write is answered: {error:?}"));
            assert_eq!(answer["targets_not_read"], not_read, "{method}: {answer}");
            assert_eq!(
                answer.as_object().map(serde_json::Map::len),
                Some(3),
                "{method} answers the item, the binding and the one typed member: {answer}"
            );
            assert_eq!(
                answer["attention"]["binding_id"], binding_id,
                "{method} answers its binding whole: {answer}"
            );
            let written = service
                .get(None, None, goal_id.clone())
                .await
                .unwrap_or_else(|error| panic!("{method}: get: {error}"));
            assert_eq!(
                answer["item"],
                serde_json::to_value(&written).expect("item"),
                "{method} answers the goal's item as the write left it"
            );
            assert!(written.revision > goal_revision, "{method} moved the goal");
            goal_revision = written.revision;
        }
        assert_eq!(
            held.second_reads(),
            8,
            "each of the eight writes asked the targets once after it"
        );

        // An update asks no read after its write: a second item, renamed
        // through the same view, is answered with the target it keeps.
        let create: meerkat::CreateWorkItemWithTargets =
            serde_json::from_value(serde_json::json!({
                "title": "updated while the targets cannot be read alone",
                "finish_by": FINISH_BY,
            }))
            .expect("create arguments");
        let kept = service
            .create_with_targets(create.request, create.targets)
            .await
            .expect("create");
        let renamed = crate::rpc::workgraph_methods::handle_workgraph_method(
            Some(&writer),
            &admission,
            crate::rpc::workgraph_methods::WorkgraphSurface::HostStdin,
            "meta/workgraph/update",
            &serde_json::json!({
                "id": kept.item.id,
                "expected_revision": kept.item.revision,
                "title": "renamed",
            }),
        )
        .await
        .expect("update");
        assert_eq!(renamed["item"]["finish_by"], FINISH_BY, "{renamed}");
        assert!(renamed.get("targets_not_read").is_none(), "{renamed}");
        assert_eq!(
            held.second_reads(),
            8,
            "an update reads no targets after its write"
        );
        runtime.handle().stop().await.expect("stop");
    }

    /// A goal in `realm_id` whose attention names a member of another mob,
    /// as a runtime before the realm rule left it. The service refuses such
    /// a binding now, so the rows go in through the store.
    async fn seed_goal_of_another_mob(
        store: &Arc<dyn meerkat::WorkGraphStore>,
        realm_id: &str,
        member_mob: &str,
        finish_by: Option<&str>,
    ) -> meerkat::WorkItem {
        let namespace = meerkat::WorkNamespace::default();
        let now = store.get_store_time_utc().await.expect("store time");
        let (item, item_event) = meerkat::WorkGraphMachine::create_item(
            CreateWorkItemRequest {
                realm_id: Some(realm_id.to_string()),
                namespace: Some(namespace.clone()),
                title: "moves with its targets".to_string(),
                ..Default::default()
            },
            realm_id.to_string(),
            namespace.clone(),
            now,
        )
        .expect("create the item");
        let attention = meerkat::WorkAttentionBinding {
            binding_id: meerkat::WorkAttentionBindingId::generated(),
            work_ref: meerkat::WorkItemRef {
                realm_id: realm_id.to_string(),
                namespace: namespace.clone(),
                item_id: item.id.clone(),
            },
            target: meerkat::WorkAttentionTarget::LoweredOwner {
                owner_key: meerkat::WorkOwnerKey::mob_agent(member_mob, "reviewer")
                    .expect("member owner key"),
            },
            mode: meerkat::WorkAttentionMode::Coordinate,
            status: meerkat::WorkAttentionStatus::Active,
            machine_state: Default::default(),
            delegated_authority: meerkat::AttentionDelegatedAuthority::AddEvidence,
            projection_policy: meerkat::AttentionProjectionPolicy::default(),
            created_at: now,
            updated_at: now,
        };
        let attention_event = meerkat::WorkGraphEvent::graph(
            realm_id.to_string(),
            namespace,
            meerkat::WorkGraphEventKind::AttentionCreated,
            now,
            serde_json::json!({ "attention": attention }),
        );
        let targets = finish_by.map_or_else(meerkat::WorkItemTargets::none, |finish_by| {
            meerkat::WorkItemTargets::with_finish_by(finish_by.parse().expect("finish-by"))
        });
        let (item, _) = store
            .insert_goal_with_targets(item, item_event, attention, attention_event, targets)
            .await
            .expect("seed the goal");
        item
    }

    /// The move of a goal into its mob's realm reads the item with its
    /// targets in one store read, so the goal it creates carries the targets
    /// of the item it read. `held_target` is the target the item has when it
    /// is read and `written` the target write that would land between an
    /// item read and a read of its targets: it finds no such read, the move
    /// ends, and what moved is what was read.
    async fn a_moved_goal_carries_the_targets_read_with_its_item(
        held_target: Option<&str>,
        written: serde_json::Value,
    ) {
        use crate::workgraph_realm::{
            WorkGraphRealmMigrationMode, WorkGraphRealmMigrationOutcome,
            migrate_member_bindings_to_mob_realms,
        };
        let realm_of = |mob: &str| {
            meerkat_core::mob_realm_id(mob)
                .expect("mob realm")
                .as_str()
                .to_string()
        };
        let (parent_realm, child_realm) = (realm_of("one-read-parent"), realm_of("one-read-child"));
        let store: Arc<dyn meerkat::WorkGraphStore> =
            Arc::new(meerkat::MemoryWorkGraphStore::new());
        let seeded =
            seed_goal_of_another_mob(&store, &parent_realm, "one-read-child", held_target).await;

        let held = HeldSecondRead::over(Arc::clone(&store));
        held.land_between(target_write(Arc::clone(&store), seeded, written))
            .await;
        let parent = WorkGraphService::with_scope(
            held.clone(),
            parent_realm,
            meerkat::WorkNamespace::default(),
        );
        let report =
            migrate_member_bindings_to_mob_realms(&parent, WorkGraphRealmMigrationMode::Apply)
                .await;
        assert_eq!(
            report.outcome,
            WorkGraphRealmMigrationOutcome::Completed,
            "the move ends"
        );
        assert_eq!(
            held.second_reads(),
            0,
            "one store read answered the item and its targets"
        );
        assert_eq!(report.migrated.len(), 1, "one goal moved");
        let moved_id = report.migrated[0]
            .new_item_id
            .clone()
            .expect("the moved goal's item");
        let child = WorkGraphService::with_scope(
            Arc::clone(&store),
            child_realm,
            meerkat::WorkNamespace::default(),
        );
        let moved = child
            .get_view(
                None,
                None,
                meerkat::WorkItemId::new(moved_id).expect("item id"),
            )
            .await
            .expect("the moved goal");
        assert_eq!(
            moved.targets.finish_by,
            held_target.map(|finish_by| finish_by.parse().expect("finish-by")),
            "the moved goal carries the target of the item that was read"
        );
    }

    #[tokio::test]
    async fn a_clear_landing_between_drops_nothing_from_a_moved_goal() {
        a_moved_goal_carries_the_targets_read_with_its_item(
            Some(FINISH_BY),
            serde_json::json!({ "op": "clear" }),
        )
        .await;
    }

    #[tokio::test]
    async fn a_set_landing_between_adds_nothing_to_a_moved_goal() {
        a_moved_goal_carries_the_targets_read_with_its_item(
            None,
            serde_json::json!({ "op": "set", "value": FINISH_BY }),
        )
        .await;
    }
}
