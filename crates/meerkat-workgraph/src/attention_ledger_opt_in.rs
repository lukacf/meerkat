//! The host's opt-in to the attention weighing ledger, as a typed value.
//!
//! A host states in its configuration documents whether it opted in
//! (`[tools] workgraph_attention_ledger_enabled`, off unless set) and where
//! it keeps the ledger's continuity witness
//! (`[tools] workgraph_attention_continuity_witness_dir`, no default). The
//! core crate reads the two keys from the documents
//! (`meerkat_core::WorkGraphAttentionHostKeys`); this module reads the two
//! statements from that value ([`AttentionLedgerOptIn::from_host_keys`],
//! [`AttentionWitnessPlace::from_host_keys`]) and carries them, unjudged, to
//! the places that receive them. A host puts them on its service as one
//! value ([`AttentionLedgerHost`],
//! [`WorkGraphService::with_attention_ledger_host`]); from there:
//!
//! - **The store is told.** Putting the value on a service tells the
//!   service's store of it at once
//!   (`WorkGraphStore::attention_ledger_host_stated`). The durable store
//!   keeps one fact from it: this store object was built for a host that
//!   opted in. Such a store object makes no write that appends an event
//!   over a file that holds a ledger while it holds no continuity witness;
//!   the write is refused typed, with nothing committed. A stock host opens
//!   its realm's store more than once in some processes, and only the
//!   object its start step ran on holds the witness: another object's write
//!   would pass the ledger and close attention turns at the witness
//!   holder's next look. A host that did not opt in is not touched by this.
//! - **Host start.** [`WorkGraphService::run_attention_ledger_host_start`]
//!   hands both to the service's own store, once in a host's start: after
//!   everything in that start that moves or re-creates attention bindings,
//!   and before anything that can start a turn. It goes through the store's
//!   trait method (`WorkGraphStore::attention_ledger_host_start`), so the
//!   host needs no concrete store: a store with no durable ledger of its own
//!   answers that it took nothing. Opening a store hands it nothing:
//!   [`SqliteWorkGraphStore::open`] is the only open, for every host.
//!   The durable store's own step is in this file (`host_start`): for a
//!   host that opted in it first gives the store the host's continuity
//!   witness, when the host named a directory for it. The store must hold
//!   the witness before its ledger is created, because the creation is what
//!   enrolls it.
//! - **Turn start.** [`WorkGraphService::attention_ledger_opt_in`] reads the
//!   value back where a turn start is offered.
//!
//! Nothing here decides anything about a turn from the value. One branch
//! reads it, in the durable store's host start step: a host that did not
//! opt in returns at once, so that it reads nothing, writes nothing and
//! leaves a witness directory it named untouched. What an opted-in host
//! start does to the store is the store's to do, and whether a start may
//! happen is `WorkAttentionLifecycleMachine`'s to say. The witness's place
//! is carried the same way: whether a directory may hold a witness
//! (absolute, there, outside the state root) is the store's entry's to say.
//! An opted-in host's start step FAILS, with nothing of a ledger made, when
//! the store holds no witness (the host named no directory, or the store
//! refused the one it named), when the witness refuses to be enrolled for a
//! new ledger, and when the file's ledger is of a version this release does
//! not know. It does NOT fail on a ledger that is closed (one that exists
//! with no witness enrolled for it, one the witness does not carry, or one
//! whose store was written past it by a writer that holds no witness): the
//! step answers that the host goes on with attention turns closed, and why
//! (`AttentionLedgerHostStartOutcome::TakenAttentionTurnsClosed`), the host
//! says so once, and a declared restore opens the ledger.

use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use crate::SqliteWorkGraphStore;
use crate::{
    AttentionLedgerHostStart, AttentionLedgerHostStartOutcome, AttentionWitnessPlace,
    WorkGraphError, WorkGraphService,
};

/// Whether a host opted in to the attention weighing ledger.
///
/// A host fact: read once from what the host's configuration documents
/// state by [`AttentionLedgerOptIn::from_host_keys`] and handed on as it was
/// read. The default is the documents' default: opted out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AttentionLedgerOptIn {
    /// The host did not opt in: the key is absent or `false`.
    #[default]
    OptedOut,
    /// The host opted in: the key is `true`.
    OptedIn,
}

impl AttentionLedgerOptIn {
    /// Read the host's statement from what its configuration documents
    /// state: the `[tools]` key `workgraph_attention_ledger_enabled`, as the
    /// core crate read it from the documents. This is the only reader of
    /// that statement.
    pub fn from_host_keys(keys: &meerkat_core::WorkGraphAttentionHostKeys) -> Self {
        if keys.ledger_enabled {
            Self::OptedIn
        } else {
            Self::OptedOut
        }
    }

    /// The host's statement as the raw fact the machine takes: `true` when
    /// the host opted in. For the one place a turn-start offer is built,
    /// where the value goes into the offer as it is. It is not a verdict:
    /// whether a start may happen is the machine's to say, from this fact
    /// among others.
    pub const fn is_opted_in(self) -> bool {
        matches!(self, Self::OptedIn)
    }
}

/// The place of a host's continuity witness under the name this line first
/// gave it. It is the store's own type: the directory, the state root that
/// directory must lie outside of, and the store's stable label on the host.
pub type AttentionContinuityWitnessPlace = AttentionWitnessPlace;

/// Reading and using the place of a host's continuity witness.
///
/// The witness is a small file the host owns, outside whatever is backed up
/// and put back with the state root. It is what tells a state root that was
/// put back from a copy from one that was only restarted. A place is
/// carried and nothing more: it is not checked here. The store's entry that
/// takes hold of the witness refuses a directory that is not absolute, is
/// not there, or resolves to the state root or inside it, and nobody
/// creates the directory (a missing one may be a volume that is not
/// mounted).
///
/// The host's start and an operator's commands on the same store must name
/// the same three values: a command that states another label holds another
/// file.
impl AttentionWitnessPlace {
    /// Read the place from what the host's configuration documents state:
    /// the `[tools]` key `workgraph_attention_continuity_witness_dir`, as
    /// written and as the core crate read it from the documents. `None`
    /// when the key is absent: there is no default directory. This is the
    /// only reader of that statement. It does not read the opt-in: a host
    /// that names a directory and did not opt in still has a place, which
    /// its start leaves untouched.
    pub fn from_host_keys(
        keys: &meerkat_core::WorkGraphAttentionHostKeys,
        state_root: impl Into<PathBuf>,
        store_label: impl Into<String>,
    ) -> Option<Self> {
        keys.continuity_witness_dir
            .as_ref()
            .map(|directory| Self::in_directory(directory, state_root, store_label))
    }

    /// The place in `directory`, for a caller that was told the directory
    /// some other way than the host's configuration (an operator's command
    /// line).
    pub fn in_directory(
        directory: impl Into<PathBuf>,
        state_root: impl Into<PathBuf>,
        store_label: impl Into<String>,
    ) -> Self {
        Self {
            state_root: state_root.into(),
            directory: directory.into(),
            store_label: store_label.into(),
        }
    }

    /// Take hold of the witness at this place and give it to `store`. One
    /// holder has a witness at a time, and a store takes one witness, once:
    /// a handle that already holds the witness of this place keeps it and
    /// answers `Ok`. An `Err` says why `store` does not hold the witness of
    /// this place.
    ///
    /// A host's start does this itself
    /// ([`WorkGraphService::run_attention_ledger_host_start`]). This is the
    /// door for an operator's command that opens the store on its own, with
    /// the host stopped: the declared restore
    /// ([`SqliteWorkGraphStore::declare_attention_ledger_restored`]) seats
    /// the witness the store holds, and a reconciliation is the witness
    /// holder's act.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn hold_on(&self, store: &SqliteWorkGraphStore) -> Result<(), String> {
        store.hold_file_attention_continuity_witness(
            &self.state_root,
            &self.directory,
            &self.store_label,
        )
    }
}

/// What a host states about the attention weighing ledger: what the host
/// puts on its [`WorkGraphService`].
///
/// [`Default`] is a host that stated nothing: opted out, no witness place.
/// [`AttentionLedgerHost::new`] is a host that read its opt-in; a host that
/// named a directory for the continuity witness adds its place with
/// [`AttentionLedgerHost::with_continuity_witness_place`]. The value holds
/// no store: the host start step goes to the store the service was built
/// over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttentionLedgerHost {
    opt_in: AttentionLedgerOptIn,
    witness_place: Option<AttentionWitnessPlace>,
}

impl AttentionLedgerHost {
    /// The host that read `opt_in` from its configuration.
    pub fn new(opt_in: AttentionLedgerOptIn) -> Self {
        Self {
            opt_in,
            witness_place: None,
        }
    }

    /// [`Self::new`], for a host that names the durable store it opened.
    /// The store is not kept: the host start step goes to the store the
    /// service was built over, which must be this one.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn of_sqlite_store(
        _store: Arc<SqliteWorkGraphStore>,
        opt_in: AttentionLedgerOptIn,
    ) -> Self {
        Self::new(opt_in)
    }

    /// Add where the host keeps the continuity witness of its store's
    /// ledger, as [`AttentionWitnessPlace::from_host_keys`] read it. `None` is
    /// a host that named no directory.
    #[must_use]
    pub fn with_continuity_witness_place(mut self, place: Option<AttentionWitnessPlace>) -> Self {
        self.witness_place = place;
        self
    }

    /// The host's opt-in, as it was read.
    pub fn opt_in(&self) -> AttentionLedgerOptIn {
        self.opt_in
    }

    /// Where the host keeps the continuity witness, when it named a
    /// directory.
    pub fn continuity_witness_place(&self) -> Option<&AttentionWitnessPlace> {
        self.witness_place.as_ref()
    }

    /// What this host hands its store in its start: the opt-in as the raw
    /// fact, and the witness place.
    pub fn to_host_start(&self) -> AttentionLedgerHostStart {
        AttentionLedgerHostStart {
            opted_in: self.opt_in.is_opted_in(),
            witness_place: self.witness_place.clone(),
        }
    }
}

/// The durable store's step of a host's start: what
/// `SqliteWorkGraphStore`'s `WorkGraphStore::attention_ledger_host_start`
/// forwards to. It answers `Taken` for a host that did not opt in (whose
/// step does nothing) and for an opted-in host whose witness carries its
/// ledger, and `TakenAttentionTurnsClosed` with the reason for an opted-in
/// host that goes on over a closed ledger.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sqlite_attention_ledger_host_start(
    store: &SqliteWorkGraphStore,
    start: &AttentionLedgerHostStart,
) -> Result<AttentionLedgerHostStartOutcome, WorkGraphError> {
    host_start(store, start)
}

/// HOST-START SEAM. The one place the host's opt-in reaches the durable
/// store. The store's own entry for a host start (the adoption of the
/// ledger) takes `store` and `opt_in` here, at every start of an opted-in
/// host and not only the first. A declared restore is not a step of a host
/// start: it is an operator's command, run once after the files were put
/// back and before the host starts.
///
/// A host that did not opt in returns at once: nothing is read, nothing is
/// written, and a witness directory it named is not touched. That one
/// branch is about a file and a run, not about a start of a turn, and it is
/// the only place in this module that reads the value.
///
/// For a host that opted in the step has one order:
///
/// 1. The witness. The place the host named is held, or the start FAILS
///    with the store's reason. Several starts in one process run over one
///    store handle: the handle keeps the witness it took at the first, and
///    naming the same place again is no refusal.
/// 2. No witness, no start. A handle that holds no witness after that (the
///    host named no directory) FAILS the start before anything is read or
///    written, in words that name the configuration key.
/// 3. The ledger's own start for an opted-in host
///    (`start_attention_ledger_for_an_opted_in_host`): the creation,
///    enrolled or not at all, and then one settling reading of the witness,
///    which counts a resolution the witness was told of and had not counted
///    when the last process died. Its answers split in two:
///    - the start FAILS, and nothing of a ledger was made: the witness
///      refused the enrollment; the file's ledger is of a version this
///      release does not know; the store failed. A host that called the
///      step does not go on: it revives no member.
///    - the start goes on with attention turns CLOSED, and the answer says
///      why: the ledger exists with no witness enrolled for it, its head
///      was lost and made anew closed, the witness does not carry it (a
///      state directory put back from a copy, a witness file that is
///      gone), or the witness carries it and the store was written past it
///      by a writer that holds no witness. A declared restore opens such a
///      ledger, and a host has to be able to start beside it.
/// 4. The adoption, after the settling reading: it finds the ledger there
///    and the witness settled.
///
/// A later start of an enrolled ledger the witness carries only reads.
#[cfg(not(target_arch = "wasm32"))]
fn host_start(
    store: &SqliteWorkGraphStore,
    start: &AttentionLedgerHostStart,
) -> Result<AttentionLedgerHostStartOutcome, WorkGraphError> {
    if !start.opted_in {
        return Ok(AttentionLedgerHostStartOutcome::Taken);
    }
    let opt_in = AttentionLedgerOptIn::OptedIn;
    if let Some(place) = &start.witness_place {
        place.hold_on(store).map_err(|reason| {
            WorkGraphError::Store(format!(
                "the continuity witness of the attention ledger is not held in {}: {reason}; \
                 a host that opted in does not start without the witness it named",
                place.directory.display()
            ))
        })?;
    }
    if !store.holds_attention_continuity_witness() {
        return Err(WorkGraphError::Store(
            "this host opted in to the attention ledger and its store was given no continuity \
             witness: name a directory for it (`[tools] \
             workgraph_attention_continuity_witness_dir`); a host that opted in does not start \
             without its witness, and no ledger was made"
                .to_string(),
        ));
    }
    let outcome = store
        .start_attention_ledger_for_an_opted_in_host()
        .map_err(|refusal| {
            WorkGraphError::Store(format!(
                "this host opted in to the attention ledger and does not start: {refusal}. \
                 With `[tools] workgraph_attention_ledger_enabled` off the host starts without \
                 the attention ledger"
            ))
        })?;
    store.adopt_attention_weighing_ledger_at_host_start(opt_in);
    Ok(outcome)
}

impl WorkGraphService {
    /// Put what the host states about the attention weighing ledger on this
    /// service. A service holds the default (opted out, no witness place)
    /// until its host says otherwise. A rescoped copy of this service (see
    /// `meerkat_mob::mob_scoped_workgraph_service`) should carry the value
    /// along with [`Self::attention_ledger_host`].
    ///
    /// The statement is told to the store this service was built over, as
    /// it is and unjudged (`WorkGraphStore::attention_ledger_host_stated`).
    /// The durable store keeps from it that the store object was built for
    /// a host that opted in: until that object holds the host's continuity
    /// witness (the host start step gives it one) it makes no write that
    /// appends an event over a file that holds a ledger. A host that did
    /// not opt in changes nothing in its store.
    #[must_use]
    pub fn with_attention_ledger_host(mut self, host: AttentionLedgerHost) -> Self {
        self.store()
            .attention_ledger_host_stated(&host.to_host_start());
        self.attention_ledger_host = host;
        self
    }

    /// What the host put on this service with
    /// [`Self::with_attention_ledger_host`].
    pub fn attention_ledger_host(&self) -> &AttentionLedgerHost {
        &self.attention_ledger_host
    }

    /// TURN-START SEAM. The host's opt-in to the attention weighing ledger
    /// as the host put it on this service: what the place that offers a
    /// turn start reads and hands on, and what the goal attention status
    /// read hands the store's read.
    pub fn attention_ledger_opt_in(&self) -> AttentionLedgerOptIn {
        self.attention_ledger_host.opt_in
    }

    /// Hand what the host states about the attention weighing ledger to the
    /// store this service was built over, once in the host's start
    /// (`WorkGraphStore::attention_ledger_host_start`). The durable store
    /// runs its step: for a host that did not opt in that is no step; for a
    /// host that opted in the store is first given the host's continuity
    /// witness, when the host named a directory for it, then starts the
    /// ledger for an opted-in host (made with the witness enrolled or not
    /// at all, the witness settled once) and adopts it.
    ///
    /// An `Err` is a host that does not go on with its start, and nothing
    /// of a ledger was made: the store holds no witness (the host named no
    /// directory, or the one it named was refused), the witness refused the
    /// enrollment, or the file's ledger is of a version this release does
    /// not know.
    ///
    /// The answer says whether the store took the statement, and how. A
    /// store with no durable ledger of its own (a memory store, a storage
    /// provider's) answers `NotTaken`: for a host that opted in that is
    /// logged as a warning, because such a host keeps no ledger and holds
    /// no witness. `TakenAttentionTurnsClosed` is a host that starts over a
    /// ledger that is closed (it exists with no witness enrolled for it, the
    /// witness does not carry it, or its store was written past it by a
    /// writer that holds no witness): nothing is started from the ledger
    /// until a restore is declared. It is logged here once, as a warning,
    /// with its reason; a host that reports its start reads it from the
    /// answer.
    ///
    /// The host calls this after every step of its start that moves or
    /// re-creates attention bindings (a realm migration, for one) and before
    /// anything that can start a turn: what the store does with the value
    /// reads the bindings as they stand when it runs.
    pub async fn run_attention_ledger_host_start(
        &self,
    ) -> Result<AttentionLedgerHostStartOutcome, WorkGraphError> {
        let start = self.attention_ledger_host.to_host_start();
        let outcome = self.store().attention_ledger_host_start(&start).await?;
        match outcome {
            AttentionLedgerHostStartOutcome::NotTaken if start.opted_in => tracing::warn!(
                "this host opted in to the WorkGraph attention ledger over a store that keeps \
                 none: no ledger is made, no continuity witness is held and no attention turn \
                 is started from it"
            ),
            AttentionLedgerHostStartOutcome::TakenAttentionTurnsClosed { reason } => {
                tracing::warn!(
                    ?reason,
                    "this host starts with attention turns closed: nothing is started from \
                     the WorkGraph attention ledger of its store until a restore is declared \
                     with the witness directory"
                );
            }
            AttentionLedgerHostStartOutcome::NotTaken | AttentionLedgerHostStartOutcome::Taken => {}
        }
        Ok(outcome)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{MemoryWorkGraphStore, WorkNamespace};

    const KEY: &str = "workgraph_attention_ledger_enabled";

    /// What a host's configuration document `document` states, as the core
    /// crate reads it from the document.
    fn config_from(document: &str) -> meerkat_core::WorkGraphAttentionHostKeys {
        meerkat_core::WorkGraphAttentionHostKeys::from_toml_str(document).expect("config document")
    }

    /// THE KEY IS READ AS IT IS WRITTEN. An absent key and an explicit
    /// `false` read opted out, `true` reads opted in, and the WorkGraph
    /// tools gate does not stand in for it.
    #[test]
    fn the_opt_in_is_read_from_the_host_configuration_and_is_off_unless_set() {
        assert_eq!(
            AttentionLedgerOptIn::default(),
            AttentionLedgerOptIn::OptedOut
        );
        assert_eq!(
            AttentionLedgerOptIn::from_host_keys(
                &meerkat_core::WorkGraphAttentionHostKeys::default()
            ),
            AttentionLedgerOptIn::OptedOut,
            "an absent key"
        );
        assert_eq!(
            AttentionLedgerOptIn::from_host_keys(&config_from(&format!(
                "[tools]\n{KEY} = false\n"
            ))),
            AttentionLedgerOptIn::OptedOut,
            "an explicit off"
        );
        assert_eq!(
            AttentionLedgerOptIn::from_host_keys(&config_from(&format!("[tools]\n{KEY} = true\n"))),
            AttentionLedgerOptIn::OptedIn,
            "an explicit on"
        );
        assert_eq!(
            AttentionLedgerOptIn::from_host_keys(&config_from(
                "[tools]\nworkgraph_enabled = true\n"
            )),
            AttentionLedgerOptIn::OptedOut,
            "the WorkGraph tools gate is another key"
        );
        assert!(AttentionLedgerOptIn::OptedIn.is_opted_in());
        assert!(!AttentionLedgerOptIn::OptedOut.is_opted_in());
        assert!(!AttentionLedgerOptIn::default().is_opted_in());
    }

    /// THE TURN-START SEAM CARRIES THE VALUE. A service holds opted out
    /// unless its host put the opt-in on it, whichever constructor built it;
    /// what the host put there is what the accessor answers, on the service
    /// and on its clones.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_service_carries_the_opt_in_its_host_put_on_it() {
        let memory: Arc<dyn crate::WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
        let plain = WorkGraphService::new(Arc::clone(&memory));
        assert_eq!(
            plain.attention_ledger_opt_in(),
            AttentionLedgerOptIn::OptedOut
        );
        let scoped =
            WorkGraphService::with_scope(Arc::clone(&memory), "realm", WorkNamespace::default());
        assert_eq!(
            scoped.attention_ledger_opt_in(),
            AttentionLedgerOptIn::OptedOut
        );
        let granted = WorkGraphService::with_namespace_grant(
            Arc::clone(&memory),
            scoped.namespace_grant().clone(),
        )
        .expect("a valid grant");
        assert_eq!(
            granted.attention_ledger_opt_in(),
            AttentionLedgerOptIn::OptedOut
        );
        assert_eq!(
            AttentionLedgerHost::default().opt_in(),
            AttentionLedgerOptIn::OptedOut
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(
            SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3")).expect("open"),
        );
        let durable = WorkGraphService::with_scope(
            Arc::clone(&store) as Arc<dyn crate::WorkGraphStore>,
            "realm",
            WorkNamespace::default(),
        );
        for opt_in in [
            AttentionLedgerOptIn::OptedOut,
            AttentionLedgerOptIn::OptedIn,
        ] {
            let host = AttentionLedgerHost::of_sqlite_store(Arc::clone(&store), opt_in);
            assert_eq!(host.opt_in(), opt_in);
            let service = durable.clone().with_attention_ledger_host(host);
            assert_eq!(service.attention_ledger_opt_in(), opt_in);
            assert_eq!(service.clone().attention_ledger_opt_in(), opt_in);
            assert_eq!(
                service.execution_bridge().attention_ledger_opt_in(),
                opt_in,
                "the execution bridge is the same service"
            );
            assert_eq!(
                service.attention_ledger_host().opt_in(),
                opt_in,
                "what a rescoped copy carries along"
            );
            assert_eq!(
                service
                    .with_attention_ledger_host(AttentionLedgerHost::default())
                    .attention_ledger_opt_in(),
                AttentionLedgerOptIn::OptedOut
            );
        }
        assert_eq!(
            durable.attention_ledger_opt_in(),
            AttentionLedgerOptIn::OptedOut,
            "the service the copies were made from is as it was"
        );
    }

    /// Every object of the file and every row of its schema record.
    #[cfg(not(target_arch = "wasm32"))]
    fn file_schema(path: &std::path::Path) -> (Vec<String>, Vec<String>) {
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .expect("open the file read-only");
        let rows = |sql: &str| -> Vec<String> {
            let mut statement = conn.prepare(sql).expect("prepare");
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .expect("query")
                .collect::<Result<Vec<_>, _>>()
                .expect("rows")
        };
        (
            rows(
                "SELECT type || ' ' || name || ' ' || COALESCE(sql, '') FROM sqlite_master \
                 ORDER BY type, name",
            ),
            rows("SELECT domain || ' ' || version FROM meerkat_schema ORDER BY domain"),
        )
    }

    /// AN OPTED-OUT HOST START IS NO STEP AT ALL. For a host that stated
    /// nothing, and for one whose configuration says off, the start step
    /// returns and the file holds exactly the objects and the schema record
    /// `open` left: the released WorkGraph domain and nothing of the ledger.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_opted_out_host_start_leaves_the_file_as_open_left_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = Arc::new(SqliteWorkGraphStore::open(&path).expect("open"));
        let opened = file_schema(&path);
        assert!(
            opened
                .0
                .iter()
                .all(|object| !object.contains("workgraph_attention_weighing")),
            "no object of the ledger: {:?}",
            opened.0
        );
        assert_eq!(
            opened.1,
            vec![format!(
                "{} {}",
                crate::WORKGRAPH_DOMAIN.name,
                crate::WORKGRAPH_DOMAIN.supported_version()
            )],
            "the schema record holds the released domain only"
        );

        let service = WorkGraphService::with_scope(
            Arc::clone(&store) as Arc<dyn crate::WorkGraphStore>,
            "realm",
            WorkNamespace::default(),
        );
        // A host that stated nothing.
        service
            .run_attention_ledger_host_start()
            .await
            .expect("no step");
        assert_eq!(file_schema(&path), opened);
        // A host whose configuration says off.
        let explicit_off = AttentionLedgerOptIn::from_host_keys(&config_from(&format!(
            "[tools]\n{KEY} = false\n"
        )));
        service
            .clone()
            .with_attention_ledger_host(AttentionLedgerHost::of_sqlite_store(
                Arc::clone(&store),
                explicit_off,
            ))
            .run_attention_ledger_host_start()
            .await
            .expect("an opted-out step");
        assert_eq!(file_schema(&path), opened);

        // A memory store's service has no durable store to hand anything to.
        WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()))
            .run_attention_ledger_host_start()
            .await
            .expect("no step");
    }

    /// AN OPTED-IN HOST START RUNS AND LEAVES THE RELEASED DOMAIN ALONE. What
    /// an opted-in host start does to the file is the store's own entry's;
    /// this row holds what is true with and without it: on a store that
    /// holds a witness (the rows' own, kept in memory) the step returns Ok,
    /// it can run again, and every object and the schema record of the
    /// released WorkGraph domain are what `open` left.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_opted_in_host_start_runs_and_leaves_the_released_domain_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = Arc::new(SqliteWorkGraphStore::open(&path).expect("open"));
        store
            .hold_attention_continuity_witness(Arc::new(crate::store::KeptWitness::default()))
            .expect("the row's witness");
        let released = |path: &std::path::Path| {
            let (objects, record) = file_schema(path);
            (
                objects
                    .into_iter()
                    .filter(|object| !object.contains("workgraph_attention_weighing"))
                    .collect::<Vec<_>>(),
                record
                    .into_iter()
                    .filter(|row| row.starts_with(&format!("{} ", crate::WORKGRAPH_DOMAIN.name)))
                    .collect::<Vec<_>>(),
            )
        };
        let opened = released(&path);

        let service = WorkGraphService::with_scope(
            Arc::clone(&store) as Arc<dyn crate::WorkGraphStore>,
            "realm",
            WorkNamespace::default(),
        )
        .with_attention_ledger_host(AttentionLedgerHost::of_sqlite_store(
            Arc::clone(&store),
            AttentionLedgerOptIn::OptedIn,
        ));
        service
            .run_attention_ledger_host_start()
            .await
            .expect("an opted-in step");
        assert_eq!(released(&path), opened);
        service
            .run_attention_ledger_host_start()
            .await
            .expect("the step of a second start");
        assert_eq!(released(&path), opened);
    }

    const WITNESS_KEY: &str = "workgraph_attention_continuity_witness_dir";

    /// THE WITNESS DIRECTORY IS READ AS IT IS WRITTEN AND HAS NO DEFAULT. A
    /// configuration without the key gives no place, whatever the opt-in
    /// says; with the key the place carries the directory as written (a
    /// relative one too: the store's entry refuses it, not this reader), the
    /// state root and the label it was handed, and the opt-in does not enter
    /// into it.
    #[test]
    fn the_witness_place_is_read_from_the_host_configuration_and_has_no_default() {
        assert_eq!(
            AttentionWitnessPlace::from_host_keys(
                &meerkat_core::WorkGraphAttentionHostKeys::default(),
                "/state",
                "store"
            ),
            None,
            "an absent key"
        );
        assert_eq!(
            AttentionWitnessPlace::from_host_keys(
                &config_from(&format!("[tools]\n{KEY} = true\n")),
                "/state",
                "store"
            ),
            None,
            "the opt-in names no directory"
        );
        for (written, opted_in) in [
            ("/var/lib/witness", false),
            ("/var/lib/witness", true),
            ("witness", true),
        ] {
            let config = config_from(&format!(
                "[tools]\n{KEY} = {opted_in}\n{WITNESS_KEY} = \"{written}\"\n"
            ));
            let place =
                AttentionWitnessPlace::from_host_keys(&config, "/state", "store").expect("a place");
            assert_eq!(place.directory, std::path::Path::new(written));
            assert_eq!(place.state_root, std::path::Path::new("/state"));
            assert_eq!(place.store_label, "store");
            assert_eq!(
                place,
                AttentionContinuityWitnessPlace::in_directory(written, "/state", "store"),
                "the same place however it was named"
            );
            assert_eq!(
                AttentionLedgerOptIn::from_host_keys(&config).is_opted_in(),
                opted_in,
                "the opt-in is its own key"
            );
            // What the host hands its store carries both, as they were read.
            let start = AttentionLedgerHost::new(AttentionLedgerOptIn::from_host_keys(&config))
                .with_continuity_witness_place(Some(place.clone()))
                .to_host_start();
            assert_eq!(start.opted_in, opted_in);
            assert_eq!(start.witness_place, Some(place));
        }
        let nothing = AttentionLedgerHost::default();
        assert_eq!(nothing.continuity_witness_place(), None);
        assert_eq!(nothing.to_host_start(), AttentionLedgerHostStart::default());
    }

    /// The file names in a witness directory, sorted.
    #[cfg(not(target_arch = "wasm32"))]
    fn names_in(directory: &std::path::Path) -> Vec<String> {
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

    #[cfg(not(target_arch = "wasm32"))]
    fn host_service(
        store: &Arc<SqliteWorkGraphStore>,
        opt_in: AttentionLedgerOptIn,
        place: Option<AttentionWitnessPlace>,
    ) -> WorkGraphService {
        WorkGraphService::with_scope(
            Arc::clone(store) as Arc<dyn crate::WorkGraphStore>,
            "realm",
            WorkNamespace::default(),
        )
        .with_attention_ledger_host(
            AttentionLedgerHost::new(opt_in).with_continuity_witness_place(place),
        )
    }

    /// THE STEP GOES TO THE SERVICE'S OWN STORE, WHICH SAYS WHETHER IT TOOK
    /// IT. A durable store (here one that holds a witness) takes the host's
    /// statement whatever it says, opted out too; a memory store keeps no
    /// ledger and answers that it took nothing, for an opted-in host as
    /// well (which is logged, and is not an error).
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn the_host_start_step_says_whether_the_store_took_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = Arc::new(
            SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3")).expect("open"),
        );
        store
            .hold_attention_continuity_witness(Arc::new(crate::store::KeptWitness::default()))
            .expect("the row's witness");
        for opt_in in [
            AttentionLedgerOptIn::OptedOut,
            AttentionLedgerOptIn::OptedIn,
        ] {
            assert_eq!(
                host_service(&store, opt_in, None)
                    .run_attention_ledger_host_start()
                    .await
                    .expect("a durable store's step"),
                AttentionLedgerHostStartOutcome::Taken,
                "{opt_in:?}"
            );
            let memory = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::new()))
                .with_attention_ledger_host(AttentionLedgerHost::new(opt_in));
            assert_eq!(
                memory
                    .run_attention_ledger_host_start()
                    .await
                    .expect("a memory store's step"),
                AttentionLedgerHostStartOutcome::NotTaken,
                "{opt_in:?}"
            );
        }
    }

    /// AN OPTED-IN HOST START HOLDS THE WITNESS BEFORE THE LEDGER IS MADE.
    /// The host names a directory outside its state root. Before any start
    /// the directory is empty. The start takes hold of the witness and then
    /// adopts: the ledger's creation finds the witness held and enrolls it,
    /// which is what writes the witness file. A second start over the same
    /// store handle (a second launch in one process) keeps the witness the
    /// handle took and writes nothing. Another handle of the same file
    /// cannot hold the same witness: one holder at a time.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_opted_in_host_start_holds_the_witness_before_the_ledger_is_made() {
        let state = tempfile::tempdir().expect("state root");
        let witness = tempfile::tempdir().expect("witness directory");
        let path = state.path().join("workgraph.sqlite3");
        let store = Arc::new(SqliteWorkGraphStore::open(&path).expect("open"));
        let place = AttentionWitnessPlace::in_directory(witness.path(), state.path(), "store");
        let service = host_service(&store, AttentionLedgerOptIn::OptedIn, Some(place.clone()));
        assert_eq!(
            service.attention_ledger_host().continuity_witness_place(),
            Some(&place)
        );
        assert!(
            names_in(witness.path()).is_empty(),
            "nothing before a start"
        );

        service
            .run_attention_ledger_host_start()
            .await
            .expect("the start step");
        let names = names_in(witness.path());
        assert!(
            names.iter().any(|name| name.ends_with(".witness")),
            "the creation enrolled the witness the store held: {names:?}"
        );
        assert!(
            names
                .iter()
                .all(|name| name.starts_with("attention-continuity-")),
            "only the witness's own files: {names:?}"
        );
        assert!(
            file_schema(&path)
                .0
                .iter()
                .any(|object| object.contains("workgraph_attention_weighing")),
            "the opted-in start made the ledger"
        );

        // A second launch in the same process: a copy of the same service.
        let witness_bytes = |names: &[String]| -> Vec<Vec<u8>> {
            names
                .iter()
                .filter(|name| name.ends_with(".witness"))
                .map(|name| std::fs::read(witness.path().join(name)).expect("read the witness"))
                .collect()
        };
        let before = witness_bytes(&names);
        service
            .clone()
            .run_attention_ledger_host_start()
            .await
            .expect("the step of a second start");
        assert_eq!(names_in(witness.path()), names, "nothing new was written");
        assert_eq!(witness_bytes(&names), before, "the witness is as it was");

        // Another handle of the same file, the same place.
        let second = Arc::new(SqliteWorkGraphStore::open(&path).expect("open again"));
        let refused = place.hold_on(&second).expect_err("one holder at a time");
        assert!(refused.contains("another holder"), "{refused}");
        let failed = host_service(&second, AttentionLedgerOptIn::OptedIn, Some(place))
            .run_attention_ledger_host_start()
            .await
            .expect_err("a named witness that cannot be held fails the start");
        assert!(failed.to_string().contains("another holder"), "{failed}");
    }

    /// AN OPTED-OUT HOST THAT NAMED A DIRECTORY LEAVES IT EMPTY. The start of
    /// a host that did not opt in returns at once: the witness directory
    /// holds no file afterwards (not the witness, not its lock) and the
    /// store file holds exactly what `open` left.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_opted_out_host_start_with_a_directory_leaves_the_directory_empty() {
        let state = tempfile::tempdir().expect("state root");
        let witness = tempfile::tempdir().expect("witness directory");
        let path = state.path().join("workgraph.sqlite3");
        let store = Arc::new(SqliteWorkGraphStore::open(&path).expect("open"));
        let opened = file_schema(&path);
        let service = host_service(
            &store,
            AttentionLedgerOptIn::OptedOut,
            Some(AttentionWitnessPlace::in_directory(
                witness.path(),
                state.path(),
                "store",
            )),
        );
        for _ in 0..2 {
            service
                .run_attention_ledger_host_start()
                .await
                .expect("an opted-out step");
            assert_eq!(file_schema(&path), opened, "no ledger was made");
            assert!(
                names_in(witness.path()).is_empty(),
                "the witness directory is untouched: {:?}",
                names_in(witness.path())
            );
        }
    }

    /// A DIRECTORY THE STORE REFUSES FAILS THE START AND CREATES NOTHING. A
    /// relative directory, one that is not there, the state root itself and
    /// a directory inside it are each refused by the store's entry; the
    /// opted-in start step answers an `Err` that carries the entry's reason,
    /// before the adoption: the store file holds what `open` left (no
    /// ledger was created closed), nothing is created where the directory
    /// was to be, and no witness file exists anywhere.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_directory_the_store_refuses_fails_the_start_and_creates_nothing() {
        let state = tempfile::tempdir().expect("state root");
        let inside = state.path().join("witness");
        std::fs::create_dir(&inside).expect("a directory inside the state root");
        let elsewhere = tempfile::tempdir().expect("another place");
        let missing = elsewhere.path().join("not-mounted");
        let path = state.path().join("workgraph.sqlite3");
        drop(SqliteWorkGraphStore::open(&path).expect("open"));
        let opened = file_schema(&path);

        for (directory, expected) in [
            (std::path::PathBuf::from("witness"), "not an absolute path"),
            (missing.clone(), "cannot be resolved"),
            (state.path().to_path_buf(), "inside the restored root"),
            (inside.clone(), "inside the restored root"),
        ] {
            let store = Arc::new(SqliteWorkGraphStore::open(&path).expect("open"));
            let place = AttentionWitnessPlace::in_directory(&directory, state.path(), "store");
            let failed = host_service(&store, AttentionLedgerOptIn::OptedIn, Some(place.clone()))
                .run_attention_ledger_host_start()
                .await
                .expect_err("a named witness that cannot be held fails the start");
            assert!(
                failed.to_string().contains(expected),
                "{}: {failed}",
                directory.display()
            );
            assert_eq!(
                file_schema(&path),
                opened,
                "{}: nothing was created",
                directory.display()
            );
            // The same host, opted out, is not asked and starts.
            host_service(&store, AttentionLedgerOptIn::OptedOut, Some(place))
                .run_attention_ledger_host_start()
                .await
                .expect("an opted-out host does not touch the place");
        }
        assert!(!missing.exists(), "the directory was not created");
        assert!(names_in(&inside).is_empty(), "nothing was written inside");
        assert!(
            names_in(state.path())
                .iter()
                .all(|name| !name.contains("witness.") && !name.ends_with(".witness")),
            "no witness file in the state root: {:?}",
            names_in(state.path())
        );
    }

    /// The head of the file's attention ledger: `None` when the ledger was
    /// not made (only its empty tables are there), else whether a witness
    /// is enrolled for it.
    #[cfg(not(target_arch = "wasm32"))]
    fn ledger_head(path: &std::path::Path) -> Option<bool> {
        use rusqlite::OptionalExtension;
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open the store file read-only")
            .query_row(
                "SELECT enrolled FROM workgraph_attention_weighing_head WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .expect("the ledger's head table")
    }

    /// A store object over `path` that holds `witness`: a host whose store
    /// was given its witness, at each of its starts.
    #[cfg(not(target_arch = "wasm32"))]
    fn witnessed(
        path: &std::path::Path,
        witness: &Arc<crate::store::KeptWitness>,
    ) -> Arc<SqliteWorkGraphStore> {
        let store = Arc::new(SqliteWorkGraphStore::open(path).expect("open"));
        store
            .hold_attention_continuity_witness(witness.clone())
            .expect("the row's witness");
        store
    }

    /// The hand-over of the rows below: the turn reaches its runner.
    #[cfg(not(target_arch = "wasm32"))]
    struct Runner;

    #[cfg(not(target_arch = "wasm32"))]
    #[async_trait::async_trait]
    impl crate::AttentionTurnHandOver for Runner {
        type Error = std::convert::Infallible;

        async fn hand_over(
            &self,
            _turn: &crate::StartedAttentionTurn,
        ) -> Result<(), crate::AttentionTurnHandOverError<Self::Error>> {
            Ok(())
        }
    }

    /// A goal a host operator makes for a session, and the turn it owes,
    /// started. The goal is made through `service` as a door hands it to
    /// the requests of an operator it signed in: the operator is another
    /// than the goal's target, so the first turn is owed.
    #[cfg(not(target_arch = "wasm32"))]
    async fn started_turn(service: &WorkGraphService, title: &str) -> crate::StartedAttentionTurn {
        let request: crate::GoalCreateRequest = serde_json::from_value(serde_json::json!({
            "title": title,
            "target": { "kind": "session", "session_id": meerkat_core::SessionId::new() },
            "mode": "pursue",
        }))
        .expect("a goal request");
        let goal = service
            .clone()
            .with_commit_origin(crate::WorkGraphCommitOrigin::Operator {
                principal: "operator-of-the-rows".to_string(),
            })
            .create_goal(request)
            .await
            .expect("create goal");
        match service
            .offer_owed_attention_turn(&goal.item, &goal.attention, "the-rows-session", &Runner)
            .await
        {
            Ok(crate::AttentionTurnStart::HandedOver(turn)) => turn,
            other => panic!("expected a turn handed over, got {other:?}"),
        }
    }

    const NO_WITNESS: &str = "was given no continuity witness";

    /// NO WITNESS, NO START. An opted-in host that named no directory, on a
    /// store handle that was given no witness, is refused before anything
    /// is read or written: the store file is what `open` left, at a first
    /// start and at a second. Beside a ledger an earlier host made with its
    /// witness the same host is refused the same way and the file is as
    /// that host left it. The same handle, opted out, is not asked.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_opted_in_host_start_with_no_witness_fails_and_makes_no_ledger() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = Arc::new(SqliteWorkGraphStore::open(&path).expect("open"));
        let opened = file_schema(&path);
        for start in 0..2 {
            let failed = host_service(&store, AttentionLedgerOptIn::OptedIn, None)
                .run_attention_ledger_host_start()
                .await
                .expect_err("no witness, no start");
            assert!(failed.to_string().contains(NO_WITNESS), "{failed}");
            assert_eq!(
                file_schema(&path),
                opened,
                "start {start}: nothing was made"
            );
        }
        drop(store);

        // Beside a ledger a witness is enrolled for.
        let witness = Arc::new(crate::store::KeptWitness::default());
        let held = witnessed(&path, &witness);
        host_service(&held, AttentionLedgerOptIn::OptedIn, None)
            .run_attention_ledger_host_start()
            .await
            .expect("a start that holds its witness");
        drop(held);
        assert_eq!(
            ledger_head(&path),
            Some(true),
            "the ledger was made, enrolled"
        );
        let enrolled = file_schema(&path);
        let bare = Arc::new(SqliteWorkGraphStore::open(&path).expect("open"));
        let failed = host_service(&bare, AttentionLedgerOptIn::OptedIn, None)
            .run_attention_ledger_host_start()
            .await
            .expect_err("no witness beside an enrolled ledger");
        assert!(failed.to_string().contains(NO_WITNESS), "{failed}");
        assert_eq!(file_schema(&path), enrolled);
        host_service(&bare, AttentionLedgerOptIn::OptedOut, None)
            .run_attention_ledger_host_start()
            .await
            .expect("an opted-out host is not asked for a witness");
    }

    /// A REFUSING WITNESS AND A LATER LEDGER VERSION FAIL THE START. A
    /// witness that refuses the enrollment fails the first start and no
    /// ledger is made (the file has the ledger's empty tables and no head);
    /// the next start meets the same question, and once the witness takes
    /// the enrollment the ledger is made with it. A ledger of a version
    /// this release does not know fails the start with what to do about it,
    /// and the file is not written; the same host, opted out, starts.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_opted_in_host_start_fails_on_a_refusing_witness_and_on_a_later_ledger_version() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let witness = Arc::new(crate::store::KeptWitness::default());
        let store = witnessed(&path, &witness);
        witness.refuse_next("enroll");
        let failed = host_service(&store, AttentionLedgerOptIn::OptedIn, None)
            .run_attention_ledger_host_start()
            .await
            .expect_err("the witness refused the enrollment");
        assert!(
            failed.to_string().contains("refused the enrollment"),
            "{failed}"
        );
        assert_eq!(ledger_head(&path), None, "no ledger was made");
        host_service(&store, AttentionLedgerOptIn::OptedIn, None)
            .run_attention_ledger_host_start()
            .await
            .expect("the witness takes the enrollment at the next start");
        assert_eq!(ledger_head(&path), Some(true));

        // A later release wrote a newer ledger into the file.
        let moved = rusqlite::Connection::open(&path)
            .expect("open the store file")
            .execute(
                "UPDATE meerkat_schema SET version = version + 1
                  WHERE domain = 'workgraph-attention-weighing'",
                [],
            )
            .expect("a later ledger version");
        assert_eq!(moved, 1);
        let before = file_schema(&path);
        for start in 0..2 {
            let failed = host_service(&store, AttentionLedgerOptIn::OptedIn, None)
                .run_attention_ledger_host_start()
                .await
                .expect_err("a ledger of a later version");
            let said = failed.to_string();
            assert!(
                said.contains("which this binary does not know")
                    && said.contains("Start the release that wrote it")
                    && said.contains("workgraph_attention_ledger_enabled"),
                "start {start}: {said}"
            );
            assert_eq!(
                file_schema(&path),
                before,
                "start {start}: nothing was written"
            );
        }
        host_service(&store, AttentionLedgerOptIn::OptedOut, None)
            .run_attention_ledger_host_start()
            .await
            .expect("the same host with the key off starts");
        assert_eq!(file_schema(&path), before);
    }

    /// Every file of `from` copied into the empty directory `to`.
    #[cfg(not(target_arch = "wasm32"))]
    fn copy_files(from: &std::path::Path, to: &std::path::Path) {
        for name in names_in(from) {
            std::fs::copy(from.join(&name), to.join(&name)).expect("copy a store file");
        }
    }

    /// A CLOSED LEDGER DOES NOT FAIL THE START, AND THE ANSWER SAYS WHY. A
    /// ledger that exists with no witness enrolled for it (made on a handle
    /// that held none), and a ledger whose state was put back from a copy
    /// so that the witness no longer carries it, each let an opted-in host
    /// that holds a witness start: the step answers that the host goes on
    /// with attention turns closed, with the reason, at every start; the
    /// first ledger stays not enrolled, and the settling reading of the
    /// second unseats the witness. Only a declared restore opens either.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_opted_in_host_starts_beside_a_closed_ledger_and_one_that_was_put_back() {
        use crate::AttentionTurnsClosed as Closed;

        // A ledger that exists closed.
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let bare = SqliteWorkGraphStore::open(&path).expect("open");
        bare.ensure_attention_weighing_ledger()
            .expect("a ledger made on a handle with no witness");
        drop(bare);
        assert_eq!(ledger_head(&path), Some(false));
        let witness = Arc::new(crate::store::KeptWitness::default());
        let held = witnessed(&path, &witness);
        for start in 0..2 {
            assert_eq!(
                host_service(&held, AttentionLedgerOptIn::OptedIn, None)
                    .run_attention_ledger_host_start()
                    .await
                    .unwrap_or_else(|error| panic!(
                        "start {start} beside a closed ledger: {error}"
                    )),
                AttentionLedgerHostStartOutcome::TakenAttentionTurnsClosed {
                    reason: Closed::LedgerExistsClosed
                },
                "start {start}"
            );
            assert_eq!(ledger_head(&path), Some(false), "it stays closed");
        }

        // A state that was put back from a copy.
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let witness = Arc::new(crate::store::KeptWitness::default());
        let store = witnessed(&path, &witness);
        assert_eq!(
            host_service(&store, AttentionLedgerOptIn::OptedIn, None)
                .run_attention_ledger_host_start()
                .await
                .expect("the first start"),
            AttentionLedgerHostStartOutcome::Taken
        );
        drop(store);
        let aside = tempfile::tempdir().expect("a place aside");
        copy_files(dir.path(), aside.path());

        let store = witnessed(&path, &witness);
        let service = host_service(&store, AttentionLedgerOptIn::OptedIn, None);
        service
            .run_attention_ledger_host_start()
            .await
            .expect("the second start");
        started_turn(&service, "started, then the state is put back").await;
        assert!(!witness.unseated());
        drop(service);
        drop(store);
        for name in names_in(dir.path()) {
            std::fs::remove_file(dir.path().join(name)).expect("remove a store file");
        }
        copy_files(aside.path(), dir.path());

        let store = witnessed(&path, &witness);
        assert_eq!(
            host_service(&store, AttentionLedgerOptIn::OptedIn, None)
                .run_attention_ledger_host_start()
                .await
                .expect("a host starts beside a ledger its witness does not carry"),
            AttentionLedgerHostStartOutcome::TakenAttentionTurnsClosed {
                reason: Closed::ContinuityNotCarried
            }
        );
        assert!(
            witness.unseated(),
            "the settling reading found a ledger the witness does not carry"
        );
        assert_eq!(ledger_head(&path), Some(true), "enrolled, and closed");
    }

    /// How many records the file's attention ledger holds.
    #[cfg(not(target_arch = "wasm32"))]
    fn ledger_records(path: &std::path::Path) -> i64 {
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open the store file read-only")
            .query_row(
                "SELECT COUNT(*) FROM workgraph_attention_weighing",
                [],
                |row| row.get(0),
            )
            .expect("the ledger's records")
    }

    /// A HOST'S START SETTLES THE WITNESS, THEN ADOPTS, AND A LATER START
    /// ONLY READS. The store holds two things a start has to deal with: a
    /// turn's end that the ledger committed and the witness had not counted
    /// when the process died (the row's witness refuses that one count),
    /// and a binding with no record (its record is removed, as on a store
    /// that got the binding before the ledger). An opted-out start on that
    /// state settles nothing and adopts nothing. The next opted-in start,
    /// on a new store handle that holds the same witness, does both in the
    /// one start, the settling reading first: the witness counts the
    /// resolution and carries the ledger, and the binding has its record.
    /// A start after that only reads: behind another connection's write
    /// lock it answers at once, asks the witness nothing and writes
    /// nothing.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_opted_in_host_start_settles_then_adopts_and_a_later_start_only_reads() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let witness = Arc::new(crate::store::KeptWitness::default());
        let store = witnessed(&path, &witness);
        let service = host_service(&store, AttentionLedgerOptIn::OptedIn, None);
        assert_eq!(
            service
                .run_attention_ledger_host_start()
                .await
                .expect("the first start"),
            AttentionLedgerHostStartOutcome::Taken
        );
        // A binding whose record is gone.
        let request: crate::GoalCreateRequest = serde_json::from_value(serde_json::json!({
            "title": "a binding with no record",
            "target": { "kind": "session", "session_id": meerkat_core::SessionId::new() },
            "mode": "pursue",
        }))
        .expect("a goal request");
        let unrecorded = service.create_goal(request).await.expect("create goal");
        let removed = rusqlite::Connection::open(&path)
            .expect("open the store file")
            .execute(
                "DELETE FROM workgraph_attention_weighing WHERE binding_id = ?1",
                rusqlite::params![unrecorded.attention.binding_id.as_str()],
            )
            .expect("remove the record");
        assert_eq!(removed, 1);
        // A turn's end the witness has not counted.
        let turn = started_turn(&service, "ended, then the process died").await;
        witness.refuse_next("resolutions_committed");
        service
            .complete_attention_turn(&turn)
            .await
            .expect("the completion stands in the ledger");
        assert_eq!(
            witness.counts(),
            (1, 0),
            "the witness has not counted the end"
        );
        assert_eq!(ledger_records(&path), 1);
        drop(service);
        drop(store);

        let store = witnessed(&path, &witness);
        host_service(&store, AttentionLedgerOptIn::OptedOut, None)
            .run_attention_ledger_host_start()
            .await
            .expect("an opted-out step");
        assert_eq!(
            witness.counts(),
            (1, 0),
            "an opted-out start settles nothing"
        );
        assert_eq!(ledger_records(&path), 1, "and adopts nothing");
        drop(store);

        let store = witnessed(&path, &witness);
        let service = host_service(&store, AttentionLedgerOptIn::OptedIn, None);
        assert_eq!(
            service
                .run_attention_ledger_host_start()
                .await
                .expect("the next opted-in start"),
            AttentionLedgerHostStartOutcome::Taken
        );
        assert_eq!(
            witness.counts(),
            (1, 1),
            "the start's settling reading counted the resolution"
        );
        assert!(!witness.unseated(), "and the witness carries the ledger");
        assert_eq!(
            ledger_records(&path),
            2,
            "the binding with no record was adopted in the same start"
        );

        // A later start only reads.
        let asked = witness.calls();
        let holder = rusqlite::Connection::open(&path).expect("another connection");
        holder
            .execute_batch("BEGIN IMMEDIATE")
            .expect("another connection holds the write lock");
        assert_eq!(
            service
                .run_attention_ledger_host_start()
                .await
                .expect("a later start behind a held write lock"),
            AttentionLedgerHostStartOutcome::Taken
        );
        assert_eq!(witness.calls(), asked, "the witness was asked nothing");
        holder.execute_batch("ROLLBACK").expect("the lock let go");
        assert_eq!(ledger_records(&path), 2);
        assert_eq!(witness.counts(), (1, 1));
    }

    #[test]
    fn a_service_holds_what_its_host_stated_and_its_copies_carry_it() {
        let silent = WorkGraphService::new(Arc::new(MemoryWorkGraphStore::default()));
        assert_eq!(
            silent.attention_ledger_opt_in(),
            AttentionLedgerOptIn::OptedOut
        );
        assert!(!silent.attention_ledger_opt_in().is_opted_in());
        assert_eq!(
            silent.attention_ledger_host(),
            &AttentionLedgerHost::default()
        );
        assert_eq!(
            silent.attention_ledger_host().to_host_start(),
            AttentionLedgerHostStart::default()
        );

        let place = AttentionWitnessPlace {
            state_root: PathBuf::from("/state"),
            directory: PathBuf::from("/witness"),
            store_label: "workgraph".to_string(),
        };
        let stated = WorkGraphService::with_scope(
            Arc::new(MemoryWorkGraphStore::default()),
            "realm",
            WorkNamespace::default(),
        )
        .with_attention_ledger_host(
            AttentionLedgerHost::new(AttentionLedgerOptIn::OptedIn)
                .with_continuity_witness_place(Some(place.clone())),
        );
        let copy = stated.clone();
        for service in [&stated, &copy] {
            assert!(service.attention_ledger_opt_in().is_opted_in());
            assert_eq!(
                service.attention_ledger_host().opt_in(),
                AttentionLedgerOptIn::OptedIn
            );
            assert_eq!(
                service.attention_ledger_host().continuity_witness_place(),
                Some(&place)
            );
            assert_eq!(
                service.attention_ledger_host().to_host_start(),
                AttentionLedgerHostStart {
                    opted_in: true,
                    witness_place: Some(place.clone()),
                }
            );
        }
    }
}
