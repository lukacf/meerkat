//! MobStorage bundle.
//!
//! Groups the event store with a session store for a mob's isolated storage.

#[cfg(not(target_arch = "wasm32"))]
use crate::store::SqliteMobStores;
use crate::store::private::{
    MobDefinitionEpochAppendOutcome, MobDefinitionEpochPersistenceAuthority,
    MobEventStoreSealed as _,
};
use crate::store::{
    ForkedParticipantStore, InMemoryForkedParticipantStore, InMemoryMobEventStore,
    InMemoryMobIdentityStatusStore, InMemoryMobIdentityStore, InMemoryMobRunStore,
    InMemoryMobRuntimeMetadataStore, InMemoryMobSpecStore, InMemoryRealmProfileStore,
    MobEventStore, MobIdentityMemberStore, MobIdentityStatusStore, MobIdentityStore, MobRunStore,
    MobRuntimeMetadataStore, MobSpecStore, RealmProfileStore, authority_validating_mob_run_store,
    current_definition_authority,
};
use crate::{
    IdentityRecordRows, IdentityRecordRowsReadError, MemberBindingHistory,
    MemberBindingHistoryReadError, MobDefinition, MobError,
    error::MobDefinitionProjectionMismatchKind,
    event::{MobEvent, MobEventKind, NewMobEvent},
};
use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::sync::Arc;

/// How many agents a refused definition update names per profile it would
/// drop from under them, and of the agents whose rows this build cannot
/// read; the rest are counted.
const HELD_PROFILE_AGENTS_NAMED: usize = 5;

/// The first [`HELD_PROFILE_AGENTS_NAMED`] of `agents` by name, and how
/// many more there are.
fn first_agents_named(agents: &std::collections::BTreeSet<String>) -> String {
    let named = agents
        .iter()
        .take(HELD_PROFILE_AGENTS_NAMED)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    match agents.len().saturating_sub(HELD_PROFILE_AGENTS_NAMED) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// Read-only health of the durable definition authority and spec projection.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobDefinitionProjectionHealth {
    Healthy {
        authority_epoch: u64,
        projection_revision: u64,
    },
    ProjectionMissing {
        authority_epoch: u64,
    },
    ProjectionStale {
        authority_epoch: u64,
        projection_revision: u64,
    },
    Diverged {
        authority_epoch: u64,
        projection_revision: u64,
        kind: MobDefinitionProjectionMismatchKind,
    },
}

/// Receipt for a durable definition epoch committed through [`MobStorage`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MobDefinitionRevision {
    pub epoch: u64,
    pub projection_revision: u64,
    pub event_cursor: u64,
}

/// Storage-minted canonical definition authority used to bind a later resume.
#[derive(Debug, Clone, PartialEq)]
pub struct MobDefinitionSnapshot {
    definition: MobDefinition,
    epoch: u64,
    event_cursor: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DefinitionProjectionComposition {
    Independent,
    AtomicSqlite,
}

impl MobDefinitionSnapshot {
    #[must_use]
    pub fn definition(&self) -> &MobDefinition {
        &self.definition
    }

    #[must_use]
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    #[must_use]
    pub const fn event_cursor(&self) -> u64 {
        self.event_cursor
    }
}

/// Why [`MobStorage::read_definition_snapshot`] refused or failed to read a
/// mob store's definition. The reader never creates, migrates or otherwise
/// writes a store file, whatever the outcome.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MobDefinitionSnapshotReadError {
    /// No store exists at the path.
    #[error("no mob store exists at {}", path.display())]
    StoreMissing { path: std::path::PathBuf },
    /// The file is not a mob store this build reads: it carries no mob
    /// schema, a schema from a newer build, or a schema this build does not
    /// recognize.
    #[error("{} is not a mob store this build reads: {detail}", path.display())]
    ForeignSchema {
        path: std::path::PathBuf,
        detail: String,
    },
    /// The store could not be read.
    #[error("mob store read failed: {0}")]
    Read(#[from] crate::store::MobStoreError),
}

/// One page of a mob's journal: the structural events after a cursor, in
/// cursor order, and the journal's latest cursor at the same read.
#[derive(Debug, Clone)]
pub struct MobEventsPage {
    mob_id: Option<crate::MobId>,
    events: Vec<MobEvent>,
    latest_cursor: u64,
}

impl MobEventsPage {
    /// A page that holds `events`, in cursor order, of a journal whose
    /// latest cursor is `latest_cursor`. It names no mob
    /// ([`Self::with_mob_id`]).
    #[must_use]
    pub const fn new(events: Vec<MobEvent>, latest_cursor: u64) -> Self {
        Self {
            mob_id: None,
            events,
            latest_cursor,
        }
    }

    /// This page, naming `mob_id` as the mob its journal belongs to.
    #[must_use]
    pub fn with_mob_id(mut self, mob_id: crate::MobId) -> Self {
        self.mob_id = Some(mob_id);
        self
    }

    /// The mob the journal belongs to, whatever the page holds: for a page
    /// read from a store file ([`MobStorage::read_stored_events`]), the mob
    /// the journal's first event names, and `None` for a journal that holds
    /// no event.
    #[must_use]
    pub const fn mob_id(&self) -> Option<&crate::MobId> {
        self.mob_id.as_ref()
    }

    /// The page's events, in cursor order.
    #[must_use]
    pub fn events(&self) -> &[MobEvent] {
        &self.events
    }

    /// The page's events, in cursor order.
    #[must_use]
    pub fn into_events(self) -> Vec<MobEvent> {
        self.events
    }

    /// The latest cursor of the journal when the page was read: 0 for a
    /// journal that holds no event. A page that ends below it is not the
    /// last one.
    #[must_use]
    pub const fn latest_cursor(&self) -> u64 {
        self.latest_cursor
    }
}

/// Why [`MobStorage::read_stored_events`] refused or failed to read a mob
/// store's journal. The read never creates, migrates or otherwise writes a
/// store file, whatever the outcome.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MobStoredEventsReadError {
    /// No store exists at the path.
    #[error("no mob store exists at {}", path.display())]
    StoreMissing { path: std::path::PathBuf },
    /// The file is not a mob store this build reads: it carries no mob
    /// schema, a schema from a newer build, or a schema this build does not
    /// recognize.
    #[error("{} is not a mob store this build reads: {detail}", path.display())]
    ForeignSchema {
        path: std::path::PathBuf,
        detail: String,
    },
    /// The store could not be read.
    #[error("mob store read failed: {0}")]
    Read(#[from] crate::store::MobStoreError),
}

/// Why [`MobStorage::read_stored_creator`] refused or failed to read a mob
/// store's creation record. The read never creates, migrates or otherwise
/// writes a store file, whatever the outcome.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MobStoredCreationReadError {
    /// No store exists at the path.
    #[error("no mob store exists at {}", path.display())]
    StoreMissing { path: std::path::PathBuf },
    /// The file is not a mob store this build reads: it carries no mob
    /// schema, a schema from a newer build, or a schema this build does not
    /// recognize.
    #[error("{} is not a mob store this build reads: {detail}", path.display())]
    ForeignSchema {
        path: std::path::PathBuf,
        detail: String,
    },
    /// The store could not be read, or its creation record could not be
    /// decoded.
    #[error("mob store read failed: {0}")]
    Read(#[from] crate::store::MobStoreError),
}

/// Why [`MobStorage::read_stored_owner_bridge_binding`] refused or failed to
/// read the owner binding of a mob store. The read never creates, migrates
/// or otherwise writes a store file, whatever the outcome.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MobStoredOwnerReadError {
    /// No store exists at the path.
    #[error("no mob store exists at {}", path.display())]
    StoreMissing { path: std::path::PathBuf },
    /// The file is not a mob store this build reads: it carries no mob
    /// schema, a schema from a newer build, or a schema this build does not
    /// recognize.
    #[error("{} is not a mob store this build reads: {detail}", path.display())]
    ForeignSchema {
        path: std::path::PathBuf,
        detail: String,
    },
    /// The store could not be read, or a row of its journal could not be
    /// decoded.
    #[error("mob store read failed: {0}")]
    Read(#[from] crate::store::MobStoreError),
    /// The journal was read, and its history does not recover an owner
    /// binding as a cold resume recovers it: its definition epochs are out
    /// of sequence, or it holds two owner bindings that disagree.
    #[error("mob store history does not recover an owner binding: {0}")]
    History(#[source] Box<MobError>),
}

/// What [`MobStorage::read_stored_owner_bridge_binding`] found in a mob
/// store file that holds a mob: the mob, the owner bridge session bound to
/// it, and whether its host kept it past that session's archive.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct StoredMobOwner {
    /// The mob the store holds: the one whose definition is current in its
    /// journal.
    pub mob_id: crate::MobId,
    /// The owner bridge-session binding the mob was created with: the
    /// session that owns it, whether the mob is destroyed when that session
    /// is archived, and whether it is the session's implicit delegation
    /// mob. `None` for a mob no session owns.
    pub owner: Option<crate::runtime::OwnerBridgeSessionLifecycleAuthority>,
    /// Whether the mob's journal records that its host kept it past its
    /// owner session's archive: the binding in `owner` is as the mob was
    /// created with, and the mob no longer ends with that archive. False
    /// for a mob no session owns.
    pub owner_archive_cleanup_cleared: bool,
}

impl StoredMobOwner {
    /// Whether the mob still ends with its owner session's archive, as the
    /// restore of the mob decides it
    /// ([`crate::runtime::OwnerBridgeSessionLifecycle::destroys_at_owner_archive`]):
    /// its binding says it is destroyed then, and its host has not kept it.
    /// False for a mob no session owns.
    pub fn destroys_at_owner_archive(&self) -> bool {
        self.owner.clone().is_some_and(|authority| {
            crate::runtime::OwnerBridgeSessionLifecycle::new(
                authority,
                self.owner_archive_cleanup_cleared,
            )
            .destroys_at_owner_archive()
        })
    }
}

/// What [`MobStorage::read_creation_provenance`] found in a mob store file:
/// who created its mob, or which of two different facts leaves that
/// unanswered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum StoredMobCreation {
    /// The store holds a mob, and its creation record says who created it.
    Recorded(crate::MobProvenance),
    /// The store keeps creation records and holds no mob: none was created
    /// in it, or a finished destroy finalized its record.
    NoMob,
    /// An earlier release wrote the store and this build has not opened it
    /// for writing since: its schema has no table for creation records. It
    /// may hold a mob, and who created that mob is recorded nowhere.
    PredatesCreationRecords,
}

/// One member of a mob's roster as the mob's store holds it, read with
/// no running mob ([`MobStorage::stored_roster`]): a COLD row.
///
/// It holds what a start of the mob would read on its roster entry from
/// the store alone: who the member is, which incarnation, the role it was
/// seated under, its labels, who spawned it, what it was forked from,
/// its session, and whether its retirement or its kickoff is still owed.
/// It is as of the last event the journal committed and the
/// identity rows as they stood at the read.
///
/// What a cold row CANNOT hold, so that it is not read as a loaded mob's
/// roster entry: the member's status (whether it is running, retiring or
/// broken is the running mob's fact, held by its machine and its
/// runtime, and a store has none); whether the member is materialized in
/// a process; and the role its session was last BUILT under, which
/// differs from `role` after a role migration until the session's next
/// build (a running mob reads that from the build, a store only from the
/// seat row). A caller that needs one of those loads the mob.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct StoredRosterMember {
    /// The member's identity.
    pub agent_identity: crate::AgentIdentity,
    /// The generation of the incarnation the journal holds seated.
    pub generation: crate::Generation,
    /// The profile the member was seated under (its spawn role).
    pub role: crate::ProfileName,
    /// The member's labels, as a loaded roster's entry reads them after a
    /// start: its last seat row's labels, or, for a store-owned identity
    /// whose row is its record for them (the row records an owed label
    /// restamp, or an adoption from a roster spec wrote it and the seat is
    /// as the adoption found it), the identity row's labels. They are the
    /// labels of the ROSTER ENTRY: a live session keeps the labels it was
    /// built with until its next build, which no store says.
    pub labels: BTreeMap<String, String>,
    /// The member whose own turn created this one, when one did.
    pub spawned_by: Option<crate::AgentIdentity>,
    /// The member and session this member was forked from, for a
    /// fork-derived member.
    pub fork_source: Option<meerkat_core::ForkBuildSource>,
    /// The member's bridge session as the journal records it, when it
    /// records one. It is an id and nothing more: the row does not say
    /// that the session still exists or that it can be restored (a failed
    /// restore is found by a load and stored nowhere), and a member placed
    /// on another host has none here.
    pub bridge_session_id: Option<meerkat_core::SessionId>,
    /// Whether a start of the mob would recover a retirement of this
    /// member as pending: the journal's last epoch holds a
    /// retirement-started row of this identity at this generation and no
    /// retired row of the same pair. A stored fact, not a status: such a
    /// member is retiring, or has ended and its retired row is not written
    /// yet, and the journal cannot say which. A running mob shows the
    /// first as retiring and no longer lists the second. A row before the
    /// journal's last reset, and a row whose retirement ended, do not mark
    /// a member seated since.
    pub retirement_started: bool,
    /// Whether a start of the mob would hold a kickoff of this member as
    /// owed: the member's last kickoff row since its seat row (and since a
    /// reset row of it, where an older store holds one) is at `pending` or
    /// `starting`, so no later row records the kickoff's outcome. A start
    /// recovers such a kickoff and wakes the member to run it. Until then
    /// the work is held by the mob's store: the store of the member's
    /// session need not hold any of it.
    pub kickoff_owed: bool,
}

/// One member of a mob's stored roster with its seat record, read with no
/// running mob ([`MobStorage::stored_roster_with_seats`]).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct StoredSeatedMember {
    /// The member's cold row.
    pub member: StoredRosterMember,
    /// Who seated the member's life, as its seat rows say: the record
    /// [`crate::MobHandle::member_seat`] answers for the same member of the
    /// running mob, read from the same projection of the journal. `None`
    /// where the journal's seat rows hold no reading of the incarnation
    /// the roster holds seated.
    ///
    /// It is a fact of the journal and allows nothing. As for a running
    /// mob, the seat of an identity entry's member is the host's whoever
    /// asked for the identity: a reader that follows who asked reads the
    /// identity's own record, which a cold row does not carry.
    pub seat: Option<crate::MemberSeat>,
}

/// Storage bundle for a mob.
///
/// Contains both the mob event store (structural state) and session
/// store (for meerkat sessions). Each mob has its own isolated storage.
#[derive(Clone)]
pub struct MobStorage {
    /// Event store for mob structural events.
    pub(crate) events: Arc<dyn MobEventStore>,
    /// Flow run persistence store.
    pub(crate) runs: Arc<dyn MobRunStore>,
    /// Flow spec persistence store.
    pub(crate) specs: Arc<dyn MobSpecStore>,
    /// Proof that the event and spec stores share one built-in transaction boundary.
    pub(crate) definition_projection_composition: DefinitionProjectionComposition,
    /// Runtime metadata store for supervisor authority and compatibility projections.
    pub(crate) runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
    /// Sole desired-state authority for identity intent, leases, and immutable custody.
    pub(crate) identity: Arc<dyn MobIdentityStore>,
    /// Optional built-in-only transaction joining identity authority to the
    /// structural member and identity-local wiring event targets. Custom store
    /// compositions cannot provide this implicitly.
    pub(crate) identity_member: Option<Arc<dyn MobIdentityMemberStore>>,
    /// Replaceable output-only identity convergence diagnostics.
    pub(crate) identity_status: Arc<dyn MobIdentityStatusStore>,
    /// Process-owned ordering custody scoped to this exact storage composition.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) identity_status_projection_order: crate::runtime::IdentityStatusProjectionOrder,
    /// Realm-scoped reusable profile store.
    pub(crate) realm_profiles: Option<Arc<dyn RealmProfileStore>>,
    /// Source-owned forked-participant capability records.
    ///
    /// Optional for the same reason as `realm_profiles`: a custom store
    /// composition cannot provide it implicitly, and a runtime without it
    /// simply cannot own forked-participant capabilities.
    pub(crate) forked_participants: Option<Arc<dyn ForkedParticipantStore>>,
}

impl MobStorage {
    /// Create a storage bundle with in-memory stores (for tests and ephemeral mobs).
    pub fn in_memory() -> Self {
        Self::in_memory_over(InMemoryMobEventStore::new())
    }

    /// [`Self::in_memory`], and a handle on its event log, for rows that need
    /// a stored row as an older build wrote it.
    #[cfg(test)]
    pub(crate) fn in_memory_with_event_log_for_test()
    -> (Self, crate::store::InMemoryEventLogForTest) {
        let events = InMemoryMobEventStore::new();
        let log = events.event_log_for_test();
        (Self::in_memory_over(events), log)
    }

    fn in_memory_over(events: InMemoryMobEventStore) -> Self {
        let (runs, specs) = Self::in_memory_flow_stores();
        let identity = InMemoryMobIdentityStore::paired_with_event_store(
            &events,
            Arc::new(crate::store::SystemMobIdentityStoreClock),
        );
        let identity_member: Arc<dyn MobIdentityMemberStore> = Arc::new(identity.clone());
        Self {
            events: Arc::new(events),
            runs,
            specs,
            definition_projection_composition: DefinitionProjectionComposition::Independent,
            runtime_metadata: Arc::new(InMemoryMobRuntimeMetadataStore::new()),
            identity: Arc::new(identity),
            identity_member: Some(identity_member),
            identity_status: Arc::new(InMemoryMobIdentityStatusStore::new()),
            #[cfg(not(target_arch = "wasm32"))]
            identity_status_projection_order:
                crate::runtime::IdentityStatusProjectionOrder::default(),
            realm_profiles: Some(Arc::new(InMemoryRealmProfileStore::new())),
            forked_participants: Some(Arc::new(InMemoryForkedParticipantStore::new())),
        }
    }

    /// Create in-memory run/spec stores for flow persistence.
    pub fn in_memory_flow_stores() -> (Arc<dyn MobRunStore>, Arc<dyn MobSpecStore>) {
        (
            authority_validating_mob_run_store(Arc::new(InMemoryMobRunStore::new())),
            Arc::new(InMemoryMobSpecStore::new()),
        )
    }

    /// Build a full storage bundle from a custom event store and in-memory flow stores.
    pub fn with_events(events: Arc<dyn MobEventStore>) -> Self {
        let (runs, specs) = Self::in_memory_flow_stores();
        Self {
            events,
            runs,
            specs,
            definition_projection_composition: DefinitionProjectionComposition::Independent,
            runtime_metadata: Arc::new(InMemoryMobRuntimeMetadataStore::new()),
            identity: Arc::new(InMemoryMobIdentityStore::new()),
            identity_member: None,
            identity_status: Arc::new(InMemoryMobIdentityStatusStore::new()),
            #[cfg(not(target_arch = "wasm32"))]
            identity_status_projection_order:
                crate::runtime::IdentityStatusProjectionOrder::default(),
            realm_profiles: Some(Arc::new(InMemoryRealmProfileStore::new())),
            forked_participants: Some(Arc::new(InMemoryForkedParticipantStore::new())),
        }
    }

    /// Test-only convenience with explicitly ephemeral identity authority.
    #[cfg(test)]
    pub(crate) fn with_events_and_runtime_metadata(
        events: Arc<dyn MobEventStore>,
        runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
    ) -> Self {
        let (runs, specs) = Self::in_memory_flow_stores();
        Self {
            events,
            runs,
            specs,
            definition_projection_composition: DefinitionProjectionComposition::Independent,
            runtime_metadata,
            identity: Arc::new(InMemoryMobIdentityStore::new()),
            identity_member: None,
            identity_status: Arc::new(InMemoryMobIdentityStatusStore::new()),
            #[cfg(not(target_arch = "wasm32"))]
            identity_status_projection_order:
                crate::runtime::IdentityStatusProjectionOrder::default(),
            realm_profiles: Some(Arc::new(InMemoryRealmProfileStore::new())),
            forked_participants: Some(Arc::new(InMemoryForkedParticipantStore::new())),
        }
    }

    /// Build a storage bundle from custom store implementations.
    pub fn custom(
        events: Arc<dyn MobEventStore>,
        runs: Arc<dyn MobRunStore>,
        specs: Arc<dyn MobSpecStore>,
        identity: Arc<dyn MobIdentityStore>,
        identity_status: Arc<dyn MobIdentityStatusStore>,
    ) -> Self {
        Self::custom_with_runtime_metadata(
            events,
            runs,
            specs,
            Arc::new(InMemoryMobRuntimeMetadataStore::new()),
            identity,
            identity_status,
        )
    }

    /// Build a storage bundle from custom store implementations, including runtime metadata.
    pub fn custom_with_runtime_metadata(
        events: Arc<dyn MobEventStore>,
        runs: Arc<dyn MobRunStore>,
        specs: Arc<dyn MobSpecStore>,
        runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
        identity: Arc<dyn MobIdentityStore>,
        identity_status: Arc<dyn MobIdentityStatusStore>,
    ) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        let identity_status_projection_order =
            crate::runtime::IdentityStatusProjectionOrder::for_status_store(&identity_status);
        Self {
            events,
            runs: authority_validating_mob_run_store(runs),
            specs,
            definition_projection_composition: DefinitionProjectionComposition::Independent,
            runtime_metadata,
            identity,
            identity_member: None,
            identity_status,
            #[cfg(not(target_arch = "wasm32"))]
            identity_status_projection_order,
            realm_profiles: None,
            forked_participants: None,
        }
    }

    /// Attach the realm-scoped reusable profile store used by mob runtimes.
    pub fn with_realm_profile_store(
        mut self,
        realm_profiles: Option<Arc<dyn RealmProfileStore>>,
    ) -> Self {
        self.realm_profiles = realm_profiles;
        self
    }

    /// Attach the source-owned forked-participant capability store.
    pub fn with_forked_participant_store(
        mut self,
        forked_participants: Option<Arc<dyn ForkedParticipantStore>>,
    ) -> Self {
        self.forked_participants = forked_participants;
        self
    }

    /// Borrow the forked-participant capability store, when composed.
    pub fn forked_participant_store(&self) -> Option<&Arc<dyn ForkedParticipantStore>> {
        self.forked_participants.as_ref()
    }

    /// Return whether the structural event log is empty.
    pub async fn is_event_log_empty(&self) -> Result<bool, crate::store::MobStoreError> {
        Ok(self.events.latest_cursor().await? == 0)
    }

    /// The lifecycle phase this store's mob resumes in: the phase its event
    /// log records, as a resume replays it. A completed stop reads
    /// `Stopped`; an actor's shutdown alone records no stop, so a mob that
    /// ran when its actor ended reads `Running`.
    ///
    /// This is a pre-actuation read: it builds no runtime and emits no
    /// event. `None` for a store whose log holds no mob.
    pub async fn recorded_phase(
        &self,
    ) -> Result<Option<crate::MobState>, crate::store::MobStoreError> {
        let events = self.events.replay_all().await?;
        if !events
            .iter()
            .any(|event| matches!(event.kind, MobEventKind::MobCreated { .. }))
        {
            return Ok(None);
        }
        Ok(Some(crate::runtime::recovered_public_phase_from_events(
            &events,
        )))
    }

    /// Read the definition that the persistent mob storage was created for.
    ///
    /// This is a pre-actuation read: it does not build a runtime, resume
    /// members, or emit events. `MobCreated` establishes epoch 1 and each
    /// `MobDefinitionUpdated` strict successor replaces that authority; reset
    /// does not manufacture another creation event.
    pub async fn created_definition(
        &self,
    ) -> Result<Option<MobDefinition>, crate::store::MobStoreError> {
        Ok(self
            .created_definition_snapshot()
            .await?
            .map(|snapshot| snapshot.definition))
    }

    /// The definition this store's mob had at `revision`: the one its create
    /// recorded for revision 1, and for a later revision the one the
    /// definition update that committed it recorded
    /// ([`Self::update_definition`]). `None` for revision 0, for a revision
    /// the mob has not reached, and for a store whose log holds no mob.
    ///
    /// This is a pre-actuation read: it builds no runtime and emits no
    /// event.
    pub async fn definition_at_revision(
        &self,
        revision: u64,
    ) -> Result<Option<MobDefinition>, crate::store::MobStoreError> {
        let events = self.events.replay_all().await?;
        let Some((_, current)) = Self::current_definition_authority_for_log(&events)? else {
            return Ok(None);
        };
        if revision == 0 || revision > current {
            return Ok(None);
        }
        Ok(events.iter().find_map(|event| match &event.kind {
            MobEventKind::MobCreated { definition } if revision == 1 => {
                Some(definition.as_ref().clone())
            }
            MobEventKind::MobDefinitionUpdated { epoch, definition } if *epoch == revision => {
                Some(definition.as_ref().clone())
            }
            _ => None,
        }))
    }

    /// Read the owner bridge-session binding this persistent mob records,
    /// without building a runtime: the binding cold resume recovers from the
    /// mob's whole event history, validated by the same recovery (it survives
    /// `MobReset`; a conflicting duplicate is an error). `None` when the mob
    /// has no owner binding or no definition.
    pub async fn owner_bridge_binding(
        &self,
    ) -> Result<Option<crate::runtime::OwnerBridgeSessionLifecycleAuthority>, MobError> {
        Ok(self
            .owner_bridge_lifecycle()
            .await?
            .map(|lifecycle| lifecycle.authority))
    }

    /// [`Self::owner_bridge_binding`] together with whether the mob's
    /// history clears the owner-archive cleanup the binding owes, from the
    /// same read of the history.
    pub async fn owner_bridge_lifecycle(
        &self,
    ) -> Result<Option<crate::runtime::OwnerBridgeSessionLifecycle>, MobError> {
        let journal = self.events.replay_journal().await?;
        let Some(snapshot) = Self::current_definition_snapshot_for_log(&journal.events)? else {
            return Ok(None);
        };
        let mob_events = journal
            .events
            .into_iter()
            .filter(|event| event.mob_id == snapshot.definition.id)
            .collect::<Vec<_>>();
        let mob_records = journal
            .records
            .into_iter()
            .filter(|record| record.mob_id == snapshot.definition.id)
            .collect::<Vec<_>>();
        crate::runtime::owner_bridge_lifecycle_from_history(&mob_events, &mob_records)
    }

    /// Read the owner bridge-session binding of the persistent mob store at
    /// `path` with no running mob: the binding
    /// [`Self::owner_bridge_binding`] reads from an opened storage, recovered
    /// the same way from the same journal (the mob's whole event history,
    /// validated as cold resume validates it), read in one read
    /// transaction. It is the record a restore reads to decide whether the
    /// mob ends with its owner session's archive, for a caller that must
    /// know whose a mob is without loading it.
    ///
    /// `None` for a store that holds no mob. Otherwise the mob the store
    /// holds and its binding ([`StoredMobOwner`]); a mob no session owns
    /// answers a binding of `None`. The binding is written at the mob's
    /// create and never changes.
    ///
    /// With the binding it answers whether the journal records the host's
    /// keep of the mob past its owner session's archive
    /// ([`StoredMobOwner::owner_archive_cleanup_cleared`]), from the
    /// journal's host records in the same read transaction, as
    /// [`Self::owner_bridge_lifecycle`] reads it from an opened storage.
    /// [`StoredMobOwner::destroys_at_owner_archive`] says of the two
    /// together whether the mob still ends with that archive.
    ///
    /// It opens the file read-only and never creates, migrates or otherwise
    /// writes the store file, as [`Self::read_definition_snapshot`] does: no
    /// store is made for a missing path, a store an older release wrote is
    /// read as it is, no fence, lease or write lock is taken, and the
    /// process registers no observer for the path. What that reader says of
    /// the store's `-wal` and `-shm` files holds here too. A missing file is
    /// [`MobStoredOwnerReadError::StoreMissing`]; a file that is not a mob
    /// store this build reads (no mob schema, a schema from a newer build,
    /// an unrecognized schema) is [`MobStoredOwnerReadError::ForeignSchema`];
    /// a journal whose history a cold resume would refuse is
    /// [`MobStoredOwnerReadError::History`]. A failed read is an error,
    /// never a mob without an owner.
    ///
    /// The store may be one a mob runs on, in this process or another: the
    /// read sees the journal as it was committed when the read began. It
    /// reads the whole journal.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn read_stored_owner_bridge_binding(
        path: impl AsRef<Path>,
    ) -> Result<Option<StoredMobOwner>, MobStoredOwnerReadError> {
        let journal = crate::store::read_stored_journal_at(path.as_ref().to_path_buf())
            .await
            .map_err(|error| match error {
                MobDefinitionSnapshotReadError::StoreMissing { path } => {
                    MobStoredOwnerReadError::StoreMissing { path }
                }
                MobDefinitionSnapshotReadError::ForeignSchema { path, detail } => {
                    MobStoredOwnerReadError::ForeignSchema { path, detail }
                }
                MobDefinitionSnapshotReadError::Read(error) => MobStoredOwnerReadError::Read(error),
            })?;
        let Some(snapshot) = Self::current_definition_snapshot_for_log(&journal.events)? else {
            return Ok(None);
        };
        let mob_id = snapshot.definition.id;
        let mob_events = journal
            .events
            .into_iter()
            .filter(|event| event.mob_id == mob_id)
            .collect::<Vec<_>>();
        let mob_records = journal
            .records
            .into_iter()
            .filter(|record| record.mob_id == mob_id)
            .collect::<Vec<_>>();
        // The binding and the host's keep, by the function the open store's
        // read uses ([`Self::owner_bridge_lifecycle`]), over the events and
        // the host records of the one read transaction.
        let lifecycle =
            crate::runtime::owner_bridge_lifecycle_from_history(&mob_events, &mob_records)
                .map_err(|error| MobStoredOwnerReadError::History(Box::new(error)))?;
        let (owner, owner_archive_cleanup_cleared) = match lifecycle {
            Some(lifecycle) => (
                Some(lifecycle.authority),
                lifecycle.owner_archive_cleanup_cleared,
            ),
            None => (None, false),
        };
        Ok(Some(StoredMobOwner {
            mob_id,
            owner,
            owner_archive_cleanup_cleared,
        }))
    }

    /// Whether this persistent mob's history leaves a destroy to recover: a
    /// `MobDestroying` or `MobDestroyStorageFinalizing` in the current epoch,
    /// or a durable Destroy quiesce intent that no quiesce end or `MobReset`
    /// closed. Its next resume is the existing destroy recovery, never a fresh
    /// destroy admission.
    pub async fn destroy_recovery_pending(&self) -> Result<bool, MobError> {
        let events = self.events.replay_all().await?;
        let Some(snapshot) = Self::current_definition_snapshot_for_log(&events)? else {
            return Ok(false);
        };
        let mob_events = events
            .into_iter()
            .filter(|event| event.mob_id == snapshot.definition.id)
            .collect::<Vec<_>>();
        let epoch_start = mob_events
            .iter()
            .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
            .map_or(0, |position| position + 1);
        let destroy_admitted = mob_events[epoch_start..].iter().any(|event| {
            matches!(
                event.kind,
                MobEventKind::MobDestroying | MobEventKind::MobDestroyStorageFinalizing
            )
        });
        Ok(destroy_admitted
            || crate::runtime::recovered_lifecycle_quiesce_intent(&mob_events)
                == Some(crate::machines::mob_machine::PlacedCompletionLifecycleIntentKind::Destroy))
    }

    /// The incarnation this store's mob was created at, read without
    /// building a runtime: the one its create recorded, or, for a mob created
    /// before 0.9.4, the one its first 0.9.4 resume assigned. `None` for a
    /// store with no creation record yet: an empty store, or a mob from
    /// before 0.9.4 that no 0.9.4 runtime has resumed. A finished destroy
    /// whose files are not removed yet still answers its incarnation.
    pub async fn creation_incarnation(
        &self,
    ) -> Result<Option<meerkat_core::service::MobIncarnationId>, MobError> {
        Ok(self
            .events
            .creation_record()
            .await?
            .map(|record| record.incarnation))
    }

    /// The mob this store's creation record names while that record is not
    /// finalized, read without building a runtime. `None` for a store with
    /// no creation record, and for one whose record a finished destroy
    /// finalized. A store whose log is empty but answers `Some` is not an
    /// empty store: its log lost the `MobCreated` its record names
    /// ([`crate::IncarnationInconsistency::RecordWithoutCreation`]).
    pub async fn unfinalized_creation_mob(&self) -> Result<Option<crate::MobId>, MobError> {
        Ok(self
            .events
            .creation_record()
            .await?
            .filter(|record| !record.is_finalized())
            .map(|record| record.mob_id))
    }

    /// Who created the mob `mob_id` ([`crate::MobProvenance`]), as the
    /// creation record of the store file at `path` says, read with no
    /// running mob and without building a runtime. It is what
    /// [`crate::MobHandle::provenance`] reads for a running mob, for a mob
    /// that is not loaded.
    ///
    /// `None` when the record proves nothing about `mob_id`: the store
    /// holds no creation record (an empty store; a mob created before
    /// creation records existed that no later runtime has resumed; a store
    /// an earlier release wrote that this build has not opened for writing
    /// since, whose schema holds no creation record yet), the record is
    /// finalized (a finished destroy whose files are not removed yet), or
    /// the record names another mob than `mob_id` (a store file under
    /// another mob's name). A mob created before creation records existed
    /// that a later runtime has resumed answers
    /// [`crate::MobProvenance::Unrecorded`]: that resume recorded its
    /// creator as not known.
    ///
    /// It opens the file read-only and never creates, migrates or otherwise
    /// writes the store file, as [`Self::read_definition_snapshot`] does: no
    /// store is made for a missing path, no fence, lease or write lock is
    /// taken, and the process registers no observer for the path. What that
    /// reader says of the store's `-wal` and `-shm` files holds here too. A
    /// missing file is [`MobStoredCreationReadError::StoreMissing`]; a file
    /// that is not a mob store this build reads is
    /// [`MobStoredCreationReadError::ForeignSchema`].
    ///
    /// The store may be one a mob runs on, in this process or another: the
    /// read sees the record as it was committed when the read began.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn read_stored_creator(
        path: impl AsRef<Path>,
        mob_id: &crate::MobId,
    ) -> Result<Option<crate::MobProvenance>, MobStoredCreationReadError> {
        let record = crate::store::read_stored_creation_at(path.as_ref().to_path_buf()).await?;
        match record {
            crate::store::StoredCreationRecord::Record(record)
                if !record.is_finalized() && record.mob_id == *mob_id =>
            {
                Ok(Some(record.provenance()?))
            }
            _ => Ok(None),
        }
    }

    /// Test support: delete the event log of the persistent store at `path`
    /// without the destroy's clear, so its creation record stays as it was.
    #[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
    #[doc(hidden)]
    pub fn drop_event_log_for_test(path: &Path) -> Result<(), MobError> {
        rusqlite::Connection::open(path)
            .and_then(|connection| connection.execute("DELETE FROM mob_events", []))
            .map(|_| ())
            .map_err(|error| MobError::Internal(format!("drop the event log: {error}")))
    }

    /// The provenance this store's mob was created with
    /// ([`crate::MobProvenance`]), read without building a runtime, as
    /// [`crate::MobHandle::provenance`] reads it for a running mob. A mob
    /// from before 0.9.4 reads `Unrecorded` once its first 0.9.4 resume
    /// recorded its incarnation; `None` before that, and for an empty store.
    pub async fn creation_provenance(&self) -> Result<Option<crate::MobProvenance>, MobError> {
        self.events
            .creation_record()
            .await?
            .map(|record| record.provenance())
            .transpose()
            .map_err(Into::into)
    }

    /// Who created the mob of the persistent mob store at `path`
    /// ([`crate::MobProvenance`]), read with no running mob and without
    /// opening the store for writing: what [`Self::creation_provenance`]
    /// reads from an open store. It is [`Self::read_stored_creator`]
    /// without the check of the mob's id, for a caller that walks store
    /// files and has no id to name: one read of the record, one error type.
    ///
    /// It answers which of three things the store says
    /// ([`StoredMobCreation`]): who created its mob; that it holds no mob
    /// (a store that keeps creation records and has none, or one whose
    /// record a finished destroy finalized); or that it predates creation
    /// records (a store an earlier release wrote that this build has not
    /// opened for writing since, whose schema has no table for them), so
    /// that it may hold a mob whose creator is recorded nowhere.
    /// [`Self::read_stored_creator`] answers `None` for both of the last
    /// two.
    ///
    /// It opens the file read-only and never creates, migrates or otherwise
    /// writes it, as [`Self::read_identity_record_rows`] does, so it is
    /// safe on the store of a running mob. A missing file is
    /// [`MobStoredCreationReadError::StoreMissing`]; a file that is not a
    /// mob store this build reads (no mob schema, a schema from a newer
    /// build, an unrecognized schema) is
    /// [`MobStoredCreationReadError::ForeignSchema`].
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn read_creation_provenance(
        path: impl AsRef<Path>,
    ) -> Result<StoredMobCreation, MobStoredCreationReadError> {
        use crate::store::StoredCreationRecord;
        let record = crate::store::read_stored_creation_at(path.as_ref().to_path_buf()).await?;
        match record {
            StoredCreationRecord::Record(record) if !record.is_finalized() => {
                Ok(StoredMobCreation::Recorded(record.provenance()?))
            }
            StoredCreationRecord::Record(_) | StoredCreationRecord::NoRecord => {
                Ok(StoredMobCreation::NoMob)
            }
            StoredCreationRecord::PredatesRecords => Ok(StoredMobCreation::PredatesCreationRecords),
        }
    }

    /// The member of this store's roster whose bridge session is
    /// `session_id`, read from the stored events without building a
    /// runtime: its identity and generation. `None` when no member of the
    /// stored roster has that session.
    pub async fn stored_member_of_session(
        &self,
        session_id: &meerkat_core::SessionId,
    ) -> Result<Option<(crate::AgentIdentity, crate::Generation)>, MobError> {
        let events = self.events.replay_all().await?;
        let roster = crate::roster::Roster::project(&events);
        Ok(roster
            .find_by_bridge_session_id(session_id)
            .map(|entry| (entry.agent_identity.clone(), entry.generation)))
    }

    /// Every member of this store's roster that has a bridge session, keyed
    /// by that session: for each session, the identity and generation
    /// [`Self::stored_member_of_session`] answers for it. One read of the
    /// stored events, without building a runtime, so a caller that looks up
    /// many sessions in one store reads it once.
    pub async fn stored_members_by_session(
        &self,
    ) -> Result<
        std::collections::BTreeMap<
            meerkat_core::SessionId,
            (crate::AgentIdentity, crate::Generation),
        >,
        MobError,
    > {
        let events = self.events.replay_all().await?;
        let roster = crate::roster::Roster::project(&events);
        let mut members = std::collections::BTreeMap::new();
        for entry in roster.list_all() {
            if let Some(session_id) = entry.member_ref.bridge_session_id() {
                // The first entry naming a session answers for it, as
                // `Roster::find_by_bridge_session_id` does.
                members
                    .entry(session_id.clone())
                    .or_insert_with(|| (entry.agent_identity.clone(), entry.generation));
            }
        }
        Ok(members)
    }

    /// The roster a start of this store's mob `mob_id` would read, from the
    /// store alone and without building a runtime: one
    /// [`StoredRosterMember`] for each member the journal holds seated at
    /// its last committed event, in the order of their identities. Two
    /// reads: the stored events, projected as a running mob projects its
    /// roster, and the store-owned identity rows, whose labels a start
    /// puts on the entries of the identities whose row is their record
    /// (a label restamp owed, or an adoption from a roster spec whose seat
    /// is as the adoption found it). Both facts a start derives are
    /// derived here by the start's own functions (the roster's
    /// `stored_members`). No actor is built, no
    /// member is restored and this read writes nothing.
    ///
    /// These are cold rows: see [`StoredRosterMember`] for what they
    /// cannot hold (a member's status, whether it is materialized, the
    /// role its session was last built under). A journal read or an
    /// identity scan that fails is an error, never a shorter roster. An
    /// identity row this build does not read (a later format, an absent
    /// identity, a row with no spec) takes no part in the labels, as a
    /// start leaves it: its member keeps the journal's labels.
    ///
    /// A start first repairs the journal from the placed-spawn carriers: a
    /// committed placed member whose seat row a crash lost gets its row at
    /// the mob's next start. This read asks the start's own classification
    /// of the carriers and writes nothing: where a seat row is still owed,
    /// or the classification is one a start would stop on (that error is
    /// the start's own, in the start's words), it answers an error, never
    /// the journal's shorter roster. Only the journal's rows of this mob
    /// are read, for the roster and for that classification, as a start
    /// reads them.
    ///
    /// LIMIT: the read projects the journal and pairs its retirement rows
    /// as a start does; it does not replay the journal through the mob's
    /// machine, which is what refuses a journal. A journal a start would
    /// refuse (a successor seated before its predecessor's retired row,
    /// for one) is still answered.
    pub async fn stored_roster(
        &self,
        mob_id: &crate::MobId,
    ) -> Result<Vec<StoredRosterMember>, MobError> {
        Ok(self
            .stored_roster_with_seats(mob_id)
            .await?
            .into_iter()
            .map(|seated| seated.member)
            .collect())
    }

    /// [`Self::stored_roster`] with each member's seat record
    /// ([`StoredSeatedMember`]): the same two reads, the same rows in the
    /// same order, the same errors and the same limit. The seat is read
    /// from the projection of the journal those rows come from, which is
    /// the one a running mob's handle answers its members' seats from
    /// ([`crate::MobHandle::member_seat`]): a member reads the same seat
    /// while its mob runs and from its store. Nothing is built, restored or
    /// written.
    pub async fn stored_roster_with_seats(
        &self,
        mob_id: &crate::MobId,
    ) -> Result<Vec<StoredSeatedMember>, MobError> {
        // A start reads its own mob's rows of the journal, and so does this
        // read: another mob's rows in the same journal take no part.
        let events: Vec<_> = self
            .events
            .replay_all()
            .await?
            .into_iter()
            .filter(|event| event.mob_id == *mob_id)
            .collect();
        // A start first repairs the journal from the placed-spawn carriers.
        // A journal that still owes such a seat row holds a shorter roster
        // than the mob's: an error here, never an answer.
        #[cfg(feature = "runtime-adapter")]
        {
            let owed = crate::runtime::placed_seat_rows_a_start_would_repair(
                &self.runtime_metadata,
                mob_id,
                &events,
            )
            .await?;
            if owed > 0 {
                return Err(MobError::Internal(format!(
                    "the stored roster of mob '{mob_id}' cannot be read: its journal lacks the seat row of {owed} placed member(s), which the mob's next start writes"
                )));
            }
        }
        // The store-owned rows, page by page, as a start scans them.
        let mut rows = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .identity
                .scan_created_identities_page(
                    mob_id,
                    after.as_ref(),
                    crate::store::IDENTITY_INTENT_SCAN_PAGE_MAX,
                )
                .await?;
            rows.extend(page.observations);
            match page.next {
                None => break,
                Some(next) if after.as_ref().is_none_or(|current| &next > current) => {
                    after = Some(next);
                }
                Some(_) => {
                    return Err(MobError::Internal(format!(
                        "the created identity scan of mob '{mob_id}' returned a non-advancing cursor"
                    )));
                }
            }
        }
        let label_rows: Vec<(crate::AgentIdentity, crate::identity::SeatLabelRow<'_>)> = rows
            .iter()
            .filter_map(|(identity, observation)| {
                Some((identity.clone(), observation.seat_label_row()?))
            })
            .collect();
        Ok(crate::roster::Roster::stored_members_with_seats(
            &events,
            &label_rows,
        ))
    }

    /// Read the member binding history of the persistent mob store at
    /// `path` with no running mob: the history
    /// [`crate::MobHandle::member_binding_history`] reads for a running mob,
    /// folded the same way from the same journal and identity intent rows,
    /// read together in one read transaction.
    ///
    /// It opens the file read-only and never creates, migrates or otherwise
    /// writes it. A missing file is
    /// [`MemberBindingHistoryReadError::StoreMissing`]; a file that is not a
    /// mob store this build reads (no mob schema, a schema from a newer
    /// build, an unrecognized schema) is
    /// [`MemberBindingHistoryReadError::ForeignSchema`]. A store that holds
    /// no mob answers an empty history.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn read_member_binding_history(
        path: impl AsRef<Path>,
    ) -> Result<MemberBindingHistory, MemberBindingHistoryReadError> {
        Self::read_identified_member_binding_history(path.as_ref())
            .await
            .map(|(_, history)| history)
    }

    /// Whether this exact dormant mob has a current or unborn member session
    /// with the given id. `None` means the file did not identify the expected
    /// mob; it is not evidence that the session is free. The same read-only
    /// transaction identifies the mob and supplies its binding history.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn read_member_session_reservation(
        path: impl AsRef<Path>,
        expected_mob: &crate::MobId,
        session: &meerkat_core::SessionId,
    ) -> Result<Option<bool>, MemberBindingHistoryReadError> {
        let (mob_id, history) = Self::read_identified_member_binding_history(path.as_ref()).await?;
        Ok((mob_id.as_ref() == Some(expected_mob)).then(|| {
            history.session_unborn(session)
                || history
                    .binding_for_session(session)
                    .is_some_and(|binding| binding.is_live())
        }))
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn read_identified_member_binding_history(
        path: &Path,
    ) -> Result<(Option<crate::MobId>, MemberBindingHistory), MemberBindingHistoryReadError> {
        let mut read = crate::store::read_member_binding_store_at(path.to_path_buf()).await?;
        let mob_id = Self::member_binding_history_mob(&read.events)?;
        let intent_rows = mob_id
            .as_ref()
            .and_then(|mob_id| read.intent_rows.remove(mob_id))
            .unwrap_or_default();
        let history =
            MemberBindingHistory::from_journal(&read.events, intent_rows, mob_id.as_ref());
        Ok((mob_id, history))
    }

    /// The member binding history of this storage's mob, read with no
    /// running mob and no path, through this storage's identity member
    /// store: the fold [`Self::read_member_binding_history`] makes of a
    /// store file, and [`crate::MobHandle::member_binding_history`] of a
    /// running mob, of the same journal and identity intent rows, read
    /// together in one store read. It works over every storage that has the
    /// built-in identity member store, whatever holds it (a store file, a
    /// host store, memory).
    ///
    /// The mob is the one whose definition is current in the storage's
    /// journal, selected as the path reader selects it. A storage that holds
    /// no mob answers an empty history. A storage without the built-in
    /// identity member store (a custom store composition) is refused as the
    /// running mob's read refuses:
    /// [`MemberBindingHistoryReadError::Read`] of
    /// [`crate::store::MobStoreError::IdentityMemberAtomicPersistenceUnavailable`].
    /// It only reads, and a failed read is an error, never an empty history.
    pub async fn member_binding_history(
        &self,
    ) -> Result<MemberBindingHistory, MemberBindingHistoryReadError> {
        let identity_member = self
            .identity_member
            .as_ref()
            .ok_or(crate::store::MobStoreError::IdentityMemberAtomicPersistenceUnavailable)?;
        let events = self.events.replay_all().await?;
        let Some(mob_id) = Self::member_binding_history_mob(&events)? else {
            return Ok(MemberBindingHistory::from_journal(
                &events,
                Default::default(),
                None,
            ));
        };
        // The journal and the mob's intent rows come from one store read,
        // as the running mob's read takes them.
        let read = identity_member.read_member_binding_journal(&mob_id).await?;
        Ok(MemberBindingHistory::from_journal(
            &read.events,
            read.intent_rows,
            Some(&mob_id),
        ))
    }

    /// Count the identity-store rows of schema version 2 and later of the
    /// persistent mob store at `path`, per mob, with no running mob: the
    /// rows [`crate::MobHandle::identity_record_census`] counts for a running
    /// mob, each read by the same created identity scan and counted by the
    /// same rule ([`IdentityRecordRows`]), for every mob of the file, read
    /// together in one read transaction.
    ///
    /// It opens the file read-only and never creates, migrates or otherwise
    /// writes it, as [`Self::read_member_binding_history`] does, so it is
    /// safe on the store of a running mob. A missing file is
    /// [`IdentityRecordRowsReadError::StoreMissing`]; a file that is not a
    /// mob store this build reads (no mob schema, a schema from a newer
    /// build, an unrecognized schema) is
    /// [`IdentityRecordRowsReadError::ForeignSchema`].
    ///
    /// The answer holds each mob of the file with at least one such row; a
    /// store with none answers an empty map. A row whose mob id is not text
    /// is in no mob's census and is not counted. Every mob in the answer has
    /// no supported downgrade to a release before 0.9.9 but the downgrade
    /// cycle: those releases do not read these rows, and only the cycle's
    /// purge ([`crate::MobHandle::purge_created_identities`]) deletes them.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn read_identity_record_rows(
        path: impl AsRef<Path>,
    ) -> Result<BTreeMap<crate::MobId, IdentityRecordRows>, IdentityRecordRowsReadError> {
        crate::store::read_identity_record_rows_at(path.as_ref().to_path_buf(), |census| {
            census.rows
        })
        .await
    }

    /// Count each mob's identity rows and saved tool choices in one read
    /// transaction. The row selection, read-only guarantees and errors are
    /// the same as [`Self::read_identity_record_rows`]. An unreadable row
    /// contributes to the unreadable count, not the known choices.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn read_identity_store_row_census(
        path: impl AsRef<Path>,
    ) -> Result<BTreeMap<crate::MobId, crate::IdentityStoreRowCensus>, IdentityRecordRowsReadError>
    {
        crate::store::read_identity_record_rows_at(
            path.as_ref().to_path_buf(),
            std::convert::identity,
        )
        .await
    }

    /// The identity-store rows of schema version 2 and later of this
    /// storage's mob, counted with no running mob and no path, through this
    /// storage's identity member store, by the rule
    /// [`Self::read_identity_record_rows`] counts a store file by. It works
    /// over every storage that has the built-in identity member store (a
    /// store file, a host store, memory).
    ///
    /// The mob is the one whose definition is current in the storage's
    /// journal, selected as [`Self::member_binding_history`] selects it. A
    /// storage that holds no mob, or whose mob holds no such row, answers an
    /// empty map. Only the built-in identity member store writes these rows,
    /// so a storage without it (a custom store composition) holds none and
    /// answers an empty map, as the census counts none there. It only reads,
    /// and a failed read is an error, never an empty map.
    pub async fn identity_record_rows(
        &self,
    ) -> Result<BTreeMap<crate::MobId, IdentityRecordRows>, IdentityRecordRowsReadError> {
        let Some(identity_member) = self.identity_member.as_ref() else {
            return Ok(BTreeMap::new());
        };
        let events = self.events.replay_all().await?;
        let Some(mob_id) = Self::member_binding_history_mob(&events)? else {
            return Ok(BTreeMap::new());
        };
        let rows = IdentityRecordRows::scan(identity_member.as_ref(), &mob_id, |_, _| {}).await?;
        let mut counted = BTreeMap::new();
        if rows.created_rows > 0 {
            counted.insert(mob_id, rows);
        }
        Ok(counted)
    }

    /// The mob a member binding history folds: the one whose definition is
    /// current in the store's journal (`events`, in cursor order), if any.
    /// Both member binding history readers select it here, and so does the
    /// storage's identity row count ([`Self::identity_record_rows`]).
    fn member_binding_history_mob(
        events: &[MobEvent],
    ) -> Result<Option<crate::MobId>, crate::store::MobStoreError> {
        Ok(Self::current_definition_snapshot_for_log(events)?
            .map(|snapshot| snapshot.definition.id))
    }

    /// Read the canonical definition together with its sealed resume precondition.
    pub async fn created_definition_snapshot(
        &self,
    ) -> Result<Option<MobDefinitionSnapshot>, crate::store::MobStoreError> {
        let events = self.events.replay_all().await?;
        Self::current_definition_snapshot_for_log(&events)
    }

    /// Read the canonical definition of the persistent mob store at `path`
    /// with no running mob: the snapshot
    /// [`Self::created_definition_snapshot`] mints for an opened storage
    /// (the current definition, its epoch and the cursor of the event that
    /// set it), selected the same way from the same journal, read in one
    /// read transaction. The epoch is the `expected_revision`
    /// [`Self::update_definition`] takes.
    ///
    /// It opens the file read-only and never creates, migrates or otherwise
    /// writes the store file, as [`Self::read_member_binding_history`] does:
    /// no store is made for a missing path, a store an older release wrote
    /// is read as it is (opening it with [`Self::persistent`] migrates it),
    /// no fence is taken, and the process registers no observer for the
    /// path. The files beside the store are SQLite's: a persistent mob store
    /// is in WAL mode, which SQLite reads through its shared-memory index
    /// also on a read-only open, so reading a store whose writer closed
    /// cleanly leaves the store's `-wal` and `-shm` files beside it, the log
    /// empty, and where SQLite cannot create them (a read-only directory) it
    /// cannot read such a store. A missing
    /// file is [`MobDefinitionSnapshotReadError::StoreMissing`]; a file that
    /// is not a mob store this build reads (no mob schema, a schema from a
    /// newer build, an unrecognized schema) is
    /// [`MobDefinitionSnapshotReadError::ForeignSchema`]. A store that holds
    /// no mob answers `None`.
    ///
    /// The answer is what the journal held when it was read. An update or a
    /// resume after it can move the definition; the update's
    /// compare-and-swap refuses a revision that is no longer current.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn read_definition_snapshot(
        path: impl AsRef<Path>,
    ) -> Result<Option<MobDefinitionSnapshot>, MobDefinitionSnapshotReadError> {
        let events = crate::store::read_definition_journal_at(path.as_ref().to_path_buf()).await?;
        Ok(Self::current_definition_snapshot_for_log(&events)?)
    }

    /// Read one page of the journal of the persistent mob store at `path`
    /// with no running mob: the structural events whose cursor is greater
    /// than `after_cursor`, in cursor order, at most `limit` of them, and
    /// the journal's latest cursor, read together in one read transaction.
    /// It is the page a running mob's events view
    /// ([`crate::MobHandle::events`]) answers with its `poll` and its
    /// `latest_cursor`, read from the same journal. The page is not
    /// filtered: it holds every
    /// kind of event, and a caller that wants some kinds keeps those.
    ///
    /// It opens the file read-only and never creates, migrates or otherwise
    /// writes the store file, as [`Self::read_definition_snapshot`] does: no
    /// store is made for a missing path, a store an older release wrote is
    /// read as it is, no fence, lease or write lock is taken, and the
    /// process registers no observer for the path. What that reader says of
    /// the store's `-wal` and `-shm` files holds here too. A missing file is
    /// [`MobStoredEventsReadError::StoreMissing`]; a file that is not a mob
    /// store this build reads (no mob schema, a schema from a newer build,
    /// an unrecognized schema) is
    /// [`MobStoredEventsReadError::ForeignSchema`]. A store that holds no
    /// event answers an empty page with the latest cursor 0.
    ///
    /// The page names the mob the journal belongs to
    /// ([`MobEventsPage::mob_id`]): the mob the journal's first event names,
    /// read in the same read transaction, so a caller knows whose journal
    /// it read whatever the page holds (a page past the journal's end
    /// names it too). A journal that holds no event names none.
    ///
    /// The store may be one a mob runs on, in this process or another: the
    /// read sees the journal as it was committed when the read began, never
    /// a part of an append, and does not wait for a writer or make one
    /// wait. Events appended after it are on a later page.
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn read_stored_events(
        path: impl AsRef<Path>,
        after_cursor: u64,
        limit: usize,
    ) -> Result<MobEventsPage, MobStoredEventsReadError> {
        let (mob_id, events, latest_cursor) =
            crate::store::read_stored_events_at(path.as_ref().to_path_buf(), after_cursor, limit)
                .await?;
        let page = MobEventsPage::new(events, latest_cursor);
        Ok(match mob_id {
            Some(mob_id) => page.with_mob_id(mob_id),
            None => page,
        })
    }

    /// Replay structural events together with their authoritative definition,
    /// and the journal's host records from the same read.
    ///
    /// Runtime resume and the public pre-actuation read share this exact
    /// selection path so neither can reinterpret the event log independently.
    pub(crate) async fn replay_with_created_definition(
        &self,
    ) -> Result<
        (
            Vec<MobEvent>,
            Vec<crate::event::MobJournalRecord>,
            Option<MobDefinition>,
        ),
        crate::store::MobStoreError,
    > {
        let journal = self.events.replay_journal().await?;
        let definition = Self::current_definition_authority_for_log(&journal.events)?
            .map(|(definition, _)| definition);
        Ok((journal.events, journal.records, definition))
    }

    /// Inspect definition/spec coherence without mutating either store.
    pub async fn definition_projection_health(
        &self,
    ) -> Result<Option<MobDefinitionProjectionHealth>, crate::store::MobStoreError> {
        let events = self.events.replay_all().await?;
        let Some((definition, authority_epoch)) =
            Self::current_definition_authority_for_log(&events)?
        else {
            return Ok(None);
        };
        let health = match self.specs.get_spec(&definition.id).await? {
            None => MobDefinitionProjectionHealth::ProjectionMissing { authority_epoch },
            Some((projected, projection_revision)) if projection_revision < authority_epoch => {
                MobDefinitionProjectionHealth::ProjectionStale {
                    authority_epoch,
                    projection_revision,
                }
            }
            Some((_projected, projection_revision)) if projection_revision > authority_epoch => {
                MobDefinitionProjectionHealth::Diverged {
                    authority_epoch,
                    projection_revision,
                    kind: MobDefinitionProjectionMismatchKind::ProjectionAhead,
                }
            }
            Some((projected, projection_revision)) if projected != definition => {
                MobDefinitionProjectionHealth::Diverged {
                    authority_epoch,
                    projection_revision,
                    kind: MobDefinitionProjectionMismatchKind::DefinitionMismatch,
                }
            }
            Some((_, projection_revision)) => MobDefinitionProjectionHealth::Healthy {
                authority_epoch,
                projection_revision,
            },
        };
        Ok(Some(health))
    }

    /// Advance a durable, inactive-process mob definition by one generated-machine epoch.
    ///
    /// Call this before constructing/resuming a `MobHandle`. The event log is
    /// canonical and commits first under an atomic epoch CAS. A crash before
    /// the spec projection write is repaired on exact retry or resume; a
    /// projection that claims the same/newer epoch with different content is
    /// refused.
    pub async fn update_definition(
        &self,
        expected_revision: u64,
        definition: MobDefinition,
    ) -> Result<MobDefinitionRevision, MobError> {
        let mut diagnostics = crate::validate::validate_definition(&definition);
        diagnostics.extend(crate::spec::SpecValidator::validate(&definition));
        let (errors, warnings) = crate::validate::partition_diagnostics(diagnostics);
        if !errors.is_empty() {
            return Err(MobError::DefinitionError(errors));
        }
        for warning in warnings {
            tracing::warn!(
                code = %warning.code,
                location = ?warning.location,
                "{}",
                warning.message
            );
        }

        let _definition_update_guard = self.events.acquire_definition_update_claim().await?;
        let events = self.events.replay_all().await?;
        let Some((current_definition, current_epoch)) =
            Self::current_definition_authority_for_log(&events)?
        else {
            return Err(MobError::MobNotFound(definition.id));
        };
        if current_definition.id != definition.id {
            return Err(MobError::MobNotFound(definition.id));
        }

        let next_epoch = expected_revision.checked_add(1).ok_or_else(|| {
            MobError::Internal(format!(
                "mob '{}' definition epoch is exhausted at {expected_revision}",
                definition.id
            ))
        })?;
        let exact_replay_cursor = events.iter().rev().find_map(|event| match &event.kind {
            MobEventKind::MobDefinitionUpdated {
                epoch,
                definition: stored,
            } if *epoch == current_epoch && **stored == definition => Some(event.cursor),
            _ => None,
        });
        if current_epoch == next_epoch
            && current_definition == definition
            && exact_replay_cursor.is_some()
        {
            let projection_revision = self
                .converge_definition_projection(&definition, current_epoch)
                .await?;
            let event_cursor = exact_replay_cursor.ok_or_else(|| {
                MobError::Internal(format!(
                    "mob '{}' exact definition epoch replay has no matching event",
                    definition.id
                ))
            })?;
            return Ok(MobDefinitionRevision {
                epoch: current_epoch,
                projection_revision,
                event_cursor,
            });
        }
        if current_epoch != expected_revision {
            return Err(MobError::SpecRevisionConflict {
                mob_id: definition.id,
                expected: Some(expected_revision),
                actual: current_epoch,
            });
        }
        // A profile a created agent's row names stays: the update is
        // refused before anything of it is written.
        let held = self
            .profiles_held_by_created_identities(&current_definition, &definition)
            .await?;
        if !held.is_empty() {
            return Err(MobError::DefinitionError(held));
        }
        let projection_ahead_repair = matches!(
            self.definition_projection_health().await?,
            Some(MobDefinitionProjectionHealth::Diverged {
                authority_epoch,
                projection_revision,
                kind: MobDefinitionProjectionMismatchKind::ProjectionAhead,
            }) if authority_epoch == current_epoch
                && projection_revision == next_epoch
                && self.definition_projection_composition
                    == DefinitionProjectionComposition::AtomicSqlite
        );
        if !projection_ahead_repair {
            self.converge_definition_projection(&current_definition, current_epoch)
                .await?;
        }

        let mut authority =
            crate::runtime::recover_definition_epoch_authority(&events, &current_definition)?;
        let transition = crate::machines::mob_machine::MobMachineMutator::apply(
            &mut authority,
            crate::machines::mob_machine::MobMachineInput::AdvanceDefinitionEpoch {
                expected_epoch: current_epoch,
                next_epoch,
            },
        )
        .map_err(|error| MobError::MobMachineRejected {
            context: "advance definition epoch",
            reason: error.to_string(),
        })?;
        let event_head_cursor = events
            .iter()
            .filter(|event| event.mob_id == definition.id)
            .map(|event| event.cursor)
            .max()
            .unwrap_or(0);
        let persistence_authority = MobDefinitionEpochPersistenceAuthority::from_transition(
            definition.id.clone(),
            event_head_cursor,
            &transition,
        )?;
        let outcome = self
            .events
            .append_definition_epoch(
                NewMobEvent {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MobDefinitionUpdated {
                        epoch: next_epoch,
                        definition: Box::new(definition.clone()),
                    },
                },
                &persistence_authority,
            )
            .await?;
        let event_cursor = match outcome {
            MobDefinitionEpochAppendOutcome::Appended(event)
            | MobDefinitionEpochAppendOutcome::AlreadyCommitted(event) => event.cursor,
        };
        let projection_revision = self
            .converge_definition_projection(&definition, next_epoch)
            .await?;
        Ok(MobDefinitionRevision {
            epoch: next_epoch,
            projection_revision,
            event_cursor,
        })
    }

    /// The profiles `next` drops from `current` (a rename drops the old
    /// name) while a created agent's row names them: one diagnostic per
    /// profile, at `profiles.<name>`, naming its agents (the first
    /// [`HELD_PROFILE_AGENTS_NAMED`], the rest counted) and what an operator
    /// can do. An archived agent's row counts, since its unarchive seats it
    /// on its profile; a removed agent's row is its name's tombstone and
    /// counts for nothing. A row this build cannot read may name any
    /// profile, so while the mob has one an update that drops a profile is
    /// refused with one more diagnostic, at `profiles`, naming those agents
    /// the same way. An update that drops no profile reads no row. It reads
    /// the identity store's created rows only: nothing is built, seated,
    /// woken or written.
    async fn profiles_held_by_created_identities(
        &self,
        current: &MobDefinition,
        next: &MobDefinition,
    ) -> Result<Vec<crate::validate::Diagnostic>, MobError> {
        use crate::identity::{CreatedIdentityObservation, CreatedIdentityPresence};

        let dropped = current
            .profiles
            .keys()
            .filter(|profile| !next.profiles.contains_key(*profile))
            .collect::<std::collections::BTreeSet<_>>();
        if dropped.is_empty() {
            return Ok(Vec::new());
        }
        let mut holders = BTreeMap::<_, std::collections::BTreeSet<_>>::new();
        let mut unreadable = std::collections::BTreeSet::new();
        let mut after = None;
        loop {
            let page = self
                .identity
                .scan_created_identities_page(
                    &next.id,
                    after.as_ref(),
                    crate::store::IDENTITY_INTENT_SCAN_PAGE_MAX,
                )
                .await?;
            for (identity, observation) in &page.observations {
                match observation {
                    CreatedIdentityObservation::Created(record) => {
                        if record.presence != CreatedIdentityPresence::Removed
                            && let Some(spec) = &record.spec
                            && dropped.contains(&spec.profile)
                        {
                            holders
                                .entry(spec.profile.clone())
                                .or_default()
                                .insert(identity.to_string());
                        }
                    }
                    CreatedIdentityObservation::Unreadable { .. } => {
                        unreadable.insert(identity.to_string());
                    }
                }
            }
            match page.next {
                None => break,
                Some(cursor) if after.as_ref().is_none_or(|last| &cursor > last) => {
                    after = Some(cursor);
                }
                Some(_) => {
                    return Err(MobError::Internal(format!(
                        "the created identity scan of mob '{}' returned a non-advancing cursor",
                        next.id
                    )));
                }
            }
        }
        let mut diagnostics = holders
            .into_iter()
            .map(|(profile, agents)| crate::validate::Diagnostic {
                code: crate::validate::DiagnosticCode::ProfileHeldByIdentity,
                message: format!(
                    "the update drops profile '{profile}' while {} created agent(s) of the mob \
                     are on it: {}; keep the profile, or update or remove those agents first",
                    agents.len(),
                    first_agents_named(&agents),
                ),
                location: Some(format!("profiles.{profile}")),
                severity: crate::validate::DiagnosticSeverity::Error,
            })
            .collect::<Vec<_>>();
        if !unreadable.is_empty() {
            let profiles = dropped
                .iter()
                .map(|profile| format!("'{profile}'"))
                .collect::<Vec<_>>()
                .join(", ");
            diagnostics.push(crate::validate::Diagnostic {
                code: crate::validate::DiagnosticCode::ProfileHeldByIdentity,
                message: format!(
                    "the update drops profile(s) {profiles} while this build cannot read the \
                     row(s) of {} created agent(s) of the mob, which may be on them: {}; keep \
                     every profile, or run the update on the build that reads those rows",
                    unreadable.len(),
                    first_agents_named(&unreadable),
                ),
                location: Some("profiles".to_string()),
                severity: crate::validate::DiagnosticSeverity::Error,
            });
        }
        Ok(diagnostics)
    }

    pub(crate) async fn converge_definition_projection(
        &self,
        definition: &MobDefinition,
        authority_epoch: u64,
    ) -> Result<u64, MobError> {
        loop {
            match self.specs.get_spec(&definition.id).await? {
                None => {
                    let revision = self
                        .specs
                        .put_spec(&definition.id, definition, None)
                        .await?;
                    if revision > authority_epoch {
                        return Err(Self::definition_projection_mismatch(
                            definition.id.clone(),
                            authority_epoch,
                            revision,
                            MobDefinitionProjectionMismatchKind::ProjectionAhead,
                        ));
                    }
                }
                Some((projected, projection_revision)) if projection_revision < authority_epoch => {
                    let revision = self
                        .specs
                        .put_spec(&definition.id, definition, Some(projection_revision))
                        .await?;
                    if revision > authority_epoch {
                        return Err(Self::definition_projection_mismatch(
                            definition.id.clone(),
                            authority_epoch,
                            revision,
                            MobDefinitionProjectionMismatchKind::ProjectionAhead,
                        ));
                    }
                }
                Some((_projected, projection_revision))
                    if projection_revision > authority_epoch =>
                {
                    return Err(Self::definition_projection_mismatch(
                        definition.id.clone(),
                        authority_epoch,
                        projection_revision,
                        MobDefinitionProjectionMismatchKind::ProjectionAhead,
                    ));
                }
                Some((projected, projection_revision)) if projected != *definition => {
                    return Err(Self::definition_projection_mismatch(
                        definition.id.clone(),
                        authority_epoch,
                        projection_revision,
                        MobDefinitionProjectionMismatchKind::DefinitionMismatch,
                    ));
                }
                Some((_, projection_revision)) => return Ok(projection_revision),
            }
        }
    }

    /// Create a storage bundle backed by a single SQLite database file.
    ///
    /// Uses WAL mode — no exclusive file lock is held, so the same path
    /// can be reopened after drop within the same process.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn persistent(path: impl AsRef<Path>) -> Result<Self, crate::MobError> {
        let stores = SqliteMobStores::open(path)?;
        let identity_status_projection_order =
            crate::runtime::IdentityStatusProjectionOrder::for_backend_scope(
                stores.identity_status_projection_scope(),
            );
        let identity = stores.identity_store();
        let identity_member: Arc<dyn MobIdentityMemberStore> = Arc::new(identity.clone());
        Ok(Self {
            events: Arc::new(stores.event_store()),
            runs: authority_validating_mob_run_store(Arc::new(stores.run_store())),
            specs: Arc::new(stores.spec_store()),
            definition_projection_composition: DefinitionProjectionComposition::AtomicSqlite,
            runtime_metadata: Arc::new(stores.runtime_metadata_store()),
            identity: Arc::new(identity),
            identity_member: Some(identity_member),
            identity_status: Arc::new(stores.identity_status_store()),
            identity_status_projection_order,
            realm_profiles: Some(Arc::new(stores.realm_profile_store())),
            forked_participants: Some(Arc::new(stores.forked_participant_store())),
        })
    }

    fn current_definition_authority_for_log(
        events: &[MobEvent],
    ) -> Result<Option<(MobDefinition, u64)>, crate::store::MobStoreError> {
        let Some(mob_id) = events.iter().find_map(|event| match &event.kind {
            MobEventKind::MobCreated { .. } => Some(event.mob_id.clone()),
            _ => None,
        }) else {
            return Ok(None);
        };
        current_definition_authority(events, &mob_id)
    }

    pub(crate) fn current_definition_snapshot_for_log(
        events: &[MobEvent],
    ) -> Result<Option<MobDefinitionSnapshot>, crate::store::MobStoreError> {
        let Some((definition, epoch)) = Self::current_definition_authority_for_log(events)? else {
            return Ok(None);
        };
        let event_cursor = events
            .iter()
            .rev()
            .find_map(|event| match &event.kind {
                MobEventKind::MobDefinitionUpdated {
                    epoch: event_epoch,
                    definition: event_definition,
                } if *event_epoch == epoch && **event_definition == definition => {
                    Some(event.cursor)
                }
                MobEventKind::MobCreated {
                    definition: event_definition,
                } if epoch == 1 && **event_definition == definition => Some(event.cursor),
                _ => None,
            })
            .ok_or_else(|| {
                crate::store::MobStoreError::Internal(format!(
                    "mob '{}' definition authority has no matching event cursor",
                    definition.id
                ))
            })?;
        Ok(Some(MobDefinitionSnapshot {
            definition,
            epoch,
            event_cursor,
        }))
    }

    fn definition_projection_mismatch(
        mob_id: crate::MobId,
        authority_epoch: u64,
        projection_revision: u64,
        kind: MobDefinitionProjectionMismatchKind,
    ) -> MobError {
        MobError::MobDefinitionProjectionMismatch {
            mob_id,
            authority_epoch,
            projection_revision,
            kind,
        }
    }
}

impl std::fmt::Debug for MobStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MobStorage")
            .field("events", &"<dyn MobEventStore>")
            .field("runs", &"<dyn MobRunStore>")
            .field("specs", &"<dyn MobSpecStore>")
            .field("runtime_metadata", &"<dyn MobRuntimeMetadataStore>")
            .field("identity", &"<dyn MobIdentityStore>")
            .field(
                "identity_member",
                &self
                    .identity_member
                    .as_ref()
                    .map(|_| "<dyn MobIdentityMemberStore>"),
            )
            .field("identity_status", &"<dyn MobIdentityStatusStore>")
            .field(
                "forked_participants",
                &self
                    .forked_participants
                    .as_ref()
                    .map(|_| "<dyn ForkedParticipantStore>"),
            )
            .field(
                "realm_profiles",
                &self
                    .realm_profiles
                    .as_ref()
                    .map(|_| "<dyn RealmProfileStore>"),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{MobEventKind, NewMobEvent};
    use crate::ids::{FlowId, FrameId, LoopId, LoopInstanceId, MobId, RunId, StepId};
    use crate::run::{
        FailureLedgerEntry, FrameSnapshot, LoopIterationLedgerEntry, LoopSnapshot, MobRun,
        MobRunProvenanceAuthority, MobRunStatus, StepLedgerEntry,
    };
    use crate::store::MobStoreError;
    use chrono::Utc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct FailOnceSpecStore {
        inner: Arc<dyn MobSpecStore>,
        fail_next_put: AtomicBool,
    }

    impl FailOnceSpecStore {
        fn new(inner: Arc<dyn MobSpecStore>) -> Self {
            Self {
                inner,
                fail_next_put: AtomicBool::new(false),
            }
        }

        fn fail_next_put(&self) {
            self.fail_next_put.store(true, Ordering::Relaxed);
        }
    }

    struct RacingSpecStore {
        inner: Arc<dyn MobSpecStore>,
        replacement: Mutex<Option<MobDefinition>>,
    }

    impl RacingSpecStore {
        fn new(inner: Arc<dyn MobSpecStore>) -> Self {
            Self {
                inner,
                replacement: Mutex::new(None),
            }
        }

        fn race_next_read_with(&self, definition: MobDefinition) {
            *self.replacement.lock().unwrap() = Some(definition);
        }
    }

    #[async_trait::async_trait]
    impl MobSpecStore for RacingSpecStore {
        async fn put_spec(
            &self,
            mob_id: &MobId,
            definition: &MobDefinition,
            revision: Option<u64>,
        ) -> Result<u64, MobStoreError> {
            self.inner.put_spec(mob_id, definition, revision).await
        }

        async fn get_spec(
            &self,
            mob_id: &MobId,
        ) -> Result<Option<(MobDefinition, u64)>, MobStoreError> {
            let observed = self.inner.get_spec(mob_id).await?;
            let replacement = self.replacement.lock().unwrap().take();
            if let Some(replacement) = replacement {
                let revision = observed.as_ref().map(|(_, revision)| *revision);
                self.inner.put_spec(mob_id, &replacement, revision).await?;
            }
            Ok(observed)
        }

        async fn list_specs(&self) -> Result<Vec<MobId>, MobStoreError> {
            self.inner.list_specs().await
        }

        async fn delete_spec(
            &self,
            mob_id: &MobId,
            revision: Option<u64>,
        ) -> Result<bool, MobStoreError> {
            self.inner.delete_spec(mob_id, revision).await
        }
    }

    #[async_trait::async_trait]
    impl MobSpecStore for FailOnceSpecStore {
        async fn put_spec(
            &self,
            mob_id: &MobId,
            definition: &MobDefinition,
            revision: Option<u64>,
        ) -> Result<u64, MobStoreError> {
            if self.fail_next_put.swap(false, Ordering::Relaxed) {
                return Err(MobStoreError::WriteFailed(
                    "forced projection write failure".to_string(),
                ));
            }
            self.inner.put_spec(mob_id, definition, revision).await
        }

        async fn get_spec(
            &self,
            mob_id: &MobId,
        ) -> Result<Option<(MobDefinition, u64)>, MobStoreError> {
            self.inner.get_spec(mob_id).await
        }

        async fn list_specs(&self) -> Result<Vec<MobId>, MobStoreError> {
            self.inner.list_specs().await
        }

        async fn delete_spec(
            &self,
            mob_id: &MobId,
            revision: Option<u64>,
        ) -> Result<bool, MobStoreError> {
            self.inner.delete_spec(mob_id, revision).await
        }
    }

    fn valid_definition(id: &str) -> MobDefinition {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "profiles": {
                "worker": {
                    "model": "gpt-5.5"
                }
            }
        }))
        .unwrap()
    }

    struct ForgedRunStore {
        run: Mutex<Option<MobRun>>,
    }

    impl ForgedRunStore {
        fn new(run: Option<MobRun>) -> Self {
            Self {
                run: Mutex::new(run),
            }
        }
    }

    #[async_trait::async_trait]
    impl MobRunStore for ForgedRunStore {
        async fn create_run(&self, run: MobRun) -> Result<(), MobStoreError> {
            *self.run.lock().expect("forged run mutex") = Some(run);
            Ok(())
        }

        async fn get_run(&self, run_id: &RunId) -> Result<Option<MobRun>, MobStoreError> {
            Ok(self
                .run
                .lock()
                .expect("forged run mutex")
                .as_ref()
                .filter(|run| &run.run_id == run_id)
                .cloned())
        }

        async fn list_runs(
            &self,
            mob_id: &MobId,
            flow_id: Option<&FlowId>,
        ) -> Result<Vec<MobRun>, MobStoreError> {
            Ok(self
                .run
                .lock()
                .expect("forged run mutex")
                .as_ref()
                .filter(|run| &run.mob_id == mob_id)
                .filter(|run| flow_id.is_none_or(|flow_id| &run.flow_id == flow_id))
                .cloned()
                .into_iter()
                .collect())
        }

        async fn cas_flow_state_with_authority(
            &self,
            _run_id: &RunId,
            _expected: &crate::run::flow_run::State,
            _next: &crate::run::flow_run::State,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        async fn cas_run_snapshot_with_authority(
            &self,
            _run_id: &RunId,
            _expected_status: MobRunStatus,
            _expected_flow_state: &crate::run::flow_run::State,
            _next_status: MobRunStatus,
            _next_flow_state: &crate::run::flow_run::State,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        async fn append_step_entry_with_authority(
            &self,
            _run_id: &RunId,
            _entry: StepLedgerEntry,
            _authority: MobRunProvenanceAuthority,
        ) -> Result<(), MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        async fn append_step_entry_if_absent_with_authority(
            &self,
            _run_id: &RunId,
            _entry: StepLedgerEntry,
            _authority: MobRunProvenanceAuthority,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        async fn append_failure_entry_with_authority(
            &self,
            _run_id: &RunId,
            _entry: FailureLedgerEntry,
            _authority: MobRunProvenanceAuthority,
        ) -> Result<(), MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        async fn cas_frame_state_with_authority(
            &self,
            _run_id: &RunId,
            _frame_id: &FrameId,
            _expected: Option<&FrameSnapshot>,
            _next: FrameSnapshot,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        #[allow(clippy::too_many_arguments)]
        async fn cas_grant_node_slot_with_authority(
            &self,
            _run_id: &RunId,
            _expected_run_state: &crate::run::flow_run::State,
            _next_run_state: crate::run::flow_run::State,
            _frame_id: &FrameId,
            _expected_frame: &FrameSnapshot,
            _next_frame: FrameSnapshot,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        #[allow(clippy::too_many_arguments)]
        async fn cas_complete_step_and_record_output_with_authority(
            &self,
            _run_id: &RunId,
            _frame_id: &FrameId,
            _expected_frame: &FrameSnapshot,
            _next_frame: FrameSnapshot,
            _step_output_key: String,
            _step_output: serde_json::Value,
            _loop_context: Option<(&LoopId, u64)>,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        #[allow(clippy::too_many_arguments)]
        async fn cas_start_loop_with_authority(
            &self,
            _run_id: &RunId,
            _loop_instance_id: &LoopInstanceId,
            _expected_run_state: &crate::run::flow_run::State,
            _next_run_state: crate::run::flow_run::State,
            _frame_id: &FrameId,
            _expected_frame: &FrameSnapshot,
            _next_frame: FrameSnapshot,
            _initial_loop: LoopSnapshot,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        #[allow(clippy::too_many_arguments)]
        async fn cas_loop_request_body_frame_with_authority(
            &self,
            _run_id: &RunId,
            _loop_instance_id: &LoopInstanceId,
            _expected_loop: &LoopSnapshot,
            _next_loop: LoopSnapshot,
            _expected_run_state: &crate::run::flow_run::State,
            _next_run_state: crate::run::flow_run::State,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        #[allow(clippy::too_many_arguments)]
        async fn cas_grant_body_frame_start_with_authority(
            &self,
            _run_id: &RunId,
            _loop_instance_id: &LoopInstanceId,
            _expected_loop: &LoopSnapshot,
            _next_loop: LoopSnapshot,
            _frame_id: &FrameId,
            _initial_frame: FrameSnapshot,
            _ledger_entry: LoopIterationLedgerEntry,
            _expected_run_state: &crate::run::flow_run::State,
            _next_run_state: crate::run::flow_run::State,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        #[allow(clippy::too_many_arguments)]
        async fn cas_complete_body_frame_with_authority(
            &self,
            _run_id: &RunId,
            _loop_instance_id: &LoopInstanceId,
            _expected_loop: &LoopSnapshot,
            _next_loop: LoopSnapshot,
            _frame_id: &FrameId,
            _expected_frame: &FrameSnapshot,
            _next_frame: FrameSnapshot,
            _expected_run_state: &crate::run::flow_run::State,
            _next_run_state: crate::run::flow_run::State,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }

        #[allow(clippy::too_many_arguments)]
        async fn cas_complete_loop_with_authority(
            &self,
            _run_id: &RunId,
            _loop_instance_id: &LoopInstanceId,
            _expected_loop: &LoopSnapshot,
            _next_loop: LoopSnapshot,
            _frame_id: &FrameId,
            _expected_frame: &FrameSnapshot,
            _next_frame: FrameSnapshot,
            _expected_run_state: &crate::run::flow_run::State,
            _next_run_state: crate::run::flow_run::State,
            _authority_inputs: Vec<crate::machines::mob_machine::MobMachineInput>,
        ) -> Result<bool, MobStoreError> {
            Err(MobStoreError::Internal(
                "not implemented in forged store".into(),
            ))
        }
    }

    fn forged_status_run() -> MobRun {
        let mut run = MobRun::authority_backed_for_steps(
            RunId::new(),
            MobId::from("mob"),
            crate::FlowId::from("flow"),
            [StepId::from("step-1")],
            MobRunStatus::Pending,
            serde_json::json!({}),
        )
        .expect("authority-backed run");
        run.status = MobRunStatus::Completed;
        run
    }

    #[tokio::test]
    async fn test_in_memory_storage_creates_working_stores() {
        let storage = MobStorage::in_memory();

        // Event store works
        let event = NewMobEvent {
            mob_id: MobId::from("test"),
            timestamp: None,
            kind: MobEventKind::MobCompleted,
        };
        let stored = storage.events.append(event).await.unwrap();
        assert_eq!(stored.cursor, 1);

        let all = storage.events.replay_all().await.unwrap();
        assert_eq!(all.len(), 1);

        let mob_id = MobId::from("test");
        let identity = crate::AgentIdentity::from("member-a");
        assert!(matches!(
            storage
                .identity
                .observe_identity_intent(&mob_id, &identity)
                .await
                .unwrap(),
            crate::IdentityStoredObservation::Missing
        ));
        assert!(matches!(
            storage
                .identity
                .claim_or_renew_identity_lease(
                    &mob_id,
                    &identity,
                    "controller",
                    "incarnation-a",
                    1_000,
                )
                .await
                .unwrap(),
            crate::IdentityLeaseClaimOutcome::Acquired(_)
        ));

        let status = crate::IdentityConvergenceStatus {
            identity: identity.clone(),
            intent_revision: None,
            active_intent_revision: None,
            lease_epoch: Some(1),
            decision: Some(crate::IdentityReconcileDecision::AcquireLease),
            observed_at_ms: 1,
            detail: None,
        };
        storage
            .identity_status
            .replace_identity_convergence_status(&mob_id, &status)
            .await
            .unwrap();
        assert_eq!(
            storage
                .identity_status
                .load_identity_convergence_status(&mob_id, &identity)
                .await
                .unwrap(),
            crate::IdentityStoredObservation::Valid(status)
        );
    }

    #[tokio::test]
    async fn created_definition_reads_latest_epoch_without_mutating_storage() {
        let storage = MobStorage::in_memory();
        assert_eq!(storage.created_definition().await.unwrap(), None);

        let first = valid_definition("created-definition-test");
        storage
            .events
            .append(NewMobEvent {
                mob_id: first.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(first.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&first.id, &first, None)
            .await
            .unwrap();
        let mut latest = first.clone();
        latest.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        storage.update_definition(1, latest.clone()).await.unwrap();

        let cursor_before = storage.events.latest_cursor().await.unwrap();
        assert_eq!(storage.created_definition().await.unwrap(), Some(latest));
        assert_eq!(storage.events.latest_cursor().await.unwrap(), cursor_before);
    }

    /// The definition of each revision is read back from the log: the
    /// create's for revision 1, each update's for the revision it committed,
    /// none for revision 0 or one the mob has not reached, and the read
    /// appends nothing.
    #[tokio::test]
    async fn definition_at_revision_reads_each_revision_the_log_recorded() {
        let storage = MobStorage::in_memory();
        assert_eq!(storage.definition_at_revision(1).await.unwrap(), None);

        let first = valid_definition("definition-at-revision");
        storage
            .events
            .append(NewMobEvent {
                mob_id: first.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(first.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&first.id, &first, None)
            .await
            .unwrap();
        let mut second = first.clone();
        second.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        storage.update_definition(1, second.clone()).await.unwrap();
        let mut third = second.clone();
        third.image_generation_provider = Some(meerkat_core::Provider::Gemini);
        storage.update_definition(2, third.clone()).await.unwrap();

        let cursor_before = storage.events.latest_cursor().await.unwrap();
        assert_eq!(storage.definition_at_revision(0).await.unwrap(), None);
        assert_eq!(
            storage.definition_at_revision(1).await.unwrap(),
            Some(first)
        );
        assert_eq!(
            storage.definition_at_revision(2).await.unwrap(),
            Some(second)
        );
        assert_eq!(
            storage.definition_at_revision(3).await.unwrap(),
            Some(third.clone())
        );
        assert_eq!(storage.definition_at_revision(4).await.unwrap(), None);
        assert_eq!(storage.created_definition().await.unwrap(), Some(third));
        assert_eq!(storage.events.latest_cursor().await.unwrap(), cursor_before);
    }

    /// Who created a store's mob is read by the store's path, without
    /// opening the store for writing: no mob for a store that holds none;
    /// the provenance its creation recorded once it holds one, as the open
    /// store reads it, and the file is left as it was; no mob again once a
    /// destroy finalized the record. A store an earlier release wrote,
    /// whose schema has no table for creation records, is told apart from a
    /// store with no mob, and is left as it was. A missing file is refused
    /// typed and is not created.
    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn the_creation_of_a_store_file_is_read_by_its_path_and_writes_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing.db");
        let refused = MobStorage::read_creation_provenance(&missing).await;
        assert!(
            matches!(
                &refused,
                Err(MobStoredCreationReadError::StoreMissing { path }) if path == &missing
            ),
            "a missing store is refused typed: {refused:?}"
        );
        assert!(!missing.exists(), "the reader never creates a store");

        let database = directory.path().join("mob.db");
        let storage = MobStorage::persistent(&database).unwrap();
        assert_eq!(
            MobStorage::read_creation_provenance(&database)
                .await
                .unwrap(),
            StoredMobCreation::NoMob,
            "a store that holds no mob"
        );

        let definition = valid_definition("creation-by-path");
        storage
            .events
            .append_creation(
                NewMobEvent {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MobCreated {
                        definition: Box::new(definition.clone()),
                    },
                },
                None,
                meerkat_core::service::MobIncarnationId::mint(),
                &crate::MobProvenance::Host,
            )
            .await
            .unwrap();
        let facts = |path: &Path| {
            (
                std::fs::read(path).unwrap(),
                std::fs::metadata(path).unwrap().modified().unwrap(),
            )
        };
        let before = facts(&database);
        assert_eq!(
            MobStorage::read_creation_provenance(&database)
                .await
                .unwrap(),
            StoredMobCreation::Recorded(crate::MobProvenance::Host)
        );
        assert_eq!(facts(&database), before, "the read left the file as it was");
        assert_eq!(
            storage.creation_provenance().await.unwrap(),
            Some(crate::MobProvenance::Host),
            "the open store reads the same"
        );

        storage.events.clear().await.unwrap();
        assert_eq!(
            MobStorage::read_creation_provenance(&database)
                .await
                .unwrap(),
            StoredMobCreation::NoMob,
            "a destroyed mob's store holds no mob"
        );

        let earlier = directory.path().join("earlier.db");
        crate::store::seed_store_that_predates_creation_records_for_test(&earlier).unwrap();
        let before = facts(&earlier);
        assert_eq!(
            MobStorage::read_creation_provenance(&earlier)
                .await
                .unwrap(),
            StoredMobCreation::PredatesCreationRecords,
            "a store that predates creation records is not a store with no mob"
        );
        assert_eq!(
            facts(&earlier),
            before,
            "the read migrated nothing and left the file as it was"
        );
    }

    /// Whose a store's mob is, read by the store's path without opening the
    /// store for writing: nothing for a store that holds no mob; the mob
    /// with no owner for a mob no session owns; the binding its create
    /// recorded once it has one, as the open store reads it, and the file is
    /// left as it was; the same binding after a reset; nothing again once a
    /// destroy cleared the journal. A missing file is refused typed and is
    /// not created.
    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn the_owner_binding_of_a_store_file_is_read_by_its_path_and_writes_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing.db");
        let refused = MobStorage::read_stored_owner_bridge_binding(&missing).await;
        assert!(
            matches!(
                &refused,
                Err(MobStoredOwnerReadError::StoreMissing { path }) if path == &missing
            ),
            "a missing store is refused typed: {refused:?}"
        );
        assert!(!missing.exists(), "the reader never creates a store");

        let database = directory.path().join("mob.db");
        let storage = MobStorage::persistent(&database).unwrap();
        assert_eq!(
            MobStorage::read_stored_owner_bridge_binding(&database)
                .await
                .unwrap(),
            None,
            "a store that holds no mob"
        );

        let definition = valid_definition("owner-by-path");
        storage
            .events
            .append_creation(
                NewMobEvent {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MobCreated {
                        definition: Box::new(definition.clone()),
                    },
                },
                None,
                meerkat_core::service::MobIncarnationId::mint(),
                &crate::MobProvenance::Host,
            )
            .await
            .unwrap();
        let read = MobStorage::read_stored_owner_bridge_binding(&database)
            .await
            .unwrap()
            .expect("the store holds a mob");
        assert_eq!(
            (read.mob_id, read.owner),
            (definition.id.clone(), None),
            "a mob no session owns"
        );

        let owner = crate::runtime::OwnerBridgeSessionLifecycleAuthority {
            bridge_session_id: meerkat_core::SessionId::new(),
            destroy_on_owner_archive: true,
            implicit_delegation_mob: false,
        };
        let bound = |session: &meerkat_core::SessionId| NewMobEvent {
            mob_id: definition.id.clone(),
            timestamp: None,
            kind: MobEventKind::MobOwnerBridgeSessionBound {
                bridge_session_id: session.clone(),
                destroy_on_owner_archive: true,
                implicit_delegation_mob: false,
            },
        };
        storage
            .events
            .append(bound(&owner.bridge_session_id))
            .await
            .unwrap();
        let facts = |path: &Path| {
            (
                std::fs::read(path).unwrap(),
                std::fs::metadata(path).unwrap().modified().unwrap(),
            )
        };
        let before = facts(&database);
        let read = MobStorage::read_stored_owner_bridge_binding(&database)
            .await
            .unwrap()
            .expect("the store holds a mob");
        assert_eq!(
            (read.mob_id, read.owner),
            (definition.id.clone(), Some(owner.clone())),
            "the binding the mob was created with"
        );
        assert_eq!(facts(&database), before, "the read left the file as it was");
        assert_eq!(
            storage.owner_bridge_binding().await.unwrap(),
            Some(owner.clone()),
            "the open store reads the same"
        );

        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobReset,
            })
            .await
            .unwrap();
        assert_eq!(
            MobStorage::read_stored_owner_bridge_binding(&database)
                .await
                .unwrap()
                .and_then(|read| read.owner),
            Some(owner),
            "the binding survives a reset"
        );

        storage.events.clear().await.unwrap();
        assert_eq!(
            MobStorage::read_stored_owner_bridge_binding(&database)
                .await
                .unwrap(),
            None,
            "a destroyed mob's store holds no mob"
        );
    }

    /// The stored owner read says the keep. A store whose journal holds no
    /// record of a keep reads its mob as ending with its owner session's
    /// archive, as its binding says. Once the journal records the host's
    /// keep of the mob, the same read answers the binding's three fields
    /// with the values they had before the keep, says that the mob was
    /// kept, and reads the mob as not ending with that archive, as the open
    /// store's read answers it, which is the read a restore decides by. The
    /// read leaves the file as it was. A mob no session owns ends with no
    /// session's archive.
    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn the_stored_owner_read_says_whether_the_mob_still_ends_with_its_owners_archive() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("mob.db");
        let storage = MobStorage::persistent(&database).unwrap();
        let definition = valid_definition("owner-kept-by-path");
        storage
            .events
            .append_creation(
                NewMobEvent {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MobCreated {
                        definition: Box::new(definition.clone()),
                    },
                },
                None,
                meerkat_core::service::MobIncarnationId::mint(),
                &crate::MobProvenance::Host,
            )
            .await
            .unwrap();
        // What the read by the store's path says: the binding, whether the
        // mob was kept, and whether it still ends with its owner's archive.
        let stored = || async {
            let read = MobStorage::read_stored_owner_bridge_binding(&database)
                .await
                .unwrap()
                .expect("the store holds a mob");
            let ends_with_archive = read.destroys_at_owner_archive();
            (
                read.owner,
                read.owner_archive_cleanup_cleared,
                ends_with_archive,
            )
        };
        // The same three facts as the open store reads them.
        let opened = || async {
            let lifecycle = storage.owner_bridge_lifecycle().await.unwrap();
            lifecycle.map(|lifecycle| {
                let ends_with_archive = lifecycle.destroys_at_owner_archive();
                (
                    lifecycle.authority,
                    lifecycle.owner_archive_cleanup_cleared,
                    ends_with_archive,
                )
            })
        };
        assert_eq!(
            stored().await,
            (None, false, false),
            "a mob no session owns ends with no session's archive"
        );

        let owner = crate::runtime::OwnerBridgeSessionLifecycleAuthority {
            bridge_session_id: meerkat_core::SessionId::new(),
            destroy_on_owner_archive: true,
            implicit_delegation_mob: false,
        };
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobOwnerBridgeSessionBound {
                    bridge_session_id: owner.bridge_session_id.clone(),
                    destroy_on_owner_archive: owner.destroy_on_owner_archive,
                    implicit_delegation_mob: owner.implicit_delegation_mob,
                },
            })
            .await
            .unwrap();
        let before_the_keep = stored().await;
        println!("STORED OWNER READ | without a recorded keep: {before_the_keep:?}");
        assert_eq!(
            before_the_keep,
            (Some(owner.clone()), false, true),
            "without a recorded keep the mob ends with its owner's archive"
        );
        assert_eq!(
            opened().await,
            Some((owner.clone(), false, true)),
            "the open store reads the same"
        );

        storage
            .events
            .append_record(crate::event::NewMobJournalRecord {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: crate::event::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
            })
            .await
            .unwrap();
        let facts = |path: &Path| {
            (
                std::fs::read(path).unwrap(),
                std::fs::metadata(path).unwrap().modified().unwrap(),
            )
        };
        let before = facts(&database);
        let after_the_keep = stored().await;
        let opened_after_the_keep = opened().await;
        println!(
            "STORED OWNER READ | with a recorded keep: {after_the_keep:?} | the open store \
             reads: {opened_after_the_keep:?}"
        );
        assert_eq!(facts(&database), before, "the read left the file as it was");
        assert_eq!(
            after_the_keep.0,
            Some(owner.clone()),
            "the binding's three fields are as they were before the keep"
        );
        assert_eq!(
            opened_after_the_keep,
            Some((owner.clone(), true, false)),
            "the open store reads the kept mob as not ending with its owner's archive"
        );
        assert_eq!(
            after_the_keep,
            (Some(owner), true, false),
            "the read by the store's path says the keep, as the open store does"
        );
    }

    /// A read of the owner binding that cannot answer is an error, never a
    /// mob without an owner: a file that is no mob store is refused typed
    /// and left as it was, and a journal that holds two owner bindings that
    /// disagree, which a cold resume refuses, is refused as that history.
    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn an_owner_binding_that_cannot_be_read_is_an_error_and_never_no_owner() {
        let directory = tempfile::tempdir().unwrap();
        let foreign = directory.path().join("foreign.db");
        std::fs::write(&foreign, b"this file is not a mob store").unwrap();
        let refused = MobStorage::read_stored_owner_bridge_binding(&foreign).await;
        assert!(
            matches!(
                &refused,
                Err(MobStoredOwnerReadError::ForeignSchema { path, .. }) if path == &foreign
            ),
            "a file that is no mob store is refused typed: {refused:?}"
        );
        assert_eq!(
            std::fs::read(&foreign).unwrap(),
            b"this file is not a mob store",
            "the read left the file as it was"
        );

        let database = directory.path().join("mob.db");
        let storage = MobStorage::persistent(&database).unwrap();
        let definition = valid_definition("owner-history-refused");
        storage
            .events
            .append_creation(
                NewMobEvent {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MobCreated {
                        definition: Box::new(definition.clone()),
                    },
                },
                None,
                meerkat_core::service::MobIncarnationId::mint(),
                &crate::MobProvenance::Host,
            )
            .await
            .unwrap();
        for _ in 0..2 {
            storage
                .events
                .append(NewMobEvent {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MobOwnerBridgeSessionBound {
                        bridge_session_id: meerkat_core::SessionId::new(),
                        destroy_on_owner_archive: true,
                        implicit_delegation_mob: false,
                    },
                })
                .await
                .unwrap();
        }
        let refused = MobStorage::read_stored_owner_bridge_binding(&database).await;
        assert!(
            matches!(&refused, Err(MobStoredOwnerReadError::History(_))),
            "two bindings that disagree are refused as the history: {refused:?}"
        );
        assert!(
            storage.owner_bridge_binding().await.is_err(),
            "the open store refuses the same history"
        );
    }

    #[tokio::test]
    async fn definition_epoch_stale_cas_refuses_without_appending() {
        let storage = MobStorage::in_memory();
        let definition = valid_definition("definition-cas");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let before = storage.events.latest_cursor().await.unwrap();

        let error = storage
            .update_definition(0, definition)
            .await
            .expect_err("stale definition revision must lose");
        assert!(matches!(
            error,
            MobError::SpecRevisionConflict {
                expected: Some(0),
                actual: 1,
                ..
            }
        ));
        assert_eq!(storage.events.latest_cursor().await.unwrap(), before);
    }

    #[tokio::test]
    async fn definition_epoch_witness_rejects_a_changed_event_head() {
        let storage = MobStorage::in_memory();
        let definition = valid_definition("definition-head-race");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let events = storage.events.replay_all().await.unwrap();
        let mut authority =
            crate::runtime::recover_definition_epoch_authority(&events, &definition).unwrap();
        let transition = crate::machines::mob_machine::MobMachineMutator::apply(
            &mut authority,
            crate::machines::mob_machine::MobMachineInput::AdvanceDefinitionEpoch {
                expected_epoch: 1,
                next_epoch: 2,
            },
        )
        .unwrap();
        let witness = MobDefinitionEpochPersistenceAuthority::from_transition(
            definition.id.clone(),
            1,
            &transition,
        )
        .unwrap();
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();
        let mut updated = definition.clone();
        updated.image_generation_provider = Some(meerkat_core::Provider::OpenAI);

        let error = storage
            .events
            .append_definition_epoch(
                NewMobEvent {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MobDefinitionUpdated {
                        epoch: 2,
                        definition: Box::new(updated),
                    },
                },
                &witness,
            )
            .await
            .expect_err("intervening lifecycle event invalidates the machine witness");
        assert!(matches!(
            error,
            MobStoreError::DefinitionEpochEventHeadConflict {
                expected: 1,
                actual: 2,
                ..
            }
        ));
    }

    /// A definition epoch append over a journal whose last row is a host's
    /// record. The mob's event head is its last event, in the witness and in
    /// the store's own scan of the journal, so the record after it is no
    /// head conflict, the scan does not fail on the record's row, and the
    /// new epoch's event takes the cursor after the record. In both stores.
    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn a_definition_epoch_append_reads_past_a_host_record() {
        let directory = tempfile::tempdir().unwrap();
        let stores = [
            ("in-memory store", MobStorage::in_memory()),
            (
                "SQLite store",
                MobStorage::persistent(directory.path().join("mob.db")).unwrap(),
            ),
        ];
        for (store, storage) in stores {
            let definition = valid_definition("definition-after-a-record");
            let created = storage
                .events
                .append(NewMobEvent {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: MobEventKind::MobCreated {
                        definition: Box::new(definition.clone()),
                    },
                })
                .await
                .unwrap();
            storage
                .specs
                .put_spec(&definition.id, &definition, None)
                .await
                .unwrap();
            let record = storage
                .events
                .append_record(crate::event::NewMobJournalRecord {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: crate::event::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
                })
                .await
                .unwrap();
            assert!(record.cursor > created.cursor, "the record is the last row");

            let events = storage.events.replay_all().await.unwrap();
            let mut authority =
                crate::runtime::recover_definition_epoch_authority(&events, &definition).unwrap();
            let transition = crate::machines::mob_machine::MobMachineMutator::apply(
                &mut authority,
                crate::machines::mob_machine::MobMachineInput::AdvanceDefinitionEpoch {
                    expected_epoch: 1,
                    next_epoch: 2,
                },
            )
            .unwrap();
            // The head the witness names is the mob's last EVENT.
            let witness = MobDefinitionEpochPersistenceAuthority::from_transition(
                definition.id.clone(),
                created.cursor,
                &transition,
            )
            .unwrap();
            let mut updated = definition.clone();
            updated.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
            let outcome = storage
                .events
                .append_definition_epoch(
                    NewMobEvent {
                        mob_id: definition.id.clone(),
                        timestamp: None,
                        kind: MobEventKind::MobDefinitionUpdated {
                            epoch: 2,
                            definition: Box::new(updated),
                        },
                    },
                    &witness,
                )
                .await
                .expect("a host's record after the mob's last event is no head conflict");
            let MobDefinitionEpochAppendOutcome::Appended(appended) = outcome else {
                panic!("the epoch's event is appended: {outcome:?}");
            };
            assert_eq!(
                appended.cursor,
                record.cursor + 1,
                "the epoch's event takes the cursor after the record"
            );
            println!(
                "{store}: MobCreated at cursor {}, a host record at cursor {}; the definition \
                 epoch append with the event head {} is APPENDED at cursor {}",
                created.cursor, record.cursor, created.cursor, appended.cursor
            );
        }
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn definition_update_waits_for_verified_resume_claim() {
        let storage = MobStorage::in_memory();
        let definition = valid_definition("definition-resume-claim");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let resume_claim = storage.events.definition_resume_gate().read_owned().await;
        let mut updated = definition;
        updated.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        let update_storage = storage.clone();
        let mut update =
            tokio::spawn(async move { update_storage.update_definition(1, updated).await });

        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(25), &mut update)
                .await
                .is_err(),
            "definition update must not cross a verified resume claim"
        );
        drop(resume_claim);
        assert_eq!(update.await.unwrap().unwrap().epoch, 2);
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn sqlite_verified_resume_claim_holds_cross_process_shared_fence() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("mob.db");
        let storage = MobStorage::persistent(&database).unwrap();
        let claim = storage
            .events
            .acquire_definition_resume_claim()
            .await
            .unwrap();

        assert!(
            meerkat_sqlite::ExclusiveFence::try_acquire(&database)
                .unwrap()
                .is_none(),
            "verified resume must hold the database's cross-process shared fence"
        );
        drop(claim);
        assert!(
            meerkat_sqlite::ExclusiveFence::try_acquire(&database)
                .unwrap()
                .is_some(),
            "dropping the resume claim must release the shared fence"
        );
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn definition_epoch_survives_reset_and_advances_after_restart() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("mob.db");
        let storage = MobStorage::persistent(&database).unwrap();
        let definition = valid_definition("definition-reset");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let mut epoch_two = definition.clone();
        epoch_two.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        storage
            .update_definition(1, epoch_two.clone())
            .await
            .unwrap();
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobReset,
            })
            .await
            .unwrap();
        drop(storage);
        let storage = MobStorage::persistent(&database).unwrap();
        let mut epoch_three = epoch_two;
        epoch_three.image_generation_provider = Some(meerkat_core::Provider::Gemini);

        let committed = storage
            .update_definition(2, epoch_three.clone())
            .await
            .expect("reset preserves the durable definition epoch");
        assert_eq!(committed.epoch, 3);
        assert_eq!(
            storage.created_definition().await.unwrap(),
            Some(epoch_three)
        );
    }

    /// The path reader answers the definition a resume would take: the
    /// current revision with its epoch and event cursor, the snapshot the
    /// storage itself mints, and it leaves the database file as it is.
    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn the_definition_snapshot_reader_answers_the_current_revision_with_its_epoch() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("mob.db");
        let storage = MobStorage::persistent(&database).unwrap();
        let definition = valid_definition("definition-read");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let created = MobStorage::read_definition_snapshot(&database)
            .await
            .expect("read the created store")
            .expect("the store holds a definition");
        assert_eq!((created.definition(), created.epoch()), (&definition, 1));

        let mut epoch_two = definition.clone();
        epoch_two.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        storage
            .update_definition(1, epoch_two.clone())
            .await
            .unwrap();
        let mut epoch_three = epoch_two;
        epoch_three.image_generation_provider = Some(meerkat_core::Provider::Gemini);
        let committed = storage
            .update_definition(2, epoch_three.clone())
            .await
            .unwrap();
        drop(storage);

        let before = std::fs::read(&database).unwrap();
        let read = MobStorage::read_definition_snapshot(&database)
            .await
            .expect("read the updated store")
            .expect("the store holds a definition");
        assert_eq!(read.definition(), &epoch_three);
        assert_eq!(read.epoch(), 3);
        assert_eq!(read.event_cursor(), committed.event_cursor);
        assert_eq!(
            std::fs::read(&database).unwrap(),
            before,
            "the reader leaves the database file as it is"
        );
        let storage = MobStorage::persistent(&database).unwrap();
        assert_eq!(
            storage.created_definition_snapshot().await.unwrap(),
            Some(read),
            "it is the snapshot the storage itself mints"
        );
    }

    /// The path reader does not write the store file. A persistent mob store
    /// is in WAL mode, and SQLite reads such a database through its
    /// shared-memory index even on a read-only open: reading a store whose
    /// writer closed cleanly, one file, leaves the store's `-wal` and `-shm`
    /// files beside it, the log empty. Nothing else appears.
    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn the_definition_snapshot_reader_leaves_the_store_file_alone_and_sqlite_sidecars_beside_it()
     {
        let written = tempfile::tempdir().unwrap();
        let source = written.path().join("mob.db");
        let storage = MobStorage::persistent(&source).unwrap();
        let definition = valid_definition("definition-read-sidecars");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        drop(storage);
        // A store whose writer closed cleanly is one file: fold the log into
        // the store file and take that file alone.
        {
            let conn = rusqlite::Connection::open(&source).unwrap();
            let mode: String = conn
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .unwrap();
            assert_eq!(mode, "wal", "a persistent mob store is in WAL mode");
            let busy: i64 = conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))
                .unwrap();
            assert_eq!(busy, 0, "the log is folded into the store file");
        }
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("mob.db");
        std::fs::copy(&source, &database).unwrap();
        let before = std::fs::read(&database).unwrap();

        let read = MobStorage::read_definition_snapshot(&database)
            .await
            .expect("read the cleanly closed store")
            .expect("the store holds a definition");

        assert_eq!(read.definition(), &definition);
        assert_eq!(
            std::fs::read(&database).unwrap(),
            before,
            "the reader does not write the store file"
        );
        let mut beside: Vec<String> = std::fs::read_dir(directory.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name != "mob.db")
            .collect();
        beside.sort();
        assert_eq!(
            beside,
            ["mob.db-shm", "mob.db-wal"],
            "SQLite leaves the store's sidecars, and nothing else"
        );
        assert_eq!(
            std::fs::metadata(directory.path().join("mob.db-wal"))
                .unwrap()
                .len(),
            0,
            "nothing is written to the store's log"
        );
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn multiple_definition_updates_recover_for_next_cas() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("mob.db");
        let storage = MobStorage::persistent(&database).unwrap();
        let definition = valid_definition("definition-multiple");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let mut epoch_two = definition;
        epoch_two.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        storage
            .update_definition(1, epoch_two.clone())
            .await
            .unwrap();
        let mut epoch_three = epoch_two;
        epoch_three.image_generation_provider = Some(meerkat_core::Provider::Gemini);
        storage
            .update_definition(2, epoch_three.clone())
            .await
            .unwrap();
        drop(storage);

        let storage = MobStorage::persistent(&database).unwrap();
        let mut epoch_four = epoch_three;
        epoch_four.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        let committed = storage
            .update_definition(3, epoch_four.clone())
            .await
            .expect("all historical epochs recover before the next CAS");
        assert_eq!(committed.epoch, 4);
        assert_eq!(
            storage.created_definition().await.unwrap(),
            Some(epoch_four)
        );
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn raw_definition_epoch_event_append_is_sealed_for_memory_and_sqlite() {
        async fn assert_sealed(events: &dyn MobEventStore, definition: &MobDefinition) {
            let event = || NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobDefinitionUpdated {
                    epoch: 2,
                    definition: Box::new(definition.clone()),
                },
            };
            assert!(matches!(
                events.append(event()).await,
                Err(MobStoreError::DefinitionEpochAuthorityRequired)
            ));
            assert!(matches!(
                events.append_batch(vec![event()]).await,
                Err(MobStoreError::DefinitionEpochAuthorityRequired)
            ));
            let created = || NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            };
            events.append(created()).await.unwrap();
            assert!(matches!(
                events.append(created()).await,
                Err(MobStoreError::MobDefinitionAlreadyCreated { .. })
            ));
            assert!(matches!(
                events.append_batch(vec![created()]).await,
                Err(MobStoreError::MobDefinitionAlreadyCreated { .. })
            ));
            let other = valid_definition("definition-sealed-other");
            assert!(matches!(
                events
                    .append(NewMobEvent {
                        mob_id: other.id.clone(),
                        timestamp: None,
                        kind: MobEventKind::MobCreated {
                            definition: Box::new(other),
                        },
                    })
                    .await,
                Err(MobStoreError::MobDefinitionAlreadyCreated { .. })
            ));
        }

        let definition = valid_definition("definition-sealed");
        let memory = MobStorage::in_memory();
        assert_sealed(memory.events.as_ref(), &definition).await;

        let directory = tempfile::tempdir().unwrap();
        let sqlite = MobStorage::persistent(directory.path().join("mob.db")).unwrap();
        assert_sealed(sqlite.events.as_ref(), &definition).await;

        let mixed = vec![
            NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            },
            NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition),
                },
            },
        ];
        assert!(matches!(
            crate::store::validate_initial_mob_created_events(&[], &mixed),
            Err(MobStoreError::MobDefinitionAlreadyCreated { .. })
        ));
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn sqlite_transactional_projection_race_preserves_typed_mismatch() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("mob.db");
        let mut storage = MobStorage::persistent(&database).unwrap();
        let definition = valid_definition("definition-race");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();

        let racing_specs = Arc::new(RacingSpecStore::new(storage.specs.clone()));
        storage.specs = racing_specs.clone();
        let mut updated = definition.clone();
        updated.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        let mut unauthenticated_projection = definition.clone();
        unauthenticated_projection.image_generation_provider = Some(meerkat_core::Provider::Gemini);
        racing_specs.race_next_read_with(unauthenticated_projection);

        let error = storage
            .update_definition(1, updated)
            .await
            .expect_err("transactional projection race must fail typed");
        assert!(matches!(
            error,
            MobError::MobDefinitionProjectionMismatch {
                authority_epoch: 1,
                projection_revision: 2,
                kind: MobDefinitionProjectionMismatchKind::ProjectionAhead,
                ..
            }
        ));
        assert_eq!(
            storage.created_definition().await.unwrap(),
            Some(definition),
            "racing projection must never become event authority"
        );
    }

    #[tokio::test]
    async fn event_first_projection_failure_converges_on_exact_replay() {
        let mut storage = MobStorage::in_memory();
        let faulting_specs = Arc::new(FailOnceSpecStore::new(storage.specs.clone()));
        storage.specs = faulting_specs.clone();
        let definition = valid_definition("definition-convergence");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let mut updated = definition.clone();
        updated.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        faulting_specs.fail_next_put();

        storage
            .update_definition(1, updated.clone())
            .await
            .expect_err("projection write fails after authority append");
        assert_eq!(
            storage.created_definition().await.unwrap(),
            Some(updated.clone()),
            "the event-log authority must survive the lost projection acknowledgement"
        );
        assert!(matches!(
            storage.definition_projection_health().await.unwrap(),
            Some(MobDefinitionProjectionHealth::ProjectionStale {
                authority_epoch: 2,
                projection_revision: 1,
            })
        ));
        let cursor_after_authority = storage.events.latest_cursor().await.unwrap();

        let boot_revision = storage
            .converge_definition_projection(&updated, 2)
            .await
            .expect("boot convergence repairs the stale projection");
        assert_eq!(boot_revision, 2);
        let replay = storage
            .update_definition(1, updated.clone())
            .await
            .expect("exact replay converges projection");
        assert_eq!(replay.event_cursor, cursor_after_authority);
        assert_eq!(
            storage.events.latest_cursor().await.unwrap(),
            cursor_after_authority
        );
        assert!(matches!(
            storage.definition_projection_health().await.unwrap(),
            Some(MobDefinitionProjectionHealth::Healthy {
                authority_epoch: 2,
                projection_revision: 2,
            })
        ));
        assert_eq!(
            storage
                .events
                .prune(Utc::now() + chrono::Duration::days(1))
                .await
                .unwrap(),
            0,
            "definition authority events are permanent event-reader anchors"
        );
        assert_eq!(
            storage.created_definition().await.unwrap(),
            Some(updated),
            "event readers retain the latest definition after pruning"
        );
    }

    #[tokio::test]
    async fn projection_first_crash_state_is_typed_divergence_and_never_wins() {
        let storage = MobStorage::in_memory();
        let definition = valid_definition("definition-projection-first");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let mut projected_only = definition.clone();
        projected_only.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        storage
            .specs
            .put_spec(&definition.id, &projected_only, Some(1))
            .await
            .unwrap();

        assert!(matches!(
            storage.definition_projection_health().await.unwrap(),
            Some(MobDefinitionProjectionHealth::Diverged {
                authority_epoch: 1,
                projection_revision: 2,
                kind: MobDefinitionProjectionMismatchKind::ProjectionAhead,
            })
        ));
        let error = storage
            .update_definition(1, projected_only)
            .await
            .expect_err("unauthenticated projection cannot become authority");
        assert!(matches!(
            error,
            MobError::MobDefinitionProjectionMismatch {
                authority_epoch: 1,
                projection_revision: 2,
                kind: MobDefinitionProjectionMismatchKind::ProjectionAhead,
                ..
            }
        ));
        assert_eq!(
            storage.created_definition().await.unwrap(),
            Some(definition),
            "projection-first state must not rewrite event authority"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn assert_split_sqlite_projection_ahead_refused(projected_matches_declared: bool) {
        let directory = tempfile::tempdir().unwrap();
        let stores = SqliteMobStores::open(directory.path().join("mob.db")).unwrap();
        let sqlite_events = stores.event_store();
        let sqlite_specs = stores.spec_store();
        let definition = valid_definition("definition-split-projection");
        sqlite_events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        sqlite_specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();

        let mut declared = definition.clone();
        declared.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        let mut projected = declared.clone();
        if !projected_matches_declared {
            projected.image_generation_provider = Some(meerkat_core::Provider::Gemini);
        }
        let external_specs = Arc::new(InMemoryMobSpecStore::new());
        external_specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        external_specs
            .put_spec(&definition.id, &projected, Some(1))
            .await
            .unwrap();

        let storage = MobStorage::custom(
            Arc::new(sqlite_events),
            Arc::new(InMemoryMobRunStore::new()),
            external_specs.clone(),
            Arc::new(InMemoryMobIdentityStore::new()),
            Arc::new(InMemoryMobIdentityStatusStore::new()),
        );
        let cursor_before = storage.events.latest_cursor().await.unwrap();
        let event_count_before = storage.events.replay_all().await.unwrap().len();

        let error = storage
            .update_definition(1, declared)
            .await
            .expect_err("split store composition must never adopt projection residue");
        assert!(matches!(
            error,
            MobError::MobDefinitionProjectionMismatch {
                authority_epoch: 1,
                projection_revision: 2,
                kind: MobDefinitionProjectionMismatchKind::ProjectionAhead,
                ..
            }
        ));
        assert_eq!(storage.events.latest_cursor().await.unwrap(), cursor_before);
        assert_eq!(
            storage.events.replay_all().await.unwrap().len(),
            event_count_before
        );
        assert_eq!(
            storage.created_definition().await.unwrap(),
            Some(definition.clone())
        );
        assert_eq!(
            sqlite_specs.get_spec(&definition.id).await.unwrap(),
            Some((definition.clone(), 1))
        );
        assert_eq!(
            external_specs.get_spec(&definition.id).await.unwrap(),
            Some((projected, 2))
        );
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn split_sqlite_event_and_custom_spec_refuses_exact_projection_ahead_residue() {
        assert_split_sqlite_projection_ahead_refused(true).await;
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn split_sqlite_event_and_custom_spec_refuses_mismatched_projection_ahead_residue() {
        assert_split_sqlite_projection_ahead_refused(false).await;
    }

    #[tokio::test]
    #[cfg(not(target_arch = "wasm32"))]
    async fn sqlite_definition_epoch_transaction_rolls_back_both_crash_boundaries() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("mob.db");
        let storage = MobStorage::persistent(&database).unwrap();
        let definition = valid_definition("definition-atomic");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let mut updated = definition.clone();
        updated.image_generation_provider = Some(meerkat_core::Provider::OpenAI);
        let cursor_before = storage.events.latest_cursor().await.unwrap();

        {
            let connection = rusqlite::Connection::open(&database).unwrap();
            connection
                .execute_batch(
                    "CREATE TRIGGER fail_definition_projection
                     BEFORE UPDATE OF spec_json ON mob_specs
                     BEGIN
                       SELECT RAISE(ABORT, 'forced projection failure');
                     END;",
                )
                .unwrap();
        }
        storage
            .update_definition(1, updated.clone())
            .await
            .expect_err("projection statement failure rolls back the transaction");
        {
            let connection = rusqlite::Connection::open(&database).unwrap();
            connection
                .execute_batch("DROP TRIGGER fail_definition_projection;")
                .unwrap();
        }
        assert_eq!(storage.events.latest_cursor().await.unwrap(), cursor_before);
        assert!(matches!(
            storage.definition_projection_health().await.unwrap(),
            Some(MobDefinitionProjectionHealth::Healthy {
                authority_epoch: 1,
                projection_revision: 1,
            })
        ));

        {
            let connection = rusqlite::Connection::open(&database).unwrap();
            connection
                .execute_batch(
                    "CREATE TRIGGER fail_definition_authority
                     BEFORE INSERT ON mob_events
                     BEGIN
                       SELECT RAISE(ABORT, 'forced authority failure');
                     END;",
                )
                .unwrap();
        }
        storage
            .update_definition(1, updated.clone())
            .await
            .expect_err("authority statement failure rolls back the prior projection statement");
        {
            let connection = rusqlite::Connection::open(&database).unwrap();
            connection
                .execute_batch("DROP TRIGGER fail_definition_authority;")
                .unwrap();
        }
        assert_eq!(storage.events.latest_cursor().await.unwrap(), cursor_before);
        let (projected, revision) = storage
            .specs
            .get_spec(&definition.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(projected, definition);
        assert_eq!(revision, 1);

        let committed = storage
            .update_definition(1, updated)
            .await
            .expect("retry commits both sides");
        assert_eq!(committed.epoch, 2);
        assert_eq!(committed.projection_revision, 2);
    }

    #[tokio::test]
    async fn completed_mob_definition_update_fails_closed_without_terminal_fabrication() {
        let storage = MobStorage::in_memory();
        let definition = valid_definition("definition-completed");
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCreated {
                    definition: Box::new(definition.clone()),
                },
            })
            .await
            .unwrap();
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();
        storage
            .specs
            .put_spec(&definition.id, &definition, None)
            .await
            .unwrap();
        let before = storage.events.latest_cursor().await.unwrap();

        let error = storage
            .update_definition(1, definition)
            .await
            .expect_err("completed lifecycle must reject definition advance");
        assert!(matches!(error, MobError::MobMachineRejected { .. }));
        assert_eq!(storage.events.latest_cursor().await.unwrap(), before);
    }

    #[tokio::test]
    async fn test_in_memory_flow_stores_create_working_run_and_spec_stores() {
        let (runs, specs) = MobStorage::in_memory_flow_stores();
        let run = MobRun::authority_backed_for_steps(
            RunId::new(),
            MobId::from("mob"),
            crate::FlowId::from("flow"),
            [StepId::from("step-1")],
            MobRunStatus::Pending,
            serde_json::json!({}),
        )
        .expect("authority-backed run");
        runs.create_run(run.clone()).await.unwrap();
        assert!(runs.get_run(&run.run_id).await.unwrap().is_some());

        let definition = crate::definition::MobDefinition::from_toml(
            r#"
[mob]
id = "mob"
[profiles.worker]
model = "test"
"#,
        )
        .unwrap();
        let revision = specs
            .put_spec(&MobId::from("mob"), &definition, None)
            .await
            .unwrap();
        assert_eq!(revision, 1);
    }

    /// Wrapping is idempotent only for the crate's own validation boundary.
    /// A custom store keeps the sealed default (it cannot name the proof
    /// type to override it), so every wrapping constructor puts the boundary
    /// in front of it and a forged projection is still refused.
    #[tokio::test]
    async fn custom_run_store_is_never_taken_for_the_validation_boundary() {
        let forged = forged_status_run();
        let custom: Arc<dyn MobRunStore> = Arc::new(ForgedRunStore::new(Some(forged.clone())));
        assert!(custom.flow_authority_validation_boundary().is_none());
        let wrapped = authority_validating_mob_run_store(Arc::clone(&custom));
        assert!(
            !Arc::ptr_eq(&wrapped, &custom),
            "a custom store gets the validation boundary"
        );
        assert!(wrapped.flow_authority_validation_boundary().is_some());
        let error = wrapped
            .get_run(&forged.run_id)
            .await
            .expect_err("the boundary refuses the custom store's forged run");
        assert!(
            error.to_string().contains("not authorized by MobMachine"),
            "unexpected custom read error: {error}"
        );
    }

    #[tokio::test]
    async fn custom_run_store_rejects_forged_lifecycle_projection() {
        let forged = forged_status_run();
        let storage = MobStorage::custom(
            Arc::new(InMemoryMobEventStore::new()),
            Arc::new(ForgedRunStore::new(Some(forged.clone()))),
            Arc::new(InMemoryMobSpecStore::new()),
            Arc::new(InMemoryMobIdentityStore::new()),
            Arc::new(InMemoryMobIdentityStatusStore::new()),
        );

        let read_error = storage
            .runs
            .get_run(&forged.run_id)
            .await
            .expect_err("custom store read must reject forged run projection");
        assert!(
            read_error
                .to_string()
                .contains("not authorized by MobMachine"),
            "unexpected custom read error: {read_error}"
        );

        let list_error = storage
            .runs
            .list_runs(&forged.mob_id, None)
            .await
            .expect_err("custom store list must reject forged run projection");
        assert!(
            list_error
                .to_string()
                .contains("not authorized by MobMachine"),
            "unexpected custom list error: {list_error}"
        );

        let write_error = storage
            .runs
            .create_run(forged)
            .await
            .expect_err("custom store create must reject forged run projection");
        assert!(
            write_error
                .to_string()
                .contains("not authorized by MobMachine"),
            "unexpected custom create error: {write_error}"
        );
    }

    #[tokio::test]
    async fn test_persistent_storage_uses_shared_database_for_all_stores() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("mob.db");
        let storage = MobStorage::persistent(&db_path).unwrap();

        let event = NewMobEvent {
            mob_id: MobId::from("mob"),
            timestamp: None,
            kind: MobEventKind::MobCompleted,
        };
        storage.events.append(event).await.unwrap();

        let run = MobRun::authority_backed_for_steps(
            RunId::new(),
            MobId::from("mob"),
            crate::FlowId::from("flow"),
            [StepId::from("step-1")],
            MobRunStatus::Pending,
            serde_json::json!({}),
        )
        .expect("authority-backed run");
        storage.runs.create_run(run.clone()).await.unwrap();
        assert!(storage.runs.get_run(&run.run_id).await.unwrap().is_some());

        let definition = crate::definition::MobDefinition::from_toml(
            r#"
[mob]
id = "mob"
[profiles.worker]
model = "test"
"#,
        )
        .unwrap();
        let revision = storage
            .specs
            .put_spec(&MobId::from("mob"), &definition, None)
            .await
            .unwrap();
        assert_eq!(revision, 1);

        let identity = crate::AgentIdentity::from("persistent-member");
        let lease = storage
            .identity
            .claim_or_renew_identity_lease(
                &MobId::from("mob"),
                &identity,
                "controller",
                "incarnation-a",
                30_000,
            )
            .await
            .unwrap();
        let expected_epoch = match lease {
            crate::IdentityLeaseClaimOutcome::Acquired(claim) => claim.epoch,
            other => panic!("expected initial persistent lease, got {other:?}"),
        };
        drop(storage);

        let reopened = MobStorage::persistent(&db_path).unwrap();
        assert!(matches!(
            reopened
                .identity
                .observe_identity_lease(&MobId::from("mob"), &identity)
                .await
                .unwrap(),
            crate::IdentityStoredObservation::Valid(crate::IdentityLeaseRecord {
                epoch_highwater,
                ..
            }) if epoch_highwater == expected_epoch
        ));
    }

    /// The phase a store records for its mob is read from its event log
    /// alone: none for a store that holds no mob, running once the mob is
    /// created, stopped after a completed stop, running again after the
    /// resume that ends the stop, completed after a completion. A read
    /// appends nothing.
    #[tokio::test]
    async fn recorded_phase_reads_the_phase_the_log_records_without_mutating_storage() {
        let storage = MobStorage::in_memory();
        assert_eq!(storage.recorded_phase().await.unwrap(), None);

        let definition = valid_definition("recorded-phase-test");
        let record = |kind: MobEventKind| NewMobEvent {
            mob_id: definition.id.clone(),
            timestamp: None,
            kind,
        };
        storage
            .events
            .append(record(MobEventKind::MobCreated {
                definition: Box::new(definition.clone()),
            }))
            .await
            .unwrap();
        assert_eq!(
            storage.recorded_phase().await.unwrap(),
            Some(crate::MobState::Running),
            "a mob that was created and never stopped"
        );

        storage
            .events
            .append(record(MobEventKind::MobStopped))
            .await
            .unwrap();
        let cursor_before = storage.events.latest_cursor().await.unwrap();
        assert_eq!(
            storage.recorded_phase().await.unwrap(),
            Some(crate::MobState::Stopped),
            "a completed stop"
        );
        assert_eq!(
            storage.events.latest_cursor().await.unwrap(),
            cursor_before,
            "the read appended nothing"
        );

        storage
            .events
            .append(record(
                MobEventKind::PlacedCompletionLifecycleQuiesceEnded {
                    intent: crate::machines::mob_machine::PlacedCompletionLifecycleIntentKind::Stop,
                },
            ))
            .await
            .unwrap();
        assert_eq!(
            storage.recorded_phase().await.unwrap(),
            Some(crate::MobState::Running),
            "the resume that ends the stop"
        );

        storage
            .events
            .append(record(MobEventKind::MobCompleted))
            .await
            .unwrap();
        assert_eq!(
            storage.recorded_phase().await.unwrap(),
            Some(crate::MobState::Completed)
        );
    }
}
