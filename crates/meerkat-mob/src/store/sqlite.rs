//! SQLite-backed store implementations.
//!
//! SQLite uses WAL mode with no exclusive file lock,
//! allowing the same database to be reopened after drop within the same process.

use super::forked_participant::{
    ForkedParticipantRecord, ForkedParticipantStore, forked_participant_exact_reference,
};
use super::private::{
    self, MobDefinitionEpochAppendOutcome, MobDefinitionEpochPersistenceAuthority,
    MobDefinitionResumeClaim, MobDefinitionUpdateClaim,
};
use super::realm_profile::{RealmProfileStore, StoredRealmProfile};
use super::temporary_council::{TemporaryCouncilRecord, TemporaryCouncilStore};
use super::{
    BeginPlacedSpawnResult, CommitPlacedSpawnResult, DeletePlacedSpawnResult,
    ExternalBindingOverlayRecord, IdentityMemberEventCommitOutcome,
    IdentityMemberTargetObservation, IdentityMemberTargetState, IdentityWiringEventCommitOutcome,
    IdentityWiringTargetObservation, IdentityWiringTargetState, MobEventStore,
    MobExternalDeliveryAbandonOutcome, MobExternalDeliveryBeginOutcome,
    MobExternalDeliveryClaimOutcome, MobExternalDeliveryCompleteOutcome,
    MobExternalDeliveryFencedResolutionCommit, MobExternalDeliveryIntent, MobExternalDeliveryPhase,
    MobExternalDeliveryRealizationCommit, MobExternalDeliveryRealizerCompletionCommit,
    MobExternalDeliveryRecord, MobExternalDeliveryRepairOutcome, MobExternalDeliveryRepairState,
    MobExternalDeliveryTerminal, MobForkedParticipantMemberAssociation,
    MobHostAuthorityDeletionAuthority, MobHostAuthorityPersistenceAuthority,
    MobHostAuthorityRecord, MobIdentityMemberStore, MobIdentityStatusStore, MobIdentityStore,
    MobIdentityStoreClock, MobMemberEventCursorRecord, MobMemberLiveCleanupRecord,
    MobMemberOperatorPruneAuthority, MobMemberOperatorRequestBegin, MobMemberOperatorRequestKey,
    MobMemberOperatorRequestRecord, MobOperatorGrantDeletionAuthority,
    MobOperatorGrantPersistenceAuthority, MobOperatorGrantRecord,
    MobPlacedSpawnBindingPromotionAuthority, MobPlacedSpawnCarrierRecord,
    MobPlacedSpawnCleanupAuthority, MobPlacedSpawnCommitPersistenceAuthority,
    MobPlacedSpawnPendingPersistenceAuthority, MobRunStore, MobRuntimeMetadataStore, MobSpecStore,
    MobStoreError, PlacedSpawnCarrierPhase, PromotePlacedSpawnBindingResult,
    SupervisorAuthorityDeletionAuthority, SupervisorAuthorityPersistenceAuthority,
    SupervisorAuthorityRecord, SystemMobIdentityStoreClock, current_definition_authority,
    external_delivery_repair_now_ms, identity_member_target_state,
    identity_structural_projection_is_anchor, identity_wiring_target_state,
    next_external_delivery_repair_state, step_failed_event_identity, terminal_event_identity,
    validate_external_delivery_record, validate_external_delivery_terminal,
    validate_identity_member_commit_authority, validate_identity_wiring_commit_authority,
    validate_initial_mob_created_events, validate_mob_event_write_authority,
};
use super::{
    MobCreationOrigin, MobCreationRecord, creation_finalized_at_ms, encode_mob_provenance,
    refuse_raw_creation_over_record, validate_creation_event, validate_creation_owner_binding,
};
#[cfg(feature = "runtime-adapter")]
use super::{
    identity_runtime_fence_error, validate_identity_runtime_target_binding,
    validate_identity_runtime_write_authority,
};
use crate::MobProvenance;
use crate::definition::MobDefinition;
use crate::error::IncarnationInconsistency;
use crate::error::MobError;
use crate::event::{
    MobEvent, MobEventKind, MobJournal, MobJournalRecord, NewMobEvent, NewMobJournalRecord,
    StoredJournalRow, decode_stored_journal_row, encode_stored_mob_event,
    encode_stored_mob_journal_record,
};
use crate::forked_participant::{
    ForkedParticipantCapabilityId, ForkedParticipantRef, ForkedParticipantRequestId,
};
#[cfg(feature = "runtime-adapter")]
use crate::identity::DesiredSessionTarget;
use crate::identity::{
    AdoptMemberIdentityDeclaration, ApplyMemberToolDeclaration, IDENTITY_INTENT_SCHEMA_VERSION,
    IDENTITY_LEASE_MAX_TTL_MS, IDENTITY_LEASE_SCHEMA_VERSION,
    IDENTITY_OPERATION_RECEIPT_SCHEMA_VERSION, IdentityActuationPermit, IdentityActuatorTarget,
    IdentityAdoptionOutcome, IdentityAdoptionReceipt, IdentityConvergenceResolutionOutcome,
    IdentityConvergenceResolutionReceipt, IdentityConvergenceStatus, IdentityIntent,
    IdentityIntentError, IdentityIntentMutationReceipt, IdentityIntentRecord, IdentityLeaseClaim,
    IdentityLeaseClaimOutcome, IdentityLeaseRecord, IdentityOperationKind,
    IdentityOperationReceipt, IdentityOperationReceiptInsertOutcome,
    IdentityOperationReceiptPayload, IdentityOperationSlot, IdentityOperationSubject,
    IdentityRetirementPlan, IdentityStoredObservation, IdentityTargetObservationVersion,
    MemberToolCommitOutcome, ResolveIdentityConvergenceBlock,
    prepare_identity_convergence_resolution, prepare_member_tool_intent_mutation,
};
use crate::ids::{
    AgentIdentity, FlowId, FrameId, Generation, LoopId, LoopInstanceId, MobId, RunId, StepId,
};
use crate::machines::mob_machine as mob_dsl;
use crate::profile::Profile;
use crate::run::flow_run;
use crate::run::{
    FailureLedgerEntry, FrameSnapshot, LoopIterationLedgerEntry, LoopSnapshot, MobRun,
    MobRunProvenanceAuthority, MobRunRemoteTurnIntent, MobRunRemoteTurnReceipt, MobRunStatus,
    StepLedgerEntry, mob_machine_run_status_is_terminal,
};
use crate::temporary_council::TemporaryCouncilId;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use meerkat_core::SessionId;
use meerkat_core::service::MobIncarnationId;
use meerkat_sqlite::watch::{
    SqliteChangeWatch, SqliteWatchControl, SqliteWatchJoin, SqliteWatchRegistration,
    SqliteWatchStopHandle, SqliteWatchTick,
};
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::broadcast;

const EVENT_SUBSCRIPTION_CHANNEL_CAPACITY: usize = 4096;
const EVENT_WATCH_CATCH_UP_LIMIT: usize = 1024;
const EVENT_WATCH_SAFETY_SWEEP_MS: u64 = 5_000;
const IDENTITY_STORE_INSTANCE_KEY: &str = "store_instance_id";
const IDENTITY_RECEIPT_SLOT_KEY_VERSION: i64 = 1;

const CREATE_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS mob_events (
    cursor INTEGER PRIMARY KEY,
    mob_id TEXT,
    event_json BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_event_meta (
    key TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_external_deliveries (
    mob_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, idempotency_key)
);
CREATE TABLE IF NOT EXISTS mob_runs (
    run_id TEXT PRIMARY KEY,
    run_json BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_run_remote_turn_intents (
    run_id TEXT NOT NULL,
    dispatch_sequence BLOB NOT NULL,
    intent_json BLOB NOT NULL,
    PRIMARY KEY (run_id, dispatch_sequence)
);
CREATE TABLE IF NOT EXISTS mob_run_remote_turn_receipts (
    run_id TEXT NOT NULL,
    dispatch_sequence BLOB NOT NULL,
    receipt_json BLOB NOT NULL,
    PRIMARY KEY (run_id, dispatch_sequence)
);
CREATE TABLE IF NOT EXISTS mob_specs (
    mob_id TEXT PRIMARY KEY,
    spec_json BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_runtime_supervisors (
    mob_id TEXT PRIMARY KEY,
    record_json BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_runtime_host_authorities (
    mob_id TEXT NOT NULL,
    host_id TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, host_id)
);
CREATE TABLE IF NOT EXISTS mob_runtime_host_binding_generation_highwaters (
    mob_id TEXT NOT NULL,
    host_id TEXT NOT NULL,
    binding_generation BLOB NOT NULL,
    PRIMARY KEY (mob_id, host_id)
);
CREATE TABLE IF NOT EXISTS mob_runtime_member_operator_requests (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    generation BLOB NOT NULL,
    fence_token BLOB NOT NULL,
    host_id TEXT NOT NULL,
    binding_generation BLOB NOT NULL,
    member_session_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity, generation, fence_token, host_id, binding_generation, member_session_id, request_id)
);
CREATE TABLE IF NOT EXISTS mob_runtime_placed_spawns (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE TABLE IF NOT EXISTS mob_runtime_operator_grants (
    mob_id TEXT NOT NULL,
    principal TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, principal)
);
CREATE TABLE IF NOT EXISTS mob_runtime_member_event_cursors (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE TABLE IF NOT EXISTS mob_runtime_member_live_cleanups (
    mob_id TEXT NOT NULL,
    cleanup_id TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, cleanup_id)
);
CREATE TABLE IF NOT EXISTS mob_runtime_binding_overlays (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    generation INTEGER NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity, generation)
);
CREATE TABLE IF NOT EXISTS mob_identity_store_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_identity_intents (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    declaration_scope TEXT,
    session_id TEXT,
    lineage_id TEXT,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE UNIQUE INDEX IF NOT EXISTS mob_identity_intents_session
    ON mob_identity_intents (session_id)
    WHERE session_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS mob_identity_intents_lineage
    ON mob_identity_intents (lineage_id)
    WHERE lineage_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS mob_identity_leases (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    epoch_highwater BLOB NOT NULL,
    active_holder_id TEXT,
    active_incarnation_id TEXT,
    active_epoch BLOB,
    active_renewed_at_ms BLOB,
    active_expires_at_ms BLOB,
    authority_digest TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE TABLE IF NOT EXISTS mob_identity_operation_receipts (
    mob_id TEXT NOT NULL,
    subject_kind TEXT NOT NULL,
    subject_id TEXT NOT NULL,
    slot_kind TEXT NOT NULL,
    slot_key_version INTEGER NOT NULL,
    slot_digest TEXT NOT NULL,
    subject_json BLOB NOT NULL,
    slot_json BLOB NOT NULL,
    subject_identity TEXT,
    effect_kind TEXT NOT NULL,
    receipt_json BLOB NOT NULL,
    PRIMARY KEY (
        mob_id, subject_kind, subject_id, slot_kind,
        slot_key_version, slot_digest
    )
);
CREATE INDEX IF NOT EXISTS mob_identity_receipts_identity
    ON mob_identity_operation_receipts (mob_id, subject_identity);
CREATE TABLE IF NOT EXISTS mob_identity_intent_mutation_receipts (
    mob_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    receipt_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, request_id)
);
CREATE TABLE IF NOT EXISTS mob_identity_convergence_resolution_receipts (
    mob_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    receipt_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, request_id)
);
CREATE TABLE IF NOT EXISTS mob_identity_adoption_receipts (
    mob_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    request_digest TEXT NOT NULL,
    receipt_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, request_id)
);
CREATE TABLE IF NOT EXISTS mob_identity_statuses (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    status_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE TABLE IF NOT EXISTS realm_profiles (
    name TEXT PRIMARY KEY,
    profile_json BLOB NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_forked_participants (
    capability_id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL UNIQUE,
    record_json BLOB NOT NULL,
    revision INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE UNIQUE INDEX mob_forked_participants_fork_session
    ON mob_forked_participants (json_extract(record_json, '$.planned_child_session_id'));
CREATE TABLE IF NOT EXISTS mob_forked_participant_member_associations (
    mob_id TEXT NOT NULL,
    association_key TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, association_key)
);
CREATE TABLE IF NOT EXISTS mob_temporary_councils (
    council_id TEXT PRIMARY KEY,
    temporary_mob_id TEXT NOT NULL UNIQUE,
    record_json BLOB NOT NULL,
    revision INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_runtime_callback_claim_verifiers (
    mob_id TEXT PRIMARY KEY,
    verifier BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_runtime_incarnations (
    mob_id TEXT PRIMARY KEY,
    incarnation TEXT NOT NULL,
    origin TEXT NOT NULL CHECK (origin IN ('created', 'migrated')),
    provenance TEXT NOT NULL,
    finalized_at_ms INTEGER
)";

// Literal released 0.8.10 base DDL. This is intentionally independent of
// `CREATE_SCHEMA_SQL`: the current initializer has the direct v4 shape, while
// a ledger-v3 predecessor must be proven against the exact released catalog
// before the one supported v3 -> v4 transition runs.
const RELEASED_0_8_10_CREATE_SCHEMA_SQL: &str = r"
CREATE TABLE IF NOT EXISTS mob_events (
    cursor INTEGER PRIMARY KEY,
    mob_id TEXT,
    event_json BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_event_meta (
    key TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_runs (
    run_id TEXT PRIMARY KEY,
    run_json BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_run_remote_turn_intents (
    run_id TEXT NOT NULL,
    dispatch_sequence BLOB NOT NULL,
    intent_json BLOB NOT NULL,
    PRIMARY KEY (run_id, dispatch_sequence)
);
CREATE TABLE IF NOT EXISTS mob_run_remote_turn_receipts (
    run_id TEXT NOT NULL,
    dispatch_sequence BLOB NOT NULL,
    receipt_json BLOB NOT NULL,
    PRIMARY KEY (run_id, dispatch_sequence)
);
CREATE TABLE IF NOT EXISTS mob_specs (
    mob_id TEXT PRIMARY KEY,
    spec_json BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_runtime_supervisors (
    mob_id TEXT PRIMARY KEY,
    record_json BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_runtime_host_authorities (
    mob_id TEXT NOT NULL,
    host_id TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, host_id)
);
CREATE TABLE IF NOT EXISTS mob_runtime_host_binding_generation_highwaters (
    mob_id TEXT NOT NULL,
    host_id TEXT NOT NULL,
    binding_generation BLOB NOT NULL,
    PRIMARY KEY (mob_id, host_id)
);
CREATE TABLE IF NOT EXISTS mob_runtime_member_operator_requests (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    generation BLOB NOT NULL,
    fence_token BLOB NOT NULL,
    host_id TEXT NOT NULL,
    binding_generation BLOB NOT NULL,
    member_session_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity, generation, fence_token, host_id, binding_generation, member_session_id, request_id)
);
CREATE TABLE IF NOT EXISTS mob_runtime_placed_spawns (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE TABLE IF NOT EXISTS mob_runtime_operator_grants (
    mob_id TEXT NOT NULL,
    principal TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, principal)
);
CREATE TABLE IF NOT EXISTS mob_runtime_member_event_cursors (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE TABLE IF NOT EXISTS mob_runtime_member_live_cleanups (
    mob_id TEXT NOT NULL,
    cleanup_id TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, cleanup_id)
);
CREATE TABLE IF NOT EXISTS mob_runtime_binding_overlays (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    generation INTEGER NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity, generation)
);
CREATE TABLE IF NOT EXISTS mob_identity_declaration_scopes (
    mob_id TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    head_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, scope_id)
);
CREATE TABLE IF NOT EXISTS mob_identity_store_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS mob_identity_intents (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    declaration_scope TEXT,
    session_id TEXT,
    lineage_id TEXT,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE UNIQUE INDEX IF NOT EXISTS mob_identity_intents_session
    ON mob_identity_intents (session_id)
    WHERE session_id IS NOT NULL;
CREATE UNIQUE INDEX IF NOT EXISTS mob_identity_intents_lineage
    ON mob_identity_intents (lineage_id)
    WHERE lineage_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS mob_identity_intents_scope
    ON mob_identity_intents (mob_id, declaration_scope);
CREATE TABLE IF NOT EXISTS mob_identity_leases (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    epoch_highwater BLOB NOT NULL,
    active_holder_id TEXT,
    active_incarnation_id TEXT,
    active_epoch BLOB,
    active_renewed_at_ms BLOB,
    active_expires_at_ms BLOB,
    authority_digest TEXT NOT NULL,
    record_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE TABLE IF NOT EXISTS mob_identity_operation_receipts (
    mob_id TEXT NOT NULL,
    subject_kind TEXT NOT NULL,
    subject_id TEXT NOT NULL,
    slot_kind TEXT NOT NULL,
    slot_key_version INTEGER NOT NULL,
    slot_digest TEXT NOT NULL,
    subject_json BLOB NOT NULL,
    slot_json BLOB NOT NULL,
    subject_scope_id TEXT,
    subject_identity TEXT,
    effect_kind TEXT NOT NULL,
    receipt_json BLOB NOT NULL,
    PRIMARY KEY (
        mob_id, subject_kind, subject_id, slot_kind,
        slot_key_version, slot_digest
    )
);
CREATE INDEX IF NOT EXISTS mob_identity_receipts_scope
    ON mob_identity_operation_receipts (mob_id, subject_scope_id);
CREATE INDEX IF NOT EXISTS mob_identity_receipts_identity
    ON mob_identity_operation_receipts (mob_id, subject_identity);
CREATE TABLE IF NOT EXISTS mob_identity_statuses (
    mob_id TEXT NOT NULL,
    agent_identity TEXT NOT NULL,
    status_json BLOB NOT NULL,
    PRIMARY KEY (mob_id, agent_identity)
);
CREATE TABLE IF NOT EXISTS realm_profiles (
    name TEXT PRIMARY KEY,
    profile_json BLOB NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
)";

fn se(error: impl std::fmt::Display) -> MobStoreError {
    MobStoreError::Internal(error.to_string())
}

/// Whether a failure of the shared SQLite mechanics passes by itself, read
/// from its type and the engine's typed result code, never from its text:
/// the engine answered that the database is busy or locked (also as the
/// cause of a WAL conversion that stayed contended, or of a migration that
/// could not run), or the maintenance fence refused the operation while
/// another holder has it. Nothing is known to be wrong with what is stored,
/// and the same operation may pass once the other party is done.
fn passes_by_itself(error: &meerkat_sqlite::SqliteStoreError) -> bool {
    use meerkat_sqlite::SqliteStoreError as Sqlite;
    match error {
        Sqlite::MaintenanceFenceHeld { .. } => true,
        Sqlite::Sqlite(source)
        | Sqlite::WalConversionContended { source, .. }
        | Sqlite::MigrationFailed { source, .. } => meerkat_sqlite::is_busy_or_locked(source),
        _ => false,
    }
}

/// The store's answer when one of its doors could not open the database:
/// [`MobStoreError::Unavailable`] for a failure that passes by itself
/// ([`passes_by_itself`]), and for every other failure the answer it has
/// always had. The doors: [`open_connection`], [`open_existing_connection`],
/// [`open_existing_read_connection`], [`read_mob_store_file`], the identity
/// store's read and write doors, and the fence claims of a definition
/// update and of a verified resume.
fn door_error(error: meerkat_sqlite::SqliteStoreError) -> MobStoreError {
    if passes_by_itself(&error) {
        MobStoreError::Unavailable(error.to_string())
    } else {
        se(error)
    }
}

/// The store's answer for an engine failure of a statement a door runs, or
/// of a read through the read-only door: [`MobStoreError::Unavailable`]
/// when the engine's result code says the database is busy or locked, and
/// for every other failure the answer it has always had. The statements of
/// an operation that writes keep [`se`]: a write that fails after its open
/// answers as before.
fn engine_error(error: rusqlite::Error) -> MobStoreError {
    if meerkat_sqlite::is_busy_or_locked(&error) {
        MobStoreError::Unavailable(error.to_string())
    } else {
        se(error)
    }
}

/// The options a door of the store at `path` opens with: `options` as
/// given, except for the busy wait when the caller of the store's work
/// chose one ([`with_busy_wait`]): that wait then takes the place of the
/// profile's own. A door opened for any other caller gets `options`
/// unchanged. In this crate's own test builds, and nowhere else, a row may
/// have shortened the busy wait for the database at `path`
/// ([`door_busy_wait`]); that wait then comes first.
fn door_options(path: &Path, options: meerkat_sqlite::OpenOptions) -> meerkat_sqlite::OpenOptions {
    let options = match caller_busy_wait::in_force() {
        Some(wait) => meerkat_sqlite::OpenOptions {
            busy_timeout: options.busy_timeout.or(Some(wait)),
            ..options
        },
        None => options,
    };
    #[cfg(test)]
    let options = meerkat_sqlite::OpenOptions {
        busy_timeout: door_busy_wait::of(path).or(options.busy_timeout),
        ..options
    };
    #[cfg(not(test))]
    let _ = path;
    options
}

/// How long a fence claim of the store (a definition update, a verified
/// resume) waits for the maintenance fence before it answers.
const FENCE_CLAIM_WAIT: Duration = Duration::from_secs(30);

/// The wait of a fence claim of the store at `path`: [`FENCE_CLAIM_WAIT`].
/// In this crate's own test builds, and nowhere else, a row may have
/// shortened the waits of the database at `path` ([`door_busy_wait`]); the
/// claim then waits that long.
fn fence_claim_wait(path: &Path) -> Duration {
    #[cfg(test)]
    if let Some(wait) = door_busy_wait::of(path) {
        return wait;
    }
    #[cfg(not(test))]
    let _ = path;
    FENCE_CLAIM_WAIT
}

/// Test seam: the busy wait the store's doors hand the engine for one
/// database, in place of the profile's own (a minute). A row that holds its
/// own database locked reads the doors' answers without waiting the minute
/// out. Keyed by the database's path: a row shortens the wait of its own
/// store only, on whatever thread the store's work runs.
#[cfg(test)]
mod door_busy_wait {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, OnceLock};
    use std::time::Duration;

    fn waits() -> MutexGuard<'static, HashMap<PathBuf, Duration>> {
        static WAITS: OnceLock<Mutex<HashMap<PathBuf, Duration>>> = OnceLock::new();
        WAITS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn key(path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    /// The wait set for the database at `path`, if any.
    pub(super) fn of(path: &Path) -> Option<Duration> {
        waits().get(&key(path)).copied()
    }

    /// While this lives, the doors of its database wait as it was told.
    pub(super) struct Shortened(PathBuf);

    pub(super) fn shorten(path: &Path, wait: Duration) -> Shortened {
        let key = key(path);
        waits().insert(key.clone(), wait);
        Shortened(key)
    }

    impl Drop for Shortened {
        fn drop(&mut self) {
            waits().remove(&self.0);
        }
    }
}

/// Run `work` with a busy wait of the caller's choosing for the bundled
/// SQLite mob store.
///
/// While `work` runs, every door the store opens for the store work that
/// `work` itself awaits hands the engine `wait` as its busy wait, in place
/// of the connection profile's own (a minute): the open of a store's
/// bundle ([`SqliteMobStores::open`], `MobStorage::persistent`), the
/// operations of its stores, and the reads of a store file that need no
/// store. A database that is busy or locked then answers the typed
/// [`MobStoreError::Unavailable`] after at most `wait` at each door.
///
/// Nothing else changes, and nothing changes for any other caller: a door
/// opened for work that `work` does not await (another task's, the store's
/// own change watch) gets the profile's wait as before, and so does every
/// door once `work` has returned. A claim of the maintenance fence keeps
/// its own wait. Work that `work` spawns onto another task is that task's:
/// it is not covered. The stores that keep no SQLite database have no busy
/// wait to choose.
///
/// For a caller that would rather be told "not now" soon than wait a
/// minute for a database another holder keeps: a background read that
/// asks again later, never a write that must land.
pub async fn with_busy_wait<F: Future>(wait: Duration, work: F) -> F::Output {
    caller_busy_wait::scope(wait, work).await
}

/// The busy wait a caller of the store chose for the work it awaits
/// ([`with_busy_wait`]): held by the caller's task, and carried onto each
/// blocking thread that runs store work for that task
/// ([`spawn_store_work`]).
mod caller_busy_wait {
    use std::cell::Cell;
    use std::time::Duration;

    tokio::task_local! {
        /// The wait of the task that awaits the store's work.
        static OF_THE_TASK: Duration;
    }

    thread_local! {
        /// The wait of the task whose store work this blocking thread runs.
        static ON_THIS_THREAD: Cell<Option<Duration>> = const { Cell::new(None) };
    }

    pub(super) async fn scope<F: Future>(wait: Duration, work: F) -> F::Output {
        OF_THE_TASK.scope(wait, work).await
    }

    /// The wait in force where this is called, if a caller chose one: on a
    /// blocking thread the wait carried onto it, on the caller's own task
    /// the task's.
    pub(super) fn in_force() -> Option<Duration> {
        ON_THIS_THREAD
            .with(Cell::get)
            .or_else(|| OF_THE_TASK.try_with(|wait| *wait).ok())
    }

    /// While this lives, the doors opened on this thread wait as the task
    /// that handed it its work chose.
    pub(super) struct Carried {
        before: Option<Duration>,
    }

    pub(super) fn carry(wait: Option<Duration>) -> Carried {
        Carried {
            before: ON_THIS_THREAD.with(|held| held.replace(wait)),
        }
    }

    impl Drop for Carried {
        fn drop(&mut self) {
            ON_THIS_THREAD.with(|held| held.set(self.before));
        }
    }
}

// The owner that counts the blocking store work of the tasks that run
// under it, and the scope a task chooses it with, are meerkat-core's: the
// SQLite runtime store and the SQLite session store count for the same
// owner through their own runner.
pub use meerkat_core::store_work::{StoreWorkOwner, with_store_work_owner};

/// Run plain file work for a store's host on a blocking thread, as the
/// store's own operations run: counted by the calling task's
/// [`StoreWorkOwner`] ([`with_store_work_owner`]), if it has one, until the
/// work has returned.
pub async fn run_store_file_work<T>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T>
where
    T: Send + 'static,
{
    spawn_store_work(work)
        .await
        .map_err(std::io::Error::other)?
}

/// Hand `work` of the store to a blocking thread, with the busy wait the
/// calling task chose for its store work, if it chose one
/// ([`with_busy_wait`]), and counted by the owner the calling task chose
/// for its store work, if it chose one ([`with_store_work_owner`]).
fn spawn_store_work<T>(work: impl FnOnce() -> T + Send + 'static) -> tokio::task::JoinHandle<T>
where
    T: Send + 'static,
{
    let wait = caller_busy_wait::in_force();
    // Counted here, on the calling task: work that still waits for a
    // blocking thread is already work its owner must wait for.
    let in_flight = meerkat_core::store_work::begin_store_work();
    tokio::task::spawn_blocking(move || {
        let _carried = caller_busy_wait::carry(wait);
        let result = work();
        // The work has returned and closed what it opened: only now does
        // its owner stop counting it. Its answer is not counted: work whose
        // answer holds something open goes through `spawn_store_hold`.
        drop(in_flight);
        result
    })
}

/// The answer of store work that holds something open (a fence, an
/// operation guard), with the count of that work behind it.
///
/// The fields drop in this order: the hold first, the count after. Where
/// the task that awaited the work was aborted, nobody takes this answer:
/// the runtime drops it on the blocking thread, or, where the work had
/// already returned, whoever drops the join handle does. On either thread
/// the hold is released before the work's owner stops counting it. A
/// caller that is still there takes the
/// hold ([`Self::take`]) and the count falls then: the hold is the
/// caller's from there on.
struct HeldAnswer<T> {
    hold: T,
    _in_flight: Option<meerkat_core::store_work::StoreWorkInFlight>,
}

impl<T> HeldAnswer<T> {
    /// The hold, for the caller that awaited the work.
    fn take(self) -> T {
        self.hold
    }
}

/// [`spawn_store_work`] for work whose answer holds something open: the
/// count stays with the answer ([`HeldAnswer`]) until the hold is taken or
/// dropped, so an owner that reads zero knows that the hold of an aborted
/// task's work is released too.
fn spawn_store_hold<T>(
    work: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<HeldAnswer<T>>
where
    T: Send + 'static,
{
    let wait = caller_busy_wait::in_force();
    // Counted here, on the calling task, as in `spawn_store_work`.
    let in_flight = meerkat_core::store_work::begin_store_work();
    tokio::task::spawn_blocking(move || {
        let _carried = caller_busy_wait::carry(wait);
        HeldAnswer {
            hold: work(),
            _in_flight: in_flight,
        }
    })
}

fn encode_json<T: Serialize>(value: &T) -> Result<Vec<u8>, MobStoreError> {
    serde_json::to_vec(value).map_err(|e| MobStoreError::Serialization(e.to_string()))
}

fn decode_json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, MobStoreError> {
    serde_json::from_slice(bytes).map_err(|e| MobStoreError::Serialization(e.to_string()))
}

fn identity_raw_evidence_digest(bytes: &[u8]) -> String {
    format!("sha256:{:x}", Sha256::digest(bytes))
}

fn identity_contract_error(error: IdentityIntentError) -> MobStoreError {
    MobStoreError::Serialization(error.to_string())
}

fn identity_authority_blocked(
    evidence_digest: Option<String>,
    detail: impl Into<String>,
) -> MobStoreError {
    MobStoreError::IdentityAuthorityBlocked {
        evidence_digest,
        detail: detail.into(),
    }
}

fn classify_identity_blob<T>(
    storage_type: &str,
    bytes: &[u8],
    expected_schema_version: Option<u32>,
    validate: impl FnOnce(&T) -> Result<(), IdentityIntentError>,
    physical_key_matches: impl FnOnce(&T) -> Result<(), String>,
) -> IdentityStoredObservation<T>
where
    T: DeserializeOwned,
{
    let evidence_digest = identity_raw_evidence_digest(bytes);
    if storage_type != "blob" {
        return IdentityStoredObservation::Malformed {
            evidence_digest,
            detail: format!(
                "identity row uses SQLite storage class '{storage_type}', expected blob"
            ),
        };
    }
    let json = match serde_json::from_slice::<serde_json::Value>(bytes) {
        Ok(value) => value,
        Err(error) => {
            return IdentityStoredObservation::Malformed {
                evidence_digest,
                detail: format!("identity row JSON is malformed: {error}"),
            };
        }
    };
    if let Some(expected) = expected_schema_version
        && let Some(observed) = json
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
        && observed != u64::from(expected)
    {
        return IdentityStoredObservation::Unsupported {
            evidence_digest,
            detail: format!("unsupported identity row schema version {observed}"),
        };
    }
    let value = match serde_json::from_value::<T>(json) {
        Ok(value) => value,
        Err(error) => {
            return IdentityStoredObservation::Malformed {
                evidence_digest,
                detail: format!("identity row JSON does not match its current schema: {error}"),
            };
        }
    };
    if let Err(detail) = physical_key_matches(&value) {
        return IdentityStoredObservation::Malformed {
            evidence_digest,
            detail,
        };
    }
    match validate(&value) {
        Ok(()) => IdentityStoredObservation::Valid(value),
        Err(error @ IdentityIntentError::UnsupportedSchemaVersion { .. }) => {
            IdentityStoredObservation::Unsupported {
                evidence_digest,
                detail: error.to_string(),
            }
        }
        Err(error) => IdentityStoredObservation::Malformed {
            evidence_digest,
            detail: error.to_string(),
        },
    }
}

fn require_identity_authority<T>(
    observation: IdentityStoredObservation<T>,
    row_name: &str,
) -> Result<Option<T>, MobStoreError> {
    match observation {
        IdentityStoredObservation::Missing => Ok(None),
        IdentityStoredObservation::Valid(value) => Ok(Some(value)),
        IdentityStoredObservation::Unsupported {
            evidence_digest,
            detail,
        }
        | IdentityStoredObservation::Malformed {
            evidence_digest,
            detail,
        } => Err(identity_authority_blocked(
            Some(evidence_digest),
            format!("{row_name}: {detail}"),
        )),
    }
}

fn validate_identity_store_text(field: &str, value: &str) -> Result<(), MobStoreError> {
    if value.is_empty() || value.trim() != value {
        return Err(MobStoreError::Serialization(format!(
            "{field} must be nonempty canonical text"
        )));
    }
    Ok(())
}

fn decode_optional_identity_text(
    storage_type: &str,
    bytes: Option<Vec<u8>>,
    field: &str,
) -> Result<Option<String>, String> {
    match (storage_type, bytes) {
        ("null", None) => Ok(None),
        ("text", Some(bytes)) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|error| format!("{field} is not valid UTF-8 text: {error}")),
        (observed, _) => Err(format!(
            "{field} uses SQLite storage class '{observed}', expected text or null"
        )),
    }
}

fn decode_required_identity_text(
    storage_type: &str,
    bytes: Vec<u8>,
    field: &str,
) -> Result<String, String> {
    if storage_type != "text" {
        return Err(format!(
            "{field} uses SQLite storage class '{storage_type}', expected text"
        ));
    }
    String::from_utf8(bytes).map_err(|error| format!("{field} is not valid UTF-8 text: {error}"))
}

fn identity_intent_projection(
    record: &IdentityIntentRecord,
) -> (Option<String>, Option<String>, Option<String>) {
    let target = match &record.retirement_plan {
        IdentityRetirementPlan::Targets { session, .. } => Some(session),
        IdentityRetirementPlan::NoKnownRealization => match &record.intent {
            IdentityIntent::Present { session, .. } => Some(session),
            IdentityIntent::Absent { .. } => None,
        },
    };
    (
        record
            .declaration_scope
            .as_ref()
            .map(|scope| scope.as_str().to_string()),
        target.map(|target| target.session_id.to_string()),
        target.map(|target| target.lineage_id.as_str().to_string()),
    )
}

fn identity_intent_physical_key_matches(
    record: &IdentityIntentRecord,
    mob_id: &MobId,
    identity: &AgentIdentity,
    declaration_scope: Option<&str>,
    session_id: Option<&str>,
    lineage_id: Option<&str>,
) -> Result<(), String> {
    if record.mob_id != *mob_id || record.intent.identity() != identity {
        return Err(
            "identity intent record does not match its physical mob/identity key".to_string(),
        );
    }
    let expected = identity_intent_projection(record);
    if expected.0.as_deref() != declaration_scope
        || expected.1.as_deref() != session_id
        || expected.2.as_deref() != lineage_id
    {
        return Err(
            "identity intent record does not match its derived scope/session/lineage keys"
                .to_string(),
        );
    }
    Ok(())
}

fn identity_operation_kind_key(kind: IdentityOperationKind) -> &'static str {
    match kind {
        IdentityOperationKind::SessionCreationConsumed => "session_creation_consumed",
        IdentityOperationKind::RetirementProven => "retirement_proven",
        IdentityOperationKind::ExternalBinding => "external_binding",
        IdentityOperationKind::InitialDelivery => "initial_delivery",
    }
}

fn identity_receipt_keys(
    subject: &IdentityOperationSubject,
    slot: &IdentityOperationSlot,
) -> Result<(String, String, Vec<u8>, Vec<u8>), MobStoreError> {
    let subject_text = serde_json::to_string(subject)
        .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
    let slot_text = serde_json::to_string(slot)
        .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
    Ok((
        subject_text.clone(),
        slot_text.clone(),
        subject_text.into_bytes(),
        slot_text.into_bytes(),
    ))
}

fn identity_receipt_subject_identity(subject: &IdentityOperationSubject) -> &str {
    let IdentityOperationSubject::Identity { identity } = subject;
    identity.as_str()
}

fn identity_receipt_sql_key(
    subject: &IdentityOperationSubject,
    slot: &IdentityOperationSlot,
) -> Result<(&'static str, String, &'static str, i64, String), MobStoreError> {
    #[derive(Serialize)]
    struct SlotDigestMaterial<'a> {
        domain: &'static str,
        version: i64,
        slot: &'a IdentityOperationSlot,
    }
    let subject_id = identity_receipt_subject_identity(subject).to_string();
    let slot_kind = identity_operation_kind_key(slot.kind());
    let material = serde_json::to_vec(&SlotDigestMaterial {
        domain: "meerkat.identity.operation_slot_key.v1",
        version: IDENTITY_RECEIPT_SLOT_KEY_VERSION,
        slot,
    })
    .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
    Ok((
        "identity",
        subject_id,
        slot_kind,
        IDENTITY_RECEIPT_SLOT_KEY_VERSION,
        identity_raw_evidence_digest(&material),
    ))
}

fn identity_lease_authority_digest(
    mob_id: &MobId,
    identity: &AgentIdentity,
    record: &IdentityLeaseRecord,
) -> Result<String, MobStoreError> {
    #[derive(Serialize)]
    struct LeaseAuthorityMaterial<'a> {
        domain: &'static str,
        mob_id: &'a MobId,
        identity: &'a AgentIdentity,
        schema_version: u32,
        epoch_highwater: u64,
        active: &'a Option<IdentityLeaseClaim>,
    }
    let bytes = serde_json::to_vec(&LeaseAuthorityMaterial {
        domain: "meerkat.identity.lease.authority.v1",
        mob_id,
        identity,
        schema_version: record.schema_version,
        epoch_highwater: record.epoch_highwater,
        active: &record.active,
    })
    .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
    Ok(identity_raw_evidence_digest(&bytes))
}

fn identity_receipt_target(receipt: &IdentityOperationReceipt) -> Option<IdentityActuatorTarget> {
    match receipt.effect_kind {
        IdentityOperationKind::SessionCreationConsumed => {
            Some(IdentityActuatorTarget::SessionCreationReceipt)
        }
        IdentityOperationKind::RetirementProven => Some(IdentityActuatorTarget::RetirementReceipt),
        IdentityOperationKind::ExternalBinding => {
            Some(IdentityActuatorTarget::ExternalBindingReceipt)
        }
        IdentityOperationKind::InitialDelivery => {
            Some(IdentityActuatorTarget::InitialDeliveryReceipt)
        }
    }
}

fn identity_actuator_receipt_matches_intent(
    receipt: &IdentityOperationReceipt,
    intent: &IdentityIntentRecord,
) -> bool {
    use crate::identity::IdentityOperationReceiptPayload as Payload;

    let normalized_tombstone = intent.tombstone_generation.unwrap_or(0);
    match (&receipt.slot, &receipt.payload, &intent.intent) {
        (
            IdentityOperationSlot::SessionCreationConsumed {
                tombstone_generation,
                session_id,
                lineage_id,
                lineage_generation,
            },
            Payload::SessionCreationConsumed { authority },
            IdentityIntent::Present { session, .. },
        ) => {
            *tombstone_generation == normalized_tombstone
                && session_id == &session.session_id
                && lineage_id == &session.lineage_id
                && *lineage_generation == session.lineage_generation
                && authority.session_id() == &session.session_id
                && authority.validate().is_ok()
        }
        (
            IdentityOperationSlot::RetirementProven {
                tombstone_generation,
            },
            Payload::RetirementProven {
                absent_authority_digest,
            },
            IdentityIntent::Absent { .. },
        ) => {
            *tombstone_generation == normalized_tombstone
                && absent_authority_digest == &intent.authority_digest
        }
        (
            IdentityOperationSlot::ExternalBinding {
                tombstone_generation,
                remote_signing_identity,
                controller_signing_identity,
            },
            Payload::ExternalBinding {
                expected_address,
                expected_identity,
                expected_controller_identity,
                ..
            },
            IdentityIntent::Present { member, .. },
        ) => {
            let crate::identity::DesiredExecution::External { address, identity } =
                member.execution()
            else {
                return false;
            };
            *tombstone_generation == normalized_tombstone
                && expected_address == address
                && expected_identity == identity
                && remote_signing_identity == identity
                && controller_signing_identity == expected_controller_identity
        }
        (
            IdentityOperationSlot::InitialDelivery {
                tombstone_generation,
                session_id,
                lineage_id,
                lineage_generation,
                delivery_generation,
            },
            Payload::InitialDelivery {
                delivery_generation: payload_generation,
                delivery_id,
                message_digest,
            },
            IdentityIntent::Present {
                session, member, ..
            },
        ) => {
            let Some(delivery) = &member.initial_delivery else {
                return false;
            };
            *tombstone_generation == normalized_tombstone
                && session_id == &session.session_id
                && lineage_id == &session.lineage_id
                && *lineage_generation == session.lineage_generation
                && delivery_generation == payload_generation
                && *delivery_generation == delivery.delivery_generation
                && delivery_id == &delivery.delivery_id
                && message_digest == &delivery.message_digest
        }
        _ => false,
    }
}

fn validate_member_operator_request_row(
    record: &MobMemberOperatorRequestRecord,
    key: &MobMemberOperatorRequestKey,
) -> Result<(), MobStoreError> {
    record.validate()?;
    if record.key().eq(key) {
        return Ok(());
    }
    Err(MobStoreError::Internal(format!(
        "member operator request row key does not match record identity/generation/fence/host/binding_generation/session/request_id: row=({},{},{},{},{},{},{}) record=({},{},{},{},{},{},{})",
        key.agent_identity,
        key.generation,
        key.fence_token,
        key.host_id,
        key.host_binding_generation,
        key.member_session_id,
        key.request_id,
        record.agent_identity,
        record.generation,
        record.fence_token,
        record.host_id,
        record.host_binding_generation,
        record.member_session_id,
        record.request_id
    )))
}

fn cursor_to_i64(value: u64) -> Result<i64, MobStoreError> {
    i64::try_from(value)
        .map_err(|_| MobStoreError::Internal(format!("cursor value {value} exceeds i64::MAX")))
}

/// Full-domain, order-preserving SQLite key for newly introduced u64
/// identity/sequence columns. SQLite INTEGER is signed and would reject the
/// upper half of the public u64 domain; fixed-width big-endian blobs compare
/// lexicographically in the same order as the source integers.
fn u64_to_sql_key(value: u64) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

fn sql_key_to_u64(bytes: &[u8], field: &str) -> Result<u64, MobStoreError> {
    let encoded: [u8; std::mem::size_of::<u64>()] = bytes.try_into().map_err(|_| {
        MobStoreError::Internal(format!(
            "{field} SQLite key has {} bytes; expected {}",
            bytes.len(),
            std::mem::size_of::<u64>()
        ))
    })?;
    Ok(u64::from_be_bytes(encoded))
}

fn i64_to_cursor(value: i64) -> u64 {
    // SQLite INTEGER is signed; cursors start at 1 and are monotonic.
    // Negative values should never appear, but clamp to 0 defensively.
    u64::try_from(value).unwrap_or(0)
}

/// Read only the stable routing envelope shared by every current stored mob
/// event. This deliberately does not decode `kind`: future or malformed event
/// payloads can still be attributed to their physical mob without poisoning
/// unrelated identity observations.
fn stored_event_envelope_mob_id(bytes: &[u8]) -> Option<String> {
    let value = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    let mob_id = value.get("event")?.get("mob_id")?.as_str()?.to_string();
    (!mob_id.is_empty() && mob_id.trim() == mob_id).then_some(mob_id)
}

/// Add and backfill the derived mob route for legacy event tables. The event
/// bytes remain the durable source; this column is only a physical locality
/// key. Completely unreadable legacy bytes stay NULL and therefore remain
/// conservatively visible to every identity observation.
fn migration_0002_event_route(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    let has_mob_id = {
        let mut statement = tx.prepare("PRAGMA table_info(mob_events)")?;
        let columns = statement
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        columns.iter().any(|column| column == "mob_id")
    };
    if !has_mob_id {
        tx.execute("ALTER TABLE mob_events ADD COLUMN mob_id TEXT", [])?;
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS mob_events_mob_cursor ON mob_events (mob_id, cursor)",
        [],
    )?;
    Ok(())
}

/// Idempotent NULL-route heal, run on every open (not a one-shot migration):
/// binaries predating the route column keep inserting rows with a NULL
/// `mob_id`, and those rows must regain their physical locality key on the
/// next open. Statement-at-a-time (no transaction of its own) is safe
/// because each UPDATE is keyed and idempotent; rows whose event bytes are
/// unreadable stay NULL and remain conservatively visible to every identity
/// observation.
fn heal_unrouted_events(conn: &Connection) -> Result<(), MobStoreError> {
    // The door runs this at every open: its statements answer as the door
    // does ([`engine_error`]).
    let unrouted = {
        let mut statement = conn
            .prepare(
                "SELECT cursor, CAST(event_json AS BLOB)
                 FROM mob_events
                 WHERE mob_id IS NULL
                 ORDER BY cursor",
            )
            .map_err(engine_error)?;
        statement
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map_err(engine_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(engine_error)?
    };
    for (cursor, bytes) in unrouted {
        if let Some(mob_id) = stored_event_envelope_mob_id(&bytes) {
            conn.execute(
                "UPDATE mob_events SET mob_id = ?2 WHERE cursor = ?1 AND mob_id IS NULL",
                params![cursor, mob_id],
            )
            .map_err(engine_error)?;
        }
    }
    Ok(())
}

fn migration_0003_member_operator_execution_fence(
    tx: &Transaction<'_>,
) -> Result<(), rusqlite::Error> {
    let (has_host_id, has_binding_generation, has_member_session_id, primary_key) = {
        let mut stmt = tx.prepare("PRAGMA table_info(mob_runtime_member_operator_requests)")?;
        let columns = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, i64>(5)?))
        })?;
        let mut found_host_id = false;
        let mut found_binding_generation = false;
        let mut found_member_session_id = false;
        let mut primary_key = Vec::new();
        for column in columns {
            let (name, key_position) = column?;
            match name.as_str() {
                "host_id" => found_host_id = true,
                "binding_generation" => found_binding_generation = true,
                "member_session_id" => found_member_session_id = true,
                _ => {}
            }
            if key_position > 0 {
                primary_key.push((key_position, name));
            }
        }
        primary_key.sort_by_key(|(position, _)| *position);
        (
            found_host_id,
            found_binding_generation,
            found_member_session_id,
            primary_key
                .into_iter()
                .map(|(_, name)| name)
                .collect::<Vec<_>>(),
        )
    };
    let expected_primary_key = [
        "mob_id",
        "agent_identity",
        "generation",
        "fence_token",
        "host_id",
        "binding_generation",
        "member_session_id",
        "request_id",
    ];
    if !has_host_id
        || !has_binding_generation
        || !has_member_session_id
        || !primary_key
            .iter()
            .map(String::as_str)
            .eq(expected_primary_key)
    {
        // Pre-fence rows cannot be attributed to a host generation. The wire
        // now rejects every pre-fence request before ledger access, so keeping
        // those rows would only create ambiguous replay keys; rebuild this
        // bounded negative-memory table empty under the exact residency key.
        tx.execute_batch(
            "ALTER TABLE mob_runtime_member_operator_requests
                 RENAME TO mob_runtime_member_operator_requests_pre_execution_fence;
             CREATE TABLE mob_runtime_member_operator_requests (
                 mob_id TEXT NOT NULL,
                 agent_identity TEXT NOT NULL,
                 generation BLOB NOT NULL,
                 fence_token BLOB NOT NULL,
                 host_id TEXT NOT NULL,
                 binding_generation BLOB NOT NULL,
                 member_session_id TEXT NOT NULL,
                 request_id TEXT NOT NULL,
                 record_json BLOB NOT NULL,
                 PRIMARY KEY (
                     mob_id, agent_identity, generation, fence_token, host_id,
                     binding_generation, member_session_id, request_id
                 )
             );
             DROP TABLE mob_runtime_member_operator_requests_pre_execution_fence;",
        )?;
    }
    Ok(())
}

/// Lift the released 0.8.10 v3 schema directly to the first 0.8.11 shape.
///
/// The external-delivery-only v4 and declaration-facade-pruning v5 shapes
/// existed only on the unreleased development branch. They are deliberately
/// not part of the published migration ledger: supported stores move from the
/// released v3 authority to this complete v4 authority in one transaction.
fn migration_0004_release_0_8_11_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE mob_external_deliveries (
             mob_id TEXT NOT NULL,
             idempotency_key TEXT NOT NULL,
             record_json BLOB NOT NULL,
             PRIMARY KEY (mob_id, idempotency_key)
         );
         DROP INDEX mob_identity_intents_scope;
         DROP INDEX mob_identity_receipts_scope;
         DROP TABLE mob_identity_declaration_scopes;
         DROP INDEX mob_identity_receipts_identity;
         ALTER TABLE mob_identity_operation_receipts
             RENAME TO mob_identity_operation_receipts_v3;
         CREATE TABLE mob_identity_operation_receipts (
             mob_id TEXT NOT NULL,
             subject_kind TEXT NOT NULL,
             subject_id TEXT NOT NULL,
             slot_kind TEXT NOT NULL,
             slot_key_version INTEGER NOT NULL,
             slot_digest TEXT NOT NULL,
             subject_json BLOB NOT NULL,
             slot_json BLOB NOT NULL,
             subject_identity TEXT,
             effect_kind TEXT NOT NULL,
             receipt_json BLOB NOT NULL,
             PRIMARY KEY (
                 mob_id, subject_kind, subject_id, slot_kind,
                 slot_key_version, slot_digest
             )
         );
         INSERT INTO mob_identity_operation_receipts (
             mob_id, subject_kind, subject_id, slot_kind, slot_key_version,
             slot_digest, subject_json, slot_json, subject_identity,
             effect_kind, receipt_json
         )
         SELECT
             mob_id, subject_kind, subject_id, slot_kind, slot_key_version,
             slot_digest, subject_json, slot_json, subject_identity,
             effect_kind, receipt_json
         FROM mob_identity_operation_receipts_v3
         WHERE subject_kind = 'identity'
           AND subject_identity IS NOT NULL;
         DROP TABLE mob_identity_operation_receipts_v3;
         CREATE INDEX mob_identity_receipts_identity
             ON mob_identity_operation_receipts (mob_id, subject_identity);",
    )?;
    Ok(())
}

fn migration_0005_identity_intent_mutation_receipts(
    tx: &Transaction<'_>,
) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE mob_identity_intent_mutation_receipts (
             mob_id TEXT NOT NULL,
             request_id TEXT NOT NULL,
             agent_identity TEXT NOT NULL,
             request_digest TEXT NOT NULL,
             receipt_json BLOB NOT NULL,
             PRIMARY KEY (mob_id, request_id)
         );",
    )
}

fn migration_0006_identity_convergence_resolution_receipts(
    tx: &Transaction<'_>,
) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE mob_identity_convergence_resolution_receipts (
             mob_id TEXT NOT NULL,
             request_id TEXT NOT NULL,
             agent_identity TEXT NOT NULL,
             request_digest TEXT NOT NULL,
             receipt_json BLOB NOT NULL,
             PRIMARY KEY (mob_id, request_id)
         );",
    )
}

fn migration_0007_identity_adoption_receipts(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE mob_identity_adoption_receipts (
             mob_id TEXT NOT NULL,
             request_id TEXT NOT NULL,
             agent_identity TEXT NOT NULL,
             request_digest TEXT NOT NULL,
             receipt_json BLOB NOT NULL,
             PRIMARY KEY (mob_id, request_id)
         );",
    )
}

fn migration_0008_forked_participant_capabilities(
    tx: &Transaction<'_>,
) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE mob_forked_participants (
             capability_id TEXT PRIMARY KEY,
             request_id TEXT NOT NULL UNIQUE,
             record_json BLOB NOT NULL,
             revision INTEGER NOT NULL,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL
         );
         CREATE UNIQUE INDEX mob_forked_participants_fork_session
             ON mob_forked_participants (json_extract(record_json, '$.planned_child_session_id'));",
    )
}

fn migration_0009_forked_participant_member_associations(
    tx: &Transaction<'_>,
) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE mob_forked_participant_member_associations (
             mob_id TEXT NOT NULL,
             association_key TEXT NOT NULL,
             record_json BLOB NOT NULL,
             PRIMARY KEY (mob_id, association_key)
         );",
    )
}

fn migration_0010_temporary_councils(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE mob_temporary_councils (
             council_id TEXT PRIMARY KEY,
             temporary_mob_id TEXT NOT NULL UNIQUE,
             record_json BLOB NOT NULL,
             revision INTEGER NOT NULL,
             created_at TEXT NOT NULL,
             updated_at TEXT NOT NULL
         );",
    )
}

fn migration_0011_callback_claim_verifiers(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE mob_runtime_callback_claim_verifiers (
             mob_id TEXT PRIMARY KEY,
             verifier BLOB NOT NULL
         );",
    )
}

fn migration_0012_mob_runtime_incarnations(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE mob_runtime_incarnations (
             mob_id TEXT PRIMARY KEY,
             incarnation TEXT NOT NULL,
             origin TEXT NOT NULL CHECK (origin IN ('created', 'migrated')),
             provenance TEXT NOT NULL,
             finalized_at_ms INTEGER
         );",
    )
}

fn migration_0001_mob_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(CREATE_SCHEMA_SQL)
}

fn initialize_current_mob_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    // CREATE_SCHEMA_SQL is the direct current v7 shape. The historical
    // probes still install the released event index and verify/complete the
    // member-operator request table, but v4's destructive v3 transition must
    // never be replayed on this fresh shape.
    migration_0001_mob_schema(tx)?;
    migration_0002_event_route(tx)?;
    migration_0003_member_operator_execution_fence(tx)
}

fn build_released_0_8_10_mob_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(RELEASED_0_8_10_CREATE_SCHEMA_SQL)?;
    migration_0002_event_route(tx)?;
    migration_0003_member_operator_execution_fence(tx)
}

const RELEASED_0_8_10_MOB_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_event_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_specs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_supervisors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_authorities",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_binding_generation_highwaters",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_operator_requests",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_placed_spawns",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_operator_grants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_event_cursors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_live_cleanups",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_binding_overlays",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_declaration_scopes",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_store_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_leases",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_operation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_statuses",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "realm_profiles",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_events_mob_cursor",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_lineage",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_scope",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_receipts_scope",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_receipts_identity",
    },
];

fn verify_released_0_8_10_mob_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &MOB_DOMAIN,
        RELEASED_0_8_10_MOB_OBJECTS,
        build_released_0_8_10_mob_schema,
    )
}

// Frozen v4 catalog shipped by Meerkat 0.8.25. The builder deliberately
// starts from the literal 0.8.10 catalog and applies only the released v4
// transition; it must not reuse the current v7 initializer.
fn build_released_0_8_25_mob_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    build_released_0_8_10_mob_schema(tx)?;
    migration_0004_release_0_8_11_schema(tx)
}

const RELEASED_0_8_25_MOB_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_event_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_external_deliveries",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_specs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_supervisors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_authorities",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_binding_generation_highwaters",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_operator_requests",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_placed_spawns",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_operator_grants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_event_cursors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_live_cleanups",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_binding_overlays",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_store_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_leases",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_operation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_statuses",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "realm_profiles",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_events_mob_cursor",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_lineage",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_receipts_identity",
    },
];

fn verify_released_0_8_25_mob_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &MOB_DOMAIN,
        RELEASED_0_8_25_MOB_OBJECTS,
        build_released_0_8_25_mob_schema,
    )
}

// Frozen v7 catalog: the shape shipped immediately before the
// forked-participant capability table. Built from the frozen v4 catalog plus
// the released 0005/0006/0007 receipt transitions, never from the current
// initializer, so a v7 database is proven against the exact released shape
// before the one supported v7 -> v8 transition runs.
fn build_released_0_8_30_mob_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    build_released_0_8_25_mob_schema(tx)?;
    migration_0005_identity_intent_mutation_receipts(tx)?;
    migration_0006_identity_convergence_resolution_receipts(tx)?;
    migration_0007_identity_adoption_receipts(tx)
}

const RELEASED_0_8_30_MOB_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_event_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_external_deliveries",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_specs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_supervisors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_authorities",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_binding_generation_highwaters",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_operator_requests",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_placed_spawns",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_operator_grants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_event_cursors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_live_cleanups",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_binding_overlays",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_store_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_leases",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_operation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_statuses",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "realm_profiles",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intent_mutation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_convergence_resolution_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_adoption_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_events_mob_cursor",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_lineage",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_receipts_identity",
    },
];

fn verify_released_0_8_30_mob_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &MOB_DOMAIN,
        RELEASED_0_8_30_MOB_OBJECTS,
        build_released_0_8_30_mob_schema,
    )
}

// Frozen v8 catalog: the shape shipped immediately before the
// forked-participant member-association table. Built from the frozen v7
// catalog plus the released migration 8, never from the current initializer,
// so a v8 database is proven against the exact released shape before the one
// supported v8 -> v9 transition runs.
fn build_released_0_8_31_mob_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    build_released_0_8_30_mob_schema(tx)?;
    migration_0008_forked_participant_capabilities(tx)
}

const RELEASED_0_8_31_MOB_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_event_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_external_deliveries",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_specs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_supervisors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_authorities",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_binding_generation_highwaters",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_operator_requests",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_placed_spawns",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_operator_grants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_event_cursors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_live_cleanups",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_binding_overlays",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_store_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_leases",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_operation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_statuses",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "realm_profiles",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intent_mutation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_convergence_resolution_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_adoption_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_forked_participants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_forked_participants_fork_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_events_mob_cursor",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_lineage",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_receipts_identity",
    },
];

fn verify_released_0_8_31_mob_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &MOB_DOMAIN,
        RELEASED_0_8_31_MOB_OBJECTS,
        build_released_0_8_31_mob_schema,
    )
}

// Frozen v9 catalog: the shape shipped immediately before the temporary-council
// orchestration table. Built from the frozen v8 catalog plus the released
// migration 9, never from the current initializer, so a v9 database is proven
// against the exact released shape before the one supported v9 -> v10
// transition runs.
fn build_released_0_8_32_mob_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    build_released_0_8_31_mob_schema(tx)?;
    migration_0009_forked_participant_member_associations(tx)
}

const RELEASED_0_8_32_MOB_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_event_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_external_deliveries",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_specs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_supervisors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_authorities",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_binding_generation_highwaters",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_operator_requests",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_placed_spawns",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_operator_grants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_event_cursors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_live_cleanups",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_binding_overlays",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_store_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_leases",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_operation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_statuses",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "realm_profiles",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intent_mutation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_convergence_resolution_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_adoption_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_forked_participants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_forked_participant_member_associations",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_forked_participants_fork_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_events_mob_cursor",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_lineage",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_receipts_identity",
    },
];

fn verify_released_0_8_32_mob_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &MOB_DOMAIN,
        RELEASED_0_8_32_MOB_OBJECTS,
        build_released_0_8_32_mob_schema,
    )
}

// Frozen v10 catalog: the shape 0.9.2 shipped, immediately before the
// callback claim verifier table. Built from the frozen v9 catalog plus the
// released migration 10, never from the current initializer, so a v10
// database is proven against the exact released shape before the one
// supported v10 -> v11 transition runs.
fn build_released_0_9_2_mob_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    build_released_0_8_32_mob_schema(tx)?;
    migration_0010_temporary_councils(tx)
}

const RELEASED_0_9_2_MOB_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_event_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_external_deliveries",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_specs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_supervisors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_authorities",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_binding_generation_highwaters",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_operator_requests",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_placed_spawns",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_operator_grants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_event_cursors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_live_cleanups",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_binding_overlays",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_store_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_leases",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_operation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_statuses",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "realm_profiles",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intent_mutation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_convergence_resolution_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_adoption_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_forked_participants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_forked_participant_member_associations",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_temporary_councils",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_forked_participants_fork_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_events_mob_cursor",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_lineage",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_receipts_identity",
    },
];

fn verify_released_0_9_2_mob_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &MOB_DOMAIN,
        RELEASED_0_9_2_MOB_OBJECTS,
        build_released_0_9_2_mob_schema,
    )
}

// Frozen v11 catalog: the shape 0.9.3 shipped, immediately before the mob
// creation records. Built from the frozen v10 catalog plus the released
// migration 11, never from the current initializer, so a v11 database is
// proven against the exact released shape before the one supported
// v11 -> v12 transition runs.
fn build_released_0_9_3_mob_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    build_released_0_9_2_mob_schema(tx)?;
    migration_0011_callback_claim_verifiers(tx)
}

const RELEASED_0_9_3_MOB_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_event_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_external_deliveries",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_run_remote_turn_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_specs",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_supervisors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_authorities",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_host_binding_generation_highwaters",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_operator_requests",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_placed_spawns",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_operator_grants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_event_cursors",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_member_live_cleanups",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_binding_overlays",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_store_meta",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intents",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_leases",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_operation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_statuses",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "realm_profiles",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_intent_mutation_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_convergence_resolution_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_identity_adoption_receipts",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_forked_participants",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_forked_participant_member_associations",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_temporary_councils",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "mob_runtime_callback_claim_verifiers",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_forked_participants_fork_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_events_mob_cursor",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_session",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_intents_lineage",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "mob_identity_receipts_identity",
    },
];

fn verify_released_0_9_3_mob_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &MOB_DOMAIN,
        RELEASED_0_9_3_MOB_OBJECTS,
        build_released_0_9_3_mob_schema,
    )
}

/// The mob store bundle's schema domain in the per-file migration ledger.
///
/// The oldest historical transition admitted by this binary is the exact
/// released v3 shape. Migrations 0002/0003 remain as frozen history and as
/// pieces of the direct current/released schema builders; their lower ledger
/// versions are not eligible predecessors.
///
/// # Head versus predecessors
///
/// The head version (the highest entry in `migrations`) must appear in
/// `allowed_existing_versions` and must **not** appear in
/// `released_predecessors`: `SchemaDomain::validate` requires a frozen
/// verifier only for allowed versions strictly below the head, and rejects any
/// verifier naming the head as "not an allowed predecessor". Both failure
/// directions are pinned by
/// `tests::ledger_rejects_both_a_head_verifier_and_a_missing_head_floor`.
///
/// So when a new migration lands, the version it displaces is what needs
/// freezing, in this order:
/// 1. add `build_released_<version>_mob_schema`, composed from the previous
///    frozen builder plus the migration being frozen — never from
///    `initialize_current`;
/// 2. add its `RELEASED_<version>_MOB_OBJECTS` catalog and
///    `verify_released_<version>_mob_schema`;
/// 3. register that verifier in `released_predecessors` and add the new head to
///    `allowed_existing_versions`;
/// 4. add a `released_v<version>_migrates_to_canonical_current_schema` test and
///    update the ledger-head assertions.
///
/// `tests::ledger_head_needs_no_frozen_verifier_of_its_own` fails the moment
/// step 3 is skipped, so the missing freeze is reported against the displaced
/// version rather than misread as a missing verifier for the new head.
pub const MOB_DOMAIN: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
    name: "mob",
    migrations: &[
        meerkat_sqlite::Migration {
            version: 1,
            name: "base-schema",
            apply: migration_0001_mob_schema,
        },
        meerkat_sqlite::Migration {
            version: 2,
            name: "event-route",
            apply: migration_0002_event_route,
        },
        meerkat_sqlite::Migration {
            version: 3,
            name: "member-operator-execution-fence",
            apply: migration_0003_member_operator_execution_fence,
        },
        meerkat_sqlite::Migration {
            version: 4,
            name: "release-0.8.11-schema",
            apply: migration_0004_release_0_8_11_schema,
        },
        meerkat_sqlite::Migration {
            version: 5,
            name: "identity-intent-mutation-receipts",
            apply: migration_0005_identity_intent_mutation_receipts,
        },
        meerkat_sqlite::Migration {
            version: 6,
            name: "identity-convergence-resolution-receipts",
            apply: migration_0006_identity_convergence_resolution_receipts,
        },
        meerkat_sqlite::Migration {
            version: 7,
            name: "identity-adoption-receipts",
            apply: migration_0007_identity_adoption_receipts,
        },
        meerkat_sqlite::Migration {
            version: 8,
            name: "forked-participant-capabilities",
            apply: migration_0008_forked_participant_capabilities,
        },
        meerkat_sqlite::Migration {
            version: 9,
            name: "forked-participant-member-associations",
            apply: migration_0009_forked_participant_member_associations,
        },
        meerkat_sqlite::Migration {
            version: 10,
            name: "temporary-council-orchestration",
            apply: migration_0010_temporary_councils,
        },
        meerkat_sqlite::Migration {
            version: 11,
            name: "callback-claim-verifiers",
            apply: migration_0011_callback_claim_verifiers,
        },
        meerkat_sqlite::Migration {
            version: 12,
            name: "mob-incarnation",
            apply: migration_0012_mob_runtime_incarnations,
        },
    ],
    initialize_current: initialize_current_mob_schema,
    allowed_existing_versions: &[3, 4, 7, 8, 9, 10, 11, 12],
    bridge_recoverable_versions: &[],
    released_predecessors: &[
        meerkat_sqlite::SchemaPredecessor {
            version: 3,
            verify: verify_released_0_8_10_mob_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 4,
            verify: verify_released_0_8_25_mob_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 7,
            verify: verify_released_0_8_30_mob_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 8,
            verify: verify_released_0_8_31_mob_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 9,
            verify: verify_released_0_8_32_mob_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 10,
            verify: verify_released_0_9_2_mob_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 11,
            verify: verify_released_0_9_3_mob_schema,
        },
    ],
    owned_objects: &[
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_incarnations",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_callback_claim_verifiers",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_forked_participants",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "mob_forked_participants_fork_session",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_forked_participant_member_associations",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_temporary_councils",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_events",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_event_meta",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_external_deliveries",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runs",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_run_remote_turn_intents",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_run_remote_turn_receipts",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_specs",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_supervisors",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_host_authorities",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_host_binding_generation_highwaters",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_member_operator_requests",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_placed_spawns",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_operator_grants",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_member_event_cursors",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_member_live_cleanups",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_runtime_binding_overlays",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_identity_store_meta",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_identity_intents",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_identity_leases",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_identity_operation_receipts",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_identity_intent_mutation_receipts",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_identity_convergence_resolution_receipts",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_identity_adoption_receipts",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_identity_statuses",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "realm_profiles",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "mob_events_mob_cursor",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "mob_identity_intents_session",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "mob_identity_intents_lineage",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "mob_identity_receipts_identity",
        },
    ],
    // Released-only names remain owned forever so an unledgered or partial
    // candidate shape cannot masquerade as a fresh current domain.
    retired_objects: &[
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "mob_identity_declaration_scopes",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "mob_identity_intents_scope",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "mob_identity_receipts_scope",
        },
    ],
};

#[cfg(test)]
mod schema_floor_tests {
    use super::*;

    fn released_v3() -> Connection {
        let mut conn = Connection::open_in_memory().expect("open");
        let tx = conn.transaction().expect("tx");
        build_released_0_8_10_mob_schema(&tx).expect("released schema");
        tx.commit().expect("commit");
        conn.execute_batch(
            "CREATE TABLE meerkat_schema (
                 domain TEXT PRIMARY KEY,
                 version INTEGER NOT NULL
             );
             INSERT INTO meerkat_schema VALUES ('mob', 3);",
        )
        .expect("ledger");
        conn
    }

    #[test]
    fn exact_released_v3_upgrades_to_current() {
        let mut conn = released_v3();
        let report =
            meerkat_sqlite::apply_domain_migrations(&mut conn, &MOB_DOMAIN).expect("upgrade");
        assert_eq!(report.from_version, 3);
        assert_eq!(report.to_version, 12);
    }

    #[test]
    fn released_v3_external_table_and_pruned_candidate_shapes_are_refused_unmutated() {
        for candidate in [
            "CREATE TABLE mob_external_deliveries (
                 mob_id TEXT NOT NULL,
                 idempotency_key TEXT NOT NULL,
                 record_json BLOB NOT NULL,
                 PRIMARY KEY (mob_id, idempotency_key)
             )",
            "DROP INDEX mob_identity_intents_scope;
             DROP INDEX mob_identity_receipts_scope;
             DROP TABLE mob_identity_declaration_scopes",
        ] {
            let mut conn = released_v3();
            conn.execute_batch(candidate).expect("candidate shape");
            let err = meerkat_sqlite::apply_domain_migrations(&mut conn, &MOB_DOMAIN)
                .expect_err("refuse candidate");
            assert!(matches!(
                err,
                meerkat_sqlite::SqliteStoreError::SchemaFingerprintMismatch { version: 3, .. }
            ));
            assert_eq!(
                meerkat_sqlite::domain_version(&conn, MOB_DOMAIN.name).expect("ledger"),
                Some(3)
            );
        }
    }
}

/// Per-operation connection: fence guard lives exactly as long as the
/// connection it admits.
struct MobConn {
    conn: Connection,
    _guard: meerkat_sqlite::OperationGuard,
}

impl std::ops::Deref for MobConn {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.conn
    }
}

impl std::ops::DerefMut for MobConn {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

/// The store's door for an operation that may write: the operation guard
/// of the maintenance fence, a create-capable connection, the schema's
/// migrations and the data reconciliation every open runs.
///
/// A door that could not open the database for a reason that passes by
/// itself answers [`MobStoreError::Unavailable`] ([`door_error`],
/// [`engine_error`]): another holder has the maintenance fence, or the
/// engine answered busy or locked after its own wait. Nothing was read for
/// the operation and nothing written, whether it meant to read or to write.
/// Every other failure of the door answers as it always has.
fn open_connection(path: &Path) -> Result<MobConn, MobStoreError> {
    open_connection_as(path, meerkat_sqlite::ConnectionProfile::PRIMARY)
}

/// [`open_connection`] for an operation of a store whose own `open` already
/// created the database: the same door, except that it never creates. An
/// operation's blocking work can reach its door after its caller was
/// cancelled ([`run_sqlite_task`]), and so after the store's directory was
/// removed: through this door it then answers the door's error, and creates
/// neither the database nor a directory for it, nor the fence lock file
/// beside a database that is gone from a directory that still stands.
fn open_existing_connection(path: &Path) -> Result<MobConn, MobStoreError> {
    open_connection_as(
        path,
        meerkat_sqlite::ConnectionProfile::Primary { create: false },
    )
}

/// The door of [`open_connection`] and [`open_existing_connection`], under
/// `profile`.
fn open_connection_as(
    path: &Path,
    profile: meerkat_sqlite::ConnectionProfile,
) -> Result<MobConn, MobStoreError> {
    #[cfg(any(test, feature = "test-support"))]
    store_open_hold::hold_if_armed(path);
    if profile != meerkat_sqlite::ConnectionProfile::PRIMARY && !path.exists() {
        // The database is gone and this door does not make it. The
        // operation guard would plant the fence lock file beside it where
        // the directory still stands: answer without it. Another holder of
        // the maintenance fence is honoured as the guard honours it.
        meerkat_sqlite::OperationGuard::admit_missing_database(path).map_err(door_error)?;
        return Err(door_error(meerkat_sqlite::SqliteStoreError::Io(
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("the database '{}' is gone", path.display()),
            ),
        )));
    }
    let guard = meerkat_sqlite::OperationGuard::for_database(path).map_err(door_error)?;
    let mut conn = meerkat_sqlite::open_with(
        path,
        profile,
        door_options(
            path,
            meerkat_sqlite::OpenOptions {
                // Schema-eligibility refusal precedes the Primary profile's
                // WAL conversion.
                schema_preflight: &[&MOB_DOMAIN],
                ..meerkat_sqlite::OpenOptions::default()
            },
        ),
    )
    .map_err(door_error)?;
    meerkat_sqlite::apply_domain_migrations(&mut conn, &MOB_DOMAIN).map_err(door_error)?;
    // Data reconciliation (not schema): reconcile the durable cursor
    // allocator with MAX(cursor) and heal NULL event routes on every open.
    repair_next_event_cursor(&conn)?;
    heal_unrouted_events(&conn)?;
    Ok(MobConn {
        conn,
        _guard: guard,
    })
}

/// Open an existing mob database for passive observation without creating the
/// primary database or running migrations. Event-watch catch-up may race
/// terminal storage removal, so it must never use the create-capable writer
/// connection.
fn open_existing_read_connection(path: &Path) -> Result<Connection, MobStoreError> {
    // Deliberately unguarded: passive observation may hold this connection
    // across long watch windows, and readers must not stall the exclusive
    // maintenance fence; reader quiescence during maintenance happens at the
    // SQLite layer. No schema preflight either: a read-only open never
    // mutates the file, and refusal belongs to the write-capable openers.
    // A read-only open reads nothing yet: a database that is busy or locked
    // answers so at the read's first statement, which every read through
    // this door maps with [`engine_error`] (the identity store's reads at
    // their first statement, the store's instance marker).
    let conn = meerkat_sqlite::open_with(
        path,
        meerkat_sqlite::ConnectionProfile::ReadOnly,
        door_options(path, meerkat_sqlite::OpenOptions::default()),
    )
    .map_err(door_error)?;
    #[cfg(any(test, feature = "test-support"))]
    store_read_park::park_if_armed(path);
    Ok(conn)
}

/// Test-support seam: write, at `path`, a mob store as the last release
/// before creation records wrote it: that release's schema, which has no
/// table for creation records, under its ledger version, and no event. A
/// read-only read of it migrates nothing, so it stays as written.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn seed_store_that_predates_creation_records_for_test(path: &Path) -> Result<(), MobError> {
    let mut conn = Connection::open(path).map_err(se)?;
    let tx = conn.transaction().map_err(se)?;
    build_released_0_9_3_mob_schema(&tx).map_err(se)?;
    tx.execute_batch(
        "CREATE TABLE meerkat_schema (
             domain TEXT PRIMARY KEY,
             version INTEGER NOT NULL
         );
         INSERT INTO meerkat_schema VALUES ('mob', 11);",
    )
    .map_err(se)?;
    tx.commit().map_err(se)?;
    Ok(())
}

/// The mob most of [`seed_identity_census_rows_for_test`]'s rows belong to.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub const IDENTITY_CENSUS_TEST_MOB: &str = "census-mob";

/// The mob of [`seed_identity_census_rows_for_test`]'s last row.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub const IDENTITY_CENSUS_TEST_OTHER_MOB: &str = "other-mob";

/// Test-support seam: write the identity census's sample rows into the mob
/// store at `path`, creating the store when it is absent. Each row goes in
/// raw, as the SQLite store writes a row (its mob, its identity, no
/// declaration scope, session or lineage, and its record's JSON), one of
/// each shape the census tells apart:
///
/// - [`IDENTITY_CENSUS_TEST_MOB`]: five rows this build reads (a present
///   store-owned identity, one pending its host's preparation, an archived
///   one, a roster removal's tombstone and a store-owned removal's
///   tombstone), four it cannot read (a later schema version, a row stored
///   as text, a broken seal, and a row stored under another identity's key),
///   and two the census does not count (a host-adopted intent's row of
///   schema version 1, and a row that is not JSON);
/// - [`IDENTITY_CENSUS_TEST_OTHER_MOB`]: one present store-owned identity.
///
/// The census counts 9 rows of the first mob (1 archived, 2 tombstones, 4
/// unreadable) and 1 row of the second.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn seed_identity_census_rows_for_test(path: &Path) -> Result<(), MobError> {
    use crate::identity::{
        CreatedIdentityPresence, CreatedIdentityProvenance, CreatedIdentityRecord,
        CreatedIdentitySpec, IdentityChangeConsent, IdentityChangeRequester, IdentityEntered,
        IdentityPolicyOutcome, IdentityRemovalRecord,
    };
    use rusqlite::types::Value;

    const AT_MS: u64 = 1_762_200_000_000;

    fn sample_error(error: impl std::fmt::Display) -> MobError {
        MobError::from(MobStoreError::Internal(format!(
            "identity census sample row: {error}"
        )))
    }
    fn host() -> IdentityChangeRequester {
        IdentityChangeRequester::Host {
            surface: "host".to_string(),
        }
    }
    fn allow() -> IdentityChangeConsent {
        IdentityChangeConsent::Policy {
            outcome: IdentityPolicyOutcome::Allow,
        }
    }
    fn store_owned(
        mob: &str,
        name: &str,
        presence: CreatedIdentityPresence,
    ) -> Result<CreatedIdentityRecord, MobError> {
        CreatedIdentityRecord::with_spec(
            MobId::from(mob),
            CreatedIdentitySpec::new(name, "worker"),
            1,
            presence,
            CreatedIdentityProvenance::new(format!("create-{name}"), AT_MS),
        )
        .map_err(sample_error)
    }
    fn removal(operation: &str) -> IdentityRemovalRecord {
        IdentityRemovalRecord::new(operation, AT_MS, host(), allow())
    }
    fn to_json(record: &CreatedIdentityRecord) -> Result<serde_json::Value, MobError> {
        serde_json::to_value(record).map_err(sample_error)
    }
    fn blob(value: &serde_json::Value) -> Result<Value, MobError> {
        serde_json::to_vec(value)
            .map(Value::Blob)
            .map_err(sample_error)
    }

    let mob = IDENTITY_CENSUS_TEST_MOB;
    let present = || CreatedIdentityPresence::Present;
    let roster_tombstone = CreatedIdentityRecord::sealed(
        MobId::from(mob),
        AgentIdentity::from("roster-removed"),
        1,
        CreatedIdentityPresence::Removed,
        CreatedIdentityProvenance::entered(
            IdentityEntered::RosterRemoval,
            "remove-roster-removed",
            AT_MS,
            host(),
            allow(),
        ),
    )
    .and_then(|record| record.with_removal(removal("remove-roster-removed")))
    .map_err(sample_error)?;
    let store_tombstone = store_owned(mob, "store-removed", CreatedIdentityPresence::Removed)?
        .with_removal(removal("remove-store-removed"))
        .map_err(sample_error)?;
    let mut later_format = to_json(&store_owned(mob, "later-format", present())?)?;
    later_format["schema_version"] = serde_json::json!(3);
    let mut broken_seal = to_json(&store_owned(mob, "broken-seal", present())?)?;
    broken_seal["authority_digest"] = serde_json::json!(format!("sha256:{}", "0".repeat(64)));
    let as_text =
        serde_json::to_string(&store_owned(mob, "non-blob", present())?).map_err(sample_error)?;
    let rows = [
        (
            mob,
            "store-present",
            blob(&to_json(&store_owned(mob, "store-present", present())?)?)?,
        ),
        (
            mob,
            "store-pending",
            blob(&to_json(&store_owned(
                mob,
                "store-pending",
                CreatedIdentityPresence::PendingPreparation {
                    attempt: 0,
                    constructed: false,
                },
            )?)?)?,
        ),
        (
            mob,
            "store-archived",
            blob(&to_json(&store_owned(
                mob,
                "store-archived",
                CreatedIdentityPresence::Archived {
                    archived_session: Some(SessionId::new()),
                },
            )?)?)?,
        ),
        (mob, "roster-removed", blob(&to_json(&roster_tombstone)?)?),
        (mob, "store-removed", blob(&to_json(&store_tombstone)?)?),
        (mob, "later-format", blob(&later_format)?),
        (mob, "non-blob", Value::Text(as_text)),
        (mob, "broken-seal", blob(&broken_seal)?),
        // A row sealed for another identity than the key it is stored under.
        (
            mob,
            "key-mismatch",
            blob(&to_json(&store_owned(mob, "elsewhere", present())?)?)?,
        ),
        (
            mob,
            "host-adopted",
            Value::Blob(br#"{"schema_version":1,"mob_id":"census-mob"}"#.to_vec()),
        ),
        (mob, "not-json", Value::Blob(b"{not json".to_vec())),
        (
            IDENTITY_CENSUS_TEST_OTHER_MOB,
            "other-present",
            blob(&to_json(&store_owned(
                IDENTITY_CENSUS_TEST_OTHER_MOB,
                "other-present",
                present(),
            )?)?)?,
        ),
    ];
    let conn = open_connection(path)?;
    for (mob_id, identity, record) in rows {
        conn.execute(
            "INSERT INTO mob_identity_intents
                 (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json)
             VALUES (?1, ?2, NULL, NULL, NULL, ?3)",
            params![mob_id, identity, record],
        )
        .map_err(se)?;
    }
    Ok(())
}

/// Mob used by the test-only identity tool-choice census sample.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub const IDENTITY_TOOL_CHOICE_TEST_MOB: &str = "choice-mob";

/// Row shapes shared by the store and its two storage-doctor consumers.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityToolChoiceTestRow {
    NoChoice,
    Choice,
    IndividualChoice,
    ArchivedChoice,
    Tombstone,
    Unreadable,
}

/// Seed a disposable store with sealed identity rows, including an unknown
/// version of a choice if requested. Production builds do not export this.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn seed_identity_tool_choice_rows_for_test(
    path: &Path,
    rows: &[IdentityToolChoiceTestRow],
) -> Result<(), MobError> {
    use crate::identity::{
        CreatedIdentityPresence, CreatedIdentityProvenance, CreatedIdentityRecord,
        CreatedIdentitySpec, IdentityChangeConsent, IdentityChangeRequester, IdentityEntered,
        IdentityPolicyOutcome, IdentityRemovalRecord, IdentityToolFamily, IdentityToolOverrides,
        IdentityToolSwitch,
    };
    use IdentityToolChoiceTestRow as Row;

    const AT_MS: u64 = 1_762_200_000_000;
    let mob = MobId::from(IDENTITY_TOOL_CHOICE_TEST_MOB);
    let sample_error =
        |detail: String| MobStoreError::Internal(format!("tool choice fixture: {detail}"));
    let mut conn = open_connection(path)?;
    let tx = conn.transaction().map_err(se)?;
    for (index, row) in rows.iter().enumerate() {
        let name = format!("row-{index}");
        let record = match row {
            Row::Tombstone => {
                let requester = IdentityChangeRequester::Host {
                    surface: "host".into(),
                };
                let consent = IdentityChangeConsent::Policy {
                    outcome: IdentityPolicyOutcome::Allow,
                };
                let operation = format!("remove-{name}");
                CreatedIdentityRecord::sealed(
                    mob.clone(),
                    AgentIdentity::from(name.as_str()),
                    1,
                    CreatedIdentityPresence::Removed,
                    CreatedIdentityProvenance::entered(
                        IdentityEntered::RosterRemoval,
                        operation.clone(),
                        AT_MS,
                        requester.clone(),
                        consent.clone(),
                    ),
                )
                .and_then(|record| {
                    record.with_removal(IdentityRemovalRecord::new(
                        operation, AT_MS, requester, consent,
                    ))
                })
            }
            Row::NoChoice
            | Row::Choice
            | Row::IndividualChoice
            | Row::ArchivedChoice
            | Row::Unreadable => {
                let choice = match row {
                    Row::IndividualChoice => {
                        IdentityToolOverrides::default().with_tools(["datetime"])
                    }
                    Row::Choice | Row::Unreadable => IdentityToolOverrides::from_families([(
                        IdentityToolFamily::Shell,
                        IdentityToolSwitch::Enable,
                    )]),
                    Row::ArchivedChoice => IdentityToolOverrides::from_families([(
                        IdentityToolFamily::Memory,
                        IdentityToolSwitch::Enable,
                    )])
                    .with_tools(["datetime"]),
                    _ => IdentityToolOverrides::default(),
                };
                let presence = if *row == Row::ArchivedChoice {
                    CreatedIdentityPresence::Archived {
                        archived_session: Some(SessionId::new()),
                    }
                } else {
                    CreatedIdentityPresence::Present
                };
                CreatedIdentityRecord::with_spec(
                    mob.clone(),
                    CreatedIdentitySpec::new(name.as_str(), "worker").with_tool_overrides(choice),
                    1,
                    presence,
                    CreatedIdentityProvenance::new(format!("create-{name}"), AT_MS),
                )
            }
        }
        .map_err(|error| sample_error(error.to_string()))?;
        let mut stored = serde_json::to_value(record).map_err(|e| sample_error(e.to_string()))?;
        if *row == Row::Unreadable {
            stored["spec"]["tool_overrides"]["families"]["shell"] =
                serde_json::json!("unknown_switch");
        }
        tx.execute(
            "INSERT INTO mob_identity_intents (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json) VALUES (?1, ?2, NULL, NULL, NULL, ?3)",
            params![mob.as_str(), name, serde_json::to_vec(&stored).map_err(|e| sample_error(e.to_string()))?],
        ).map_err(se)?;
    }
    tx.commit().map_err(se)?;
    Ok(())
}

/// Test control: make a stored identity's tool choice unreadable by this build.
/// Refuse to create a row or a spec where neither existed.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn leave_identity_row_unreadable_for_test(
    path: &Path,
    mob_id: &str,
    identity: &str,
) -> Result<(), MobError> {
    fn row_error(error: impl std::fmt::Display) -> MobError {
        MobError::from(MobStoreError::Internal(format!(
            "unreadable identity fixture: {error}"
        )))
    }
    let mut conn = open_connection(path)?;
    let tx = conn.transaction().map_err(se)?;
    let bytes: Vec<u8> = tx.query_row(
        "SELECT record_json FROM mob_identity_intents WHERE mob_id = ?1 AND agent_identity = ?2",
        params![mob_id, identity], |row| row.get(0),
    ).map_err(se)?;
    let mut row: serde_json::Value = serde_json::from_slice(&bytes).map_err(row_error)?;
    let spec = row
        .get_mut("spec")
        .and_then(serde_json::Value::as_object_mut)
        .ok_or_else(|| row_error("no spec"))?;
    spec.insert(
        "tool_overrides".into(),
        serde_json::json!({"families": {"shell": "disable"}}),
    );
    tx.execute(
        "UPDATE mob_identity_intents SET record_json = ?3 WHERE mob_id = ?1 AND agent_identity = ?2",
        params![mob_id, identity, serde_json::to_vec(&row).map_err(row_error)?],
    ).map_err(se)?;
    tx.commit().map_err(se)?;
    Ok(())
}

/// How [`fail_next_owner_archive_cleanup_cleared_append_for_test`] fails the
/// append.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepAppendFaultForTest {
    /// The append fails and writes nothing.
    BeforeWrite,
    /// The append commits its record, and its acknowledgement is lost: the
    /// caller is answered an error.
    AfterWrite,
    /// [`Self::BeforeWrite`], and the next whole read of that store's
    /// journal (`replay_journal`) fails too.
    BeforeWriteReadBackFails,
    /// [`Self::AfterWrite`], and the next whole read of that store's
    /// journal (`replay_journal`) fails too.
    AfterWriteReadBackFails,
}

#[cfg(any(test, feature = "test-support"))]
impl KeepAppendFaultForTest {
    /// Whether the append writes nothing.
    fn before_write(self) -> bool {
        matches!(self, Self::BeforeWrite | Self::BeforeWriteReadBackFails)
    }

    /// Whether the next whole replay of the journal fails too.
    fn read_back_fails(self) -> bool {
        matches!(
            self,
            Self::BeforeWriteReadBackFails | Self::AfterWriteReadBackFails
        )
    }
}

/// Test-support seam: the next append of the keep's record
/// (`MobJournalRecordKind::MobOwnerArchiveCleanupCleared`)
/// for `mob_id` to a SQLite mob event store of this process fails as
/// `fault` says. The seam fires once, for that mob only.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn fail_next_owner_archive_cleanup_cleared_append_for_test(
    mob_id: &crate::ids::MobId,
    fault: KeepAppendFaultForTest,
) {
    keep_append_fault::arm(mob_id, fault);
}

/// The seam behind
/// [`fail_next_owner_archive_cleanup_cleared_append_for_test`].
#[cfg(any(test, feature = "test-support"))]
mod keep_append_fault {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

    use super::KeepAppendFaultForTest;
    use crate::ids::MobId;

    /// The store files whose next whole replay fails.
    fn failing_read_backs() -> MutexGuard<'static, BTreeSet<PathBuf>> {
        static ARMED: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
        ARMED
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Fail the next whole replay of the journal in the store at `path`.
    pub(super) fn arm_read_back_failure(path: &Path) {
        failing_read_backs().insert(path.to_path_buf());
    }

    /// Whether the next whole replay of the store at `path` fails,
    /// disarming it.
    pub(super) fn take_read_back_failure(path: &Path) -> bool {
        failing_read_backs().remove(path)
    }

    fn armed() -> MutexGuard<'static, BTreeMap<MobId, KeepAppendFaultForTest>> {
        static ARMED: OnceLock<Mutex<BTreeMap<MobId, KeepAppendFaultForTest>>> = OnceLock::new();
        ARMED
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn arm(mob_id: &MobId, fault: KeepAppendFaultForTest) {
        armed().insert(mob_id.clone(), fault);
    }

    /// The fault armed for this mob, disarming it.
    pub(super) fn take(mob_id: &MobId) -> Option<KeepAppendFaultForTest> {
        armed().remove(mob_id)
    }
}

/// Test-support seam: the next store operation that opens the mob database
/// at `path` read-only parks right after its connection opened, before its
/// first statement, until the returned park is released or dropped. Only a
/// store operation's blocking work parks (see `run_sqlite_task`), never an
/// observer catch-up. The seam fires once.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn park_next_store_read_for_test(path: &Path) -> ParkedStoreReadForTest {
    store_read_park::arm(path)
}

/// A store read armed by [`park_next_store_read_for_test`]. Dropping it lets
/// the read go on, and disarms the seam when no read reached it.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Debug)]
pub struct ParkedStoreReadForTest {
    key: PathBuf,
    id: u64,
    opened: Option<tokio::sync::oneshot::Receiver<()>>,
    release: StoreReadReleaseForTest,
}

#[cfg(any(test, feature = "test-support"))]
impl ParkedStoreReadForTest {
    /// Resolves once the parked read opened its connection: `true` then,
    /// `false` when this was awaited before.
    pub async fn opened(&mut self) -> bool {
        match self.opened.take() {
            Some(opened) => opened.await.is_ok(),
            None => false,
        }
    }

    /// A handle that lets the parked read go on from elsewhere.
    pub fn release_handle(&self) -> StoreReadReleaseForTest {
        self.release.clone()
    }

    /// Let the parked read go on; a read that reaches the seam later does
    /// not wait.
    pub fn release(&self) {
        self.release.release();
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Drop for ParkedStoreReadForTest {
    fn drop(&mut self) {
        self.release.release();
        store_read_park::disarm(&self.key, self.id);
    }
}

/// Lets a read parked by [`park_next_store_read_for_test`] go on.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct StoreReadReleaseForTest(std::sync::mpsc::Sender<()>);

#[cfg(any(test, feature = "test-support"))]
impl StoreReadReleaseForTest {
    /// Let the parked read go on. Releasing again does nothing.
    pub fn release(&self) {
        let _ = self.0.send(());
    }
}

/// The seam behind [`park_next_store_read_for_test`].
#[cfg(any(test, feature = "test-support"))]
mod store_read_park {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, mpsc};

    use super::{ParkedStoreReadForTest, StoreReadReleaseForTest};

    /// One armed park.
    struct Armed {
        id: u64,
        opened: tokio::sync::oneshot::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    fn armed() -> MutexGuard<'static, HashMap<PathBuf, Armed>> {
        static ARMED: OnceLock<Mutex<HashMap<PathBuf, Armed>>> = OnceLock::new();
        ARMED
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    thread_local! {
        /// Set while this thread runs a store operation's blocking work.
        static IN_STORE_OPERATION: Cell<bool> = const { Cell::new(false) };
    }

    /// Marks this thread as running a store operation's blocking work until
    /// dropped.
    pub(super) struct StoreOperation {
        outer: bool,
    }

    impl StoreOperation {
        pub(super) fn enter() -> Self {
            Self {
                outer: IN_STORE_OPERATION.with(|flag| flag.replace(true)),
            }
        }
    }

    impl Drop for StoreOperation {
        fn drop(&mut self) {
            IN_STORE_OPERATION.with(|flag| flag.set(self.outer));
        }
    }

    pub(super) fn arm(path: &Path) -> ParkedStoreReadForTest {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        // The stores open their database under its canonical path.
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let (opened_tx, opened_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        armed().insert(
            key.clone(),
            Armed {
                id,
                opened: opened_tx,
                release: release_rx,
            },
        );
        ParkedStoreReadForTest {
            key,
            id,
            opened: Some(opened_rx),
            release: StoreReadReleaseForTest(release_tx),
        }
    }

    pub(super) fn disarm(key: &Path, id: u64) {
        let mut parks = armed();
        if parks.get(key).is_some_and(|park| park.id == id) {
            parks.remove(key);
        }
    }

    /// Park a store operation's read of the armed database `path`, its
    /// connection open, until the park is released or dropped.
    pub(super) fn park_if_armed(path: &Path) {
        if !IN_STORE_OPERATION.with(Cell::get) {
            return;
        }
        let Some(park) = armed().remove(path) else {
            return;
        };
        let _ = park.opened.send(());
        let _ = park.release.recv();
    }
}

/// Test-support seam: the next write door of the store that opens the
/// database at `path` ([`open_connection`], [`open_existing_connection`])
/// waits BEFORE its open until the returned hold is released or dropped. A
/// row holds a store operation's blocking work there, to change what the
/// door will find or to watch who waits for that work. The seam fires
/// once.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn hold_next_store_open_for_test(path: &Path) -> HeldStoreOpenForTest {
    store_open_hold::arm(path)
}

#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use store_open_hold::HeldStoreOpen as HeldStoreOpenForTest;

/// The seam behind [`hold_next_store_open_for_test`].
#[cfg(any(test, feature = "test-support"))]
mod store_open_hold {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError, mpsc};

    /// One armed hold.
    struct Armed {
        reached: tokio::sync::oneshot::Sender<()>,
        release: mpsc::Receiver<()>,
    }

    fn armed() -> MutexGuard<'static, HashMap<PathBuf, Armed>> {
        static ARMED: OnceLock<Mutex<HashMap<PathBuf, Armed>>> = OnceLock::new();
        ARMED
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A hold armed by `hold_next_store_open_for_test`. Dropping it lets the
    /// held door go on, and disarms the seam when no door reached it.
    #[derive(Debug)]
    pub struct HeldStoreOpen {
        key: PathBuf,
        reached: Option<tokio::sync::oneshot::Receiver<()>>,
        release: mpsc::Sender<()>,
    }

    impl HeldStoreOpen {
        /// Resolves once a door reached the hold: `true` then, `false` when
        /// this was awaited before.
        pub async fn reached(&mut self) -> bool {
            match self.reached.take() {
                Some(reached) => reached.await.is_ok(),
                None => false,
            }
        }

        /// Let the held door go on. Releasing again does nothing.
        pub fn release(&self) {
            let _ = self.release.send(());
        }
    }

    impl Drop for HeldStoreOpen {
        fn drop(&mut self) {
            self.release();
            armed().remove(&self.key);
        }
    }

    /// Arm the hold for the database at `path`, which stands: the stores
    /// open their database under its canonical path.
    pub(super) fn arm(path: &Path) -> HeldStoreOpen {
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        armed().insert(
            key.clone(),
            Armed {
                reached: reached_tx,
                release: release_rx,
            },
        );
        HeldStoreOpen {
            key,
            reached: Some(reached_rx),
            release: release_tx,
        }
    }

    /// Hold a write door of the armed database `path` before its open,
    /// until the hold is released or dropped.
    pub(super) fn hold_if_armed(path: &Path) {
        let Some(hold) = armed().remove(path) else {
            return;
        };
        let _ = hold.reached.send(());
        let _ = hold.release.recv();
    }
}

/// The store's own instance marker, written once and read at every open of
/// the store ([`SqliteMobStores::open`]). Its statements are the door's: a
/// database another connection holds for writing answers busy here, and
/// that answer is typed ([`engine_error`]).
fn initialize_identity_store_instance(conn: &Connection) -> Result<String, MobStoreError> {
    let candidate = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT OR IGNORE INTO mob_identity_store_meta (key, value) VALUES (?1, ?2)",
        params![IDENTITY_STORE_INSTANCE_KEY, candidate],
    )
    .map_err(engine_error)?;
    conn.query_row(
        "SELECT value FROM mob_identity_store_meta WHERE key = ?1",
        params![IDENTITY_STORE_INSTANCE_KEY],
        |row| row.get(0),
    )
    .map_err(engine_error)
}

/// The store's instance marker as `conn` reads it.
fn read_identity_store_instance(conn: &Connection) -> Result<String, rusqlite::Error> {
    conn.query_row(
        "SELECT value FROM mob_identity_store_meta WHERE key = ?1",
        params![IDENTITY_STORE_INSTANCE_KEY],
        |row| row.get(0),
    )
}

/// The marker read failed for a reason that lasts, or inside a write.
fn identity_instance_marker_unreadable(error: &rusqlite::Error) -> MobStoreError {
    MobStoreError::ReadFailed(format!(
        "identity store instance marker is unavailable: {error}"
    ))
}

fn identity_store_replaced() -> MobStoreError {
    identity_authority_blocked(
        None,
        "identity store database was replaced while this store handle was live",
    )
}

fn verify_identity_store_instance(
    conn: &Connection,
    expected_store_instance_id: &str,
) -> Result<(), MobStoreError> {
    let actual = read_identity_store_instance(conn)
        .map_err(|error| identity_instance_marker_unreadable(&error))?;
    if actual != expected_store_instance_id {
        return Err(identity_store_replaced());
    }
    Ok(())
}

/// The identity store's door for a read: the read-only door, then the
/// store's instance marker, which is the read's first statement.
///
/// A door that could not be opened, or a marker that could not be read,
/// because the database is busy or locked answers the typed
/// [`MobStoreError::Unavailable`], as the store's other doors do. Every
/// other failure keeps the identity store's own answer.
fn open_existing_identity_read_connection(
    path: &Path,
    expected_store_instance_id: &str,
) -> Result<Connection, MobStoreError> {
    let conn = open_existing_read_connection(path).map_err(|error| match error {
        unavailable @ MobStoreError::Unavailable(_) => unavailable,
        error => {
            MobStoreError::ReadFailed(format!("identity store database is unavailable: {error}"))
        }
    })?;
    let actual = read_identity_store_instance(&conn).map_err(|error| {
        if meerkat_sqlite::is_busy_or_locked(&error) {
            engine_error(error)
        } else {
            identity_instance_marker_unreadable(&error)
        }
    })?;
    if actual != expected_store_instance_id {
        return Err(identity_store_replaced());
    }
    Ok(conn)
}

/// The identity store's door for a write: the operation guard of the
/// maintenance fence and a connection that never creates the database.
///
/// A door that could not be opened for a reason that passes by itself
/// answers the typed [`MobStoreError::Unavailable`] ([`door_error`]):
/// nothing was written. Every other failure of the door keeps its answer,
/// and a write that fails after its open answers as before.
fn open_existing_identity_write_connection(
    path: &Path,
    _expected_store_instance_id: &str,
) -> Result<MobConn, MobStoreError> {
    let guard = meerkat_sqlite::OperationGuard::for_database(path).map_err(door_error)?;
    let conn = meerkat_sqlite::open_with(
        path,
        meerkat_sqlite::ConnectionProfile::Primary { create: false },
        door_options(
            path,
            meerkat_sqlite::OpenOptions {
                // Identity authority lives in the mob database: a future
                // file is refused before the profile's WAL conversion.
                schema_preflight: &[&MOB_DOMAIN],
                ..meerkat_sqlite::OpenOptions::default()
            },
        ),
    )
    .map_err(|error| {
        if passes_by_itself(&error) {
            door_error(error)
        } else {
            MobStoreError::WriteFailed(format!("identity store database is unavailable: {error}"))
        }
    })?;
    Ok(MobConn {
        conn,
        _guard: guard,
    })
}

fn begin_identity_immediate<'connection>(
    conn: &'connection mut Connection,
    expected_store_instance_id: &str,
) -> Result<Transaction<'connection>, MobStoreError> {
    let tx = begin_immediate(conn)?;
    // Verify inside the same writer transaction that will sample the lease
    // clock and perform the mutation. A replaced database can never restart
    // epoch or idempotency authority through this handle.
    verify_identity_store_instance(&tx, expected_store_instance_id)?;
    Ok(tx)
}

fn begin_immediate(conn: &mut Connection) -> Result<Transaction<'_>, MobStoreError> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(se)
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn latest_event_cursor_sync(path: &Path) -> Result<u64, MobStoreError> {
    let conn = open_existing_read_connection(path)?;
    latest_event_cursor_from_connection(&conn)
}

/// The journal's latest cursor as `conn` sees it: 0 for a journal that
/// holds no event.
fn latest_event_cursor_from_connection(conn: &Connection) -> Result<u64, MobStoreError> {
    let cursor: Option<i64> = conn
        .query_row("SELECT MAX(cursor) FROM mob_events", [], |row| row.get(0))
        .optional()
        .map_err(engine_error)?
        .flatten();
    Ok(cursor.map_or(0, i64_to_cursor))
}

fn poll_events_sync(
    path: &Path,
    after_cursor: u64,
    limit: usize,
) -> Result<Vec<MobEvent>, MobStoreError> {
    let conn = open_existing_read_connection(path)?;
    poll_events_from_connection(&conn, after_cursor, limit)
}

/// The whole journal in one pass: its events and its records, each in
/// cursor order. Every row must decode; the error of one that does not
/// names its cursor.
fn replay_journal_sync(path: &Path) -> Result<MobJournal, MobStoreError> {
    let conn = open_existing_read_connection(path)?;
    query_journal_with(&conn, engine_error)
}

/// Borrow the BLOB only until the next SQLite step. Keep the same type
/// check and column error as reading the payload into a `Vec<u8>`.
fn journal_columns<'a>(row: &'a rusqlite::Row<'_>) -> rusqlite::Result<(i64, &'a [u8])> {
    let cursor = row.get(0)?;
    let payload = row.get_ref(1)?;
    match payload {
        rusqlite::types::ValueRef::Blob(bytes) => Ok((cursor, bytes)),
        other => Err(rusqlite::Error::InvalidColumnType(
            1,
            row.as_ref().column_name(1)?.into(),
            other.data_type(),
        )),
    }
}

/// Decode one stored journal row, with a store read's error.
fn decode_journal_row(bytes: &[u8]) -> Result<StoredJournalRow, MobStoreError> {
    decode_stored_journal_row(bytes)
        .map_err(|error| MobStoreError::Serialization(error.to_string()))
}

/// Decode the stored journal row at `cursor`, with a store read's error
/// that names the row: the decode's own text first, as
/// [`decode_journal_row`] answers it, and then the row's cursor. A read of
/// the whole journal that one row stops says which row it was, so a start
/// that fails on a journal, or keeps a mob aside for it, carries the row in
/// its cause.
fn decode_journal_row_at(cursor: i64, bytes: &[u8]) -> Result<StoredJournalRow, MobStoreError> {
    decode_stored_journal_row(bytes).map_err(|error| {
        MobStoreError::Serialization(format!("{error} (journal row at cursor {cursor})"))
    })
}

/// Decode one stored journal row for a read that answers events: `None`
/// for a host's record, which is in the journal and is not an event. A row
/// that does not decode fails the read, as before.
fn decode_event_row(bytes: &[u8]) -> Result<Option<MobEvent>, MobStoreError> {
    Ok(match decode_journal_row(bytes)? {
        StoredJournalRow::Event(event) => Some(event),
        StoredJournalRow::Record(_) => None,
    })
}

/// [`decode_event_row`] for the row at `cursor`: a row that does not decode
/// fails the read with an error that names its cursor
/// ([`decode_journal_row_at`]).
fn decode_event_row_at(cursor: i64, bytes: &[u8]) -> Result<Option<MobEvent>, MobStoreError> {
    Ok(match decode_journal_row_at(cursor, bytes)? {
        StoredJournalRow::Event(event) => Some(event),
        StoredJournalRow::Record(_) => None,
    })
}

/// The events after `after_cursor`, up to `limit` of them. The limit counts
/// events: a host's record in the range is passed over and the read goes on
/// until it has `limit` events or the journal ends, so a page shorter than
/// the limit means no further event.
fn poll_events_from_connection(
    conn: &Connection,
    after_cursor: u64,
    limit: usize,
) -> Result<Vec<MobEvent>, MobStoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT cursor, event_json FROM mob_events WHERE cursor > ?1 ORDER BY cursor LIMIT ?2",
        )
        .map_err(engine_error)?;
    let mut result = Vec::new();
    let mut after = cursor_to_i64(after_cursor)?;
    while result.len() < limit {
        let wanted = limit - result.len();
        let rows = stmt
            .query_map(
                params![
                    after,
                    i64::try_from(wanted).map_err(|_| se("limit exceeds i64::MAX"))?
                ],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .map_err(engine_error)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(engine_error)?;
        let read = rows.len();
        for (cursor, bytes) in rows {
            after = cursor;
            if let Some(event) = decode_event_row_at(cursor, &bytes)? {
                result.push(event);
            }
        }
        if read < wanted {
            break;
        }
    }
    Ok(result)
}

fn load_run_bytes(tx: &Transaction<'_>, key: &str) -> Result<Option<Vec<u8>>, MobStoreError> {
    tx.query_row(
        "SELECT run_json FROM mob_runs WHERE run_id = ?1",
        params![key],
        |row| row.get(0),
    )
    .optional()
    .map_err(se)
}

fn write_run_json(tx: &Transaction<'_>, key: &str, run: &MobRun) -> Result<(), MobStoreError> {
    let encoded = encode_json(run)?;
    tx.execute(
        "UPDATE mob_runs SET run_json = ?1 WHERE run_id = ?2",
        params![encoded, key],
    )
    .map_err(se)?;
    Ok(())
}

/// Which mob the stored run record under `run_key` belongs to, read without
/// decoding the record: every other member of the document is skipped, not
/// built. A record that does not say fails the read and is named. No run
/// list can tell whose run it is then, and leaving it out could lose a run.
fn stored_run_owner(run_key: &str, bytes: &[u8]) -> Result<MobId, MobStoreError> {
    #[derive(serde::Deserialize)]
    struct StoredRunOwner {
        mob_id: MobId,
    }
    serde_json::from_slice::<StoredRunOwner>(bytes)
        .map(|owner| owner.mob_id)
        .map_err(|error| {
            MobStoreError::Serialization(format!(
                "run record '{run_key}' cannot be read, and neither can the mob it belongs \
                 to: {error}"
            ))
        })
}

fn append_loop_iteration_ledger_if_absent(run: &mut MobRun, entry: LoopIterationLedgerEntry) {
    if !run.loop_iteration_ledger.iter().any(|existing| {
        existing.loop_instance_id == entry.loop_instance_id
            && existing.iteration == entry.iteration
            && existing.frame_id == entry.frame_id
    }) {
        run.loop_iteration_ledger.push(entry);
    }
}

/// Run one store operation's SQLite work on a blocking thread.
///
/// `owner` is the observer owner of the calling store
/// ([`ObserverOwningStore::observer_owner`]), `None` only for a standalone
/// database, which has no observer. The blocking work keeps it until the
/// work has returned and its connection is closed. Cancelling the future
/// that awaits this (an aborted task) leaves blocking work that already
/// started running, so the work itself must own the observer: while it runs,
/// [`SqliteMobStores::drain_observers`] refuses as for any other live owner,
/// and a drain that settles, the removal of the database after it, and a
/// new database created under the same path can never meet the work's
/// connection.
async fn run_sqlite_task<T>(
    owner: Option<Arc<SqliteMobEventBus>>,
    task: impl FnOnce() -> Result<T, MobStoreError> + Send + 'static,
) -> Result<T, MobStoreError>
where
    T: Send + 'static,
{
    spawn_store_work(move || {
        #[cfg(any(test, feature = "test-support"))]
        let _store_operation = store_read_park::StoreOperation::enter();
        let result = task();
        // The work returned and closed its connection: only now does this
        // operation stop owning the observer.
        drop(owner);
        result
    })
    .await
    .map_err(|error| MobStoreError::Internal(format!("sqlite task join failed: {error}")))?
}

/// A store whose operations run their SQLite work through
/// [`run_sqlite_task`].
trait ObserverOwningStore {
    /// The observer owner this store holds, cloned for one operation's
    /// blocking work; `None` for a standalone database, which has no
    /// observer.
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>>;
}

// ---------------------------------------------------------------------------
// SqliteMobStores — unified handle (stores only the path)
// ---------------------------------------------------------------------------

/// One observer per canonical database path in this process. The registry
/// holds observers weakly: it never keeps one alive.
static SQLITE_EVENT_BUSES: OnceLock<Mutex<HashMap<PathBuf, Weak<SqliteMobEventCatchUp>>>> =
    OnceLock::new();

fn sqlite_event_buses() -> &'static Mutex<HashMap<PathBuf, Weak<SqliteMobEventCatchUp>>> {
    SQLITE_EVENT_BUSES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sqlite_event_bus_for_path(path: PathBuf) -> Result<Arc<SqliteMobEventBus>, MobStoreError> {
    let (bus, returned_workers) = attach_sqlite_event_bus(path)?;
    // Watch workers of this observer that already returned: joining them,
    // outside every lock, never waits.
    for mut watch in returned_workers {
        let _ = watch.stop_and_join();
    }
    Ok(bus)
}

fn attach_sqlite_event_bus(
    path: PathBuf,
) -> Result<(Arc<SqliteMobEventBus>, Vec<SqliteChangeWatch>), MobStoreError> {
    let mut buses = lock_unpoisoned(sqlite_event_buses());
    if let Some(catch_up) = buses.get(&path).and_then(Weak::upgrade) {
        if let Some(bus) = catch_up.live_owner() {
            return Ok((bus, Vec::new()));
        }
        if !catch_up.is_closed() {
            // The last owner dropped while a watch worker may still be
            // finishing a tick: keep this observer (its cursor, subscribers
            // and the worker's join custody) and attach a new owner to it.
            return Ok(SqliteMobEventBus::attach(catch_up));
        }
        // An observer drain closed this one: attach a replacement instead of
        // reopening a drained observer.
    }

    let catch_up = Arc::new(SqliteMobEventCatchUp::new(path.clone())?);
    buses.insert(path, Arc::downgrade(&catch_up));
    Ok(SqliteMobEventBus::attach(catch_up))
}

/// A logical owner of one database's event observer: what stores, storage
/// bundles and handles hold, and each store operation's blocking work until
/// it returns ([`run_sqlite_task`]).
///
/// Ownership graph: owners hold the [`SqliteMobEventCatchUp`] strongly, and so
/// does each watch worker's tick closure for the life of its thread; the
/// catch-up state holds the join custody of its watches; the registry holds
/// it weakly. No worker ever holds an owner, so an owner is never dropped on
/// a worker thread, and `Arc::strong_count` of the owner counts owner handles
/// and running store operations only. Dropping the last owner requests its
/// watch's stop and never blocks: the catch-up state, and with it the
/// joinable worker, stays reachable until the worker returns.
struct SqliteMobEventBus {
    catch_up: Arc<SqliteMobEventCatchUp>,
    /// Stops this owner's own watch; never joins.
    watch_stop: Option<SqliteWatchStopHandle>,
    definition_resume_gate: Arc<tokio::sync::RwLock<()>>,
}

impl std::fmt::Debug for SqliteMobEventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteMobEventBus")
            .field("path", &self.catch_up.path)
            .finish()
    }
}

impl SqliteMobEventBus {
    /// A new owner of `catch_up` with its own watch, plus watches of this
    /// observer whose workers already returned (the caller joins them outside
    /// every lock). Called under the registry lock: starting the watch never
    /// waits for its notification registration, which runs on a thread of its
    /// own.
    fn attach(catch_up: Arc<SqliteMobEventCatchUp>) -> (Arc<Self>, Vec<SqliteChangeWatch>) {
        let (watch_stop, returned_workers) = catch_up.start_external_watch();
        let bus = Arc::new(Self {
            catch_up,
            watch_stop,
            definition_resume_gate: Arc::new(tokio::sync::RwLock::new(())),
        });
        *lock_unpoisoned(&bus.catch_up.owner) = Arc::downgrade(&bus);
        (bus, returned_workers)
    }

    fn subscribe(&self) -> super::MobEventReceiver {
        self.catch_up.event_tx.subscribe()
    }

    fn publish_committed(&self, event: MobEvent) {
        self.catch_up
            .publish_committed_batch(std::slice::from_ref(&event));
    }

    fn publish_committed_batch(&self, events: &[MobEvent]) {
        self.catch_up.publish_committed_batch(events);
    }
}

impl Drop for SqliteMobEventBus {
    fn drop(&mut self) {
        // The last logical owner is gone: ask its watch worker to return. The
        // worker's join custody stays with the catch-up state.
        if let Some(watch_stop) = &self.watch_stop {
            watch_stop.request_stop();
        }
    }
}

/// The catch-up state of one database's event observer: what a watch
/// worker's tick closure holds. See [`SqliteMobEventBus`] for the ownership
/// graph.
struct SqliteMobEventCatchUp {
    path: PathBuf,
    event_tx: broadcast::Sender<MobEvent>,
    latest_broadcast_cursor: Mutex<u64>,
    /// Serializes catch-up reads; an observer drain waits on it for the one
    /// in flight.
    catch_up_lock: Mutex<()>,
    /// Set by an observer drain under the registry lock: no owner attaches
    /// to this state again and no catch-up opens the database again.
    closed: AtomicBool,
    /// The current logical owner, if one is alive.
    owner: Mutex<Weak<SqliteMobEventBus>>,
    /// Join custody of every watch started for this state and not joined.
    custody: Mutex<WatchCustody>,
    #[cfg(test)]
    test_hooks: Mutex<CatchUpTestHooks>,
}

/// Join custody of one observer's watches.
#[derive(Default)]
struct WatchCustody {
    /// Watches no drain has taken.
    watches: Vec<SqliteChangeWatch>,
    /// Worker threads of watches a drain has taken and is still joining. They
    /// stay visible here, so a drain running on one of those threads knows it
    /// must neither wait nor join.
    joining: Vec<std::thread::ThreadId>,
}

/// One-shot test seams, each taken by the first event that reaches it.
#[cfg(test)]
#[derive(Default)]
struct CatchUpTestHooks {
    /// Runs on a watch worker at the start of a tick, outside every lock,
    /// with the tick's kind.
    tick: Option<Box<dyn FnOnce(SqliteWatchTick) + Send>>,
    /// Runs inside a catch-up, under the catch-up lock, after the existence
    /// precheck.
    in_catch_up: Option<Box<dyn FnOnce(&Path) + Send>>,
    /// Signalled when an observer drain has closed this state.
    drain_closed: Option<std::sync::mpsc::Sender<()>>,
    /// Signalled when an observer drain off the watch workers has taken the
    /// watches into its join custody, before it waits for a catch-up.
    custody_taken: Option<std::sync::mpsc::Sender<()>>,
}

impl SqliteMobEventCatchUp {
    fn new(path: PathBuf) -> Result<Self, MobStoreError> {
        let latest_cursor = latest_event_cursor_sync(&path)?;
        let (event_tx, _event_rx) = broadcast::channel(EVENT_SUBSCRIPTION_CHANNEL_CAPACITY);
        Ok(Self {
            path,
            event_tx,
            latest_broadcast_cursor: Mutex::new(latest_cursor),
            catch_up_lock: Mutex::new(()),
            closed: AtomicBool::new(false),
            owner: Mutex::new(Weak::new()),
            custody: Mutex::new(WatchCustody::default()),
            #[cfg(test)]
            test_hooks: Mutex::new(CatchUpTestHooks::default()),
        })
    }

    fn live_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        lock_unpoisoned(&self.owner).upgrade()
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn publish_committed_batch(&self, events: &[MobEvent]) {
        let current_cursor = *lock_unpoisoned(&self.latest_broadcast_cursor);
        let mut expected_cursor = current_cursor.saturating_add(1);
        let mut has_gap = false;
        for event in events.iter().filter(|event| event.cursor > current_cursor) {
            if event.cursor > expected_cursor {
                has_gap = true;
                break;
            }
            expected_cursor = event.cursor.saturating_add(1);
        }
        if has_gap {
            if let Err(error) = self.publish_available_from_storage() {
                tracing::warn!(
                    error = %error,
                    path = %self.path.display(),
                    "sqlite mob event gap catch-up failed before direct publish",
                );
            }
        }
        self.publish_committed_batch_unchecked(events);
    }

    fn publish_committed_batch_unchecked(&self, events: &[MobEvent]) {
        let mut cursor = lock_unpoisoned(&self.latest_broadcast_cursor);
        for event in events {
            if event.cursor <= *cursor {
                continue;
            }
            *cursor = event.cursor;
            let _ = self.event_tx.send(event.clone());
        }
    }

    fn publish_available_from_storage(&self) -> Result<(), MobStoreError> {
        let _catch_up_guard = lock_unpoisoned(&self.catch_up_lock);
        if self.is_closed() {
            // An observer drain closed this observer: no catch-up opens the
            // database again.
            return Ok(());
        }
        if !self.path.try_exists().map_err(se)? {
            // A successful mob destroy removes the SQLite database while
            // existing handle clones may still keep this event bus alive. The
            // watcher can wake on that delete event; avoid reopening the path,
            // because opening SQLite would create a fresh empty database.
            return Ok(());
        }
        #[cfg(test)]
        self.run_in_catch_up_test_hook();
        loop {
            if self.is_closed() {
                return Ok(());
            }
            let after_cursor = *lock_unpoisoned(&self.latest_broadcast_cursor);
            let batch = match poll_events_sync(&self.path, after_cursor, EVENT_WATCH_CATCH_UP_LIMIT)
            {
                Ok(batch) => batch,
                Err(error) => {
                    if !self.path.try_exists().map_err(se)? {
                        // The file disappeared after the preflight existence
                        // check. This is normal terminal destroy, and the
                        // no-create reader guarantees catch-up cannot resurrect
                        // the database in this window.
                        return Ok(());
                    }
                    return Err(error);
                }
            };
            if batch.is_empty() {
                return Ok(());
            }
            let is_complete = batch.len() < EVENT_WATCH_CATCH_UP_LIMIT;
            self.publish_committed_batch_unchecked(&batch);
            if is_complete {
                return Ok(());
            }
        }
    }

    /// Start a watch whose ticks catch this state up and keep its join
    /// custody. Returns the handle that stops it, and the watches whose
    /// workers already returned, taken out of custody for the caller to join
    /// outside every lock.
    fn start_external_watch(
        self: &Arc<Self>,
    ) -> (Option<SqliteWatchStopHandle>, Vec<SqliteChangeWatch>) {
        let catch_up = Arc::clone(self);
        let watch = meerkat_sqlite::watch::start_sqlite_change_watch(
            &self.path,
            "sqlite-mob-event-watch",
            Duration::from_millis(EVENT_WATCH_SAFETY_SWEEP_MS),
            move |tick| {
                #[cfg(test)]
                catch_up.run_tick_test_hook(tick);
                if tick == SqliteWatchTick::Sweep && catch_up.event_tx.receiver_count() == 0 {
                    return SqliteWatchControl::Handled;
                }
                match catch_up.publish_available_from_storage() {
                    Ok(()) => SqliteWatchControl::Handled,
                    Err(error) => {
                        tracing::warn!(
                            error = %error,
                            path = %catch_up.path.display(),
                            "sqlite mob event watch catch-up failed",
                        );
                        SqliteWatchControl::Failed
                    }
                }
            },
        );
        match watch {
            Ok(watch) => {
                let watch_stop = watch.stop_handle();
                let mut custody = lock_unpoisoned(&self.custody);
                // A worker that already returned runs no tick again; its
                // watch leaves custody here so its notifications stop too.
                let (returned_workers, running): (Vec<_>, Vec<_>) =
                    std::mem::take(&mut custody.watches)
                        .into_iter()
                        .partition(SqliteChangeWatch::is_finished);
                custody.watches = running;
                custody.watches.push(watch);
                (Some(watch_stop), returned_workers)
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    path = %self.path.display(),
                    "failed to start the sqlite mob event watch",
                );
                (None, Vec::new())
            }
        }
    }

    /// Drain this closed observer: wait out an in-flight catch-up, then join
    /// every watch worker it can. Holds no registry, catch-up or custody lock
    /// across a wait or a join, and never waits on a watch worker thread.
    fn drain(&self, key: &Path) -> SqliteMobObserverDrainReport {
        #[cfg(test)]
        self.signal_drain_closed_test_hook();
        let mut report = SqliteMobObserverDrainReport {
            catch_up_settled: false,
            joined_workers: 0,
            panicked_workers: 0,
            unjoined_workers: 0,
            joining_elsewhere: 0,
            replacement_registered: false,
            retained_registrations: 0,
        };
        let current = std::thread::current().id();
        let taken = {
            let mut custody = lock_unpoisoned(&self.custody);
            report.joining_elsewhere = custody.joining.len();
            if custody.joining.contains(&current)
                || custody
                    .watches
                    .iter()
                    .any(SqliteChangeWatch::on_worker_thread)
            {
                // This thread is a watch worker, one in custody or one another
                // drain is joining. It may be inside a catch-up that holds the
                // lock, and a thread cannot join itself, so waiting or joining
                // here could deadlock. Request every stop and leave the
                // custody where it is, for a drain from another thread.
                for watch in &custody.watches {
                    watch.request_stop();
                }
                report.unjoined_workers = custody.watches.len();
                report.retained_registrations = custody
                    .watches
                    .iter()
                    .filter(|watch| watch.registration() == SqliteWatchRegistration::Pending)
                    .count();
                None
            } else {
                let watches = std::mem::take(&mut custody.watches);
                custody.joining.extend(
                    watches
                        .iter()
                        .filter_map(SqliteChangeWatch::worker_thread_id),
                );
                Some(watches)
            }
        };
        if let Some(watches) = taken {
            #[cfg(test)]
            self.signal_custody_taken_test_hook();
            // Every later catch-up sees `closed`; this waits out the one in
            // flight, whose read connection closes inside the lock.
            drop(lock_unpoisoned(&self.catch_up_lock));
            report.catch_up_settled = true;
            for mut watch in watches {
                let worker = watch.worker_thread_id();
                let outcome = watch.stop_and_join();
                if watch.registration() == SqliteWatchRegistration::Pending {
                    // Its thread outlives this drain: with the watch, or with
                    // the process once the watch is dropped below.
                    report.retained_registrations += 1;
                }
                let mut custody = lock_unpoisoned(&self.custody);
                if let Some(worker) = worker
                    && let Some(index) = custody.joining.iter().position(|id| *id == worker)
                {
                    custody.joining.swap_remove(index);
                }
                match outcome {
                    SqliteWatchJoin::Joined => report.joined_workers += 1,
                    SqliteWatchJoin::JoinedAfterPanic => {
                        report.joined_workers += 1;
                        report.panicked_workers += 1;
                    }
                    // Unreachable off the worker threads; the custody stays
                    // all the same.
                    SqliteWatchJoin::UnjoinedOnWorkerThread => {
                        report.unjoined_workers += 1;
                        custody.watches.push(watch);
                    }
                }
            }
        }
        report.replacement_registered = lock_unpoisoned(sqlite_event_buses())
            .get(key)
            .and_then(Weak::upgrade)
            .is_some_and(|registered| !std::ptr::eq(Arc::as_ptr(&registered), self));
        report
    }
}

#[cfg(test)]
impl SqliteMobEventCatchUp {
    fn run_tick_test_hook(&self, tick: SqliteWatchTick) {
        let hook = lock_unpoisoned(&self.test_hooks).tick.take();
        if let Some(hook) = hook {
            hook(tick);
        }
    }

    fn run_in_catch_up_test_hook(&self) {
        let hook = lock_unpoisoned(&self.test_hooks).in_catch_up.take();
        if let Some(hook) = hook {
            hook(&self.path);
        }
    }

    fn signal_drain_closed_test_hook(&self) {
        let signal = lock_unpoisoned(&self.test_hooks).drain_closed.take();
        if let Some(signal) = signal {
            let _ = signal.send(());
        }
    }

    fn signal_custody_taken_test_hook(&self) {
        let signal = lock_unpoisoned(&self.test_hooks).custody_taken.take();
        if let Some(signal) = signal {
            let _ = signal.send(());
        }
    }
}

/// What [`SqliteMobStores::drain_observers`] did for one database path in this
/// process.
///
/// Its scope is the path's event observer: the cross-process change watch,
/// its worker threads, and its catch-up reads. Store operations of this
/// process are inside it through ownership: a store operation owns the
/// observer until its blocking work has returned with its connection closed,
/// also once the future awaiting it was cancelled, so a drain that was not
/// refused leaves none of them running on the database. Outside it stay
/// other processes, openers that attach a new observer later, and the work
/// that opens the file by path without a store: the identity runtime write
/// fence a member runtime's writes go through
/// (`MobIdentityStore::prepare_runtime_write_fence`) and
/// `MobStorage::read_member_binding_history`. So on its own it is never a
/// statement that the database or its directory may be deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum SqliteMobObserverDrain {
    /// No observer state was live in this process under the path's resolved
    /// identity (its canonical path, or the exact registered key when the
    /// path no longer resolves). A watch worker releases that state only as
    /// it returns, so none can still run a tick; such a worker was never
    /// joined. A notification registration of its watches that the
    /// operating system still holds stays with the process
    /// ([`meerkat_sqlite::watch::retained_registrations`]).
    NotFound,
    /// The observer was found and closed: from then on no owner attaches to
    /// it and no catch-up of it opens the database. The report says what was
    /// waited for and joined, and what was not.
    Closed(SqliteMobObserverDrainReport),
}

/// What a drain of a found observer settled, and what it left open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteMobObserverDrainReport {
    /// The drain waited out any catch-up read in flight, from any thread.
    /// False when the drain ran on a watch worker thread, where it cannot
    /// wait.
    pub catch_up_settled: bool,
    /// Watch workers this drain joined after they returned, including those
    /// whose tick panicked.
    pub joined_workers: usize,
    /// Of `joined_workers`, those whose tick panicked.
    pub panicked_workers: usize,
    /// Workers this drain did not join because it ran on a watch worker
    /// thread. Their stop is requested and their join custody stays with
    /// the observer; a drain from another thread joins them.
    pub unjoined_workers: usize,
    /// Workers a concurrent drain had already taken and was still joining.
    /// A drain on one of those workers' threads returns at once with
    /// `catch_up_settled` false.
    pub joining_elsewhere: usize,
    /// A different observer was registered for the path when the drain
    /// finished: an opener attached after this drain closed the old one.
    /// This drain does not cover it.
    pub replacement_registered: bool,
    /// Notification registrations of this observer's watches still running
    /// when the drain stopped those watches. The operating system can hold a
    /// registration without bound and nothing can interrupt it, so the stop
    /// cancels it instead: its thread discards its result when the platform
    /// call returns, and until then stays in custody, with its watch or, once
    /// the watch is gone, with the process
    /// ([`meerkat_sqlite::watch::retained_registrations`]). It never reads or
    /// writes the database.
    pub retained_registrations: usize,
}

/// Why [`SqliteMobStores::drain_observers`] refused. A refusal closes, stops
/// and drains nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SqliteMobObserverDrainRefused {
    /// Logical owners of the observer are alive in this process: stores,
    /// storage bundles, handles or runtimes opened on the path, including
    /// read-only use, and store operations whose blocking work still runs,
    /// also once the caller awaiting it was cancelled. They keep observing,
    /// or keep a connection to the database open.
    #[error("{owner_handles} owner handle(s) still observe this mob database")]
    OtherOwners {
        /// Live owner handles at the time of the refusal.
        owner_handles: usize,
    },
    /// The path could not be resolved to the canonical identity observers
    /// are registered under, and it is not itself a registered key. Whether
    /// an observer of that database is live is unknown, never assumed
    /// absent.
    #[error(
        "cannot resolve this path to the identity its observer is registered under ({kind}); \
         whether an observer is live is unknown"
    )]
    UnresolvedPath {
        /// Why the path did not resolve.
        kind: std::io::ErrorKind,
    },
}

/// Shared bundle that produces event/run/spec stores all pointing to the same db file.
#[derive(Debug, Clone)]
pub struct SqliteMobStores {
    path: PathBuf,
    event_bus: Arc<SqliteMobEventBus>,
    identity_store_instance_id: String,
}

impl SqliteMobStores {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MobError> {
        let path = path.as_ref().to_path_buf();
        // Validate the path works by opening and immediately closing.
        let conn = open_connection(&path)?;
        let identity_store_instance_id = initialize_identity_store_instance(&conn)?;
        let path = std::fs::canonicalize(&path).map_err(se)?;
        let event_bus = sqlite_event_bus_for_path(path.clone())?;
        Ok(Self {
            path,
            event_bus,
            identity_store_instance_id,
        })
    }

    /// Drain this process's event observer of the mob database at `path`:
    /// its cross-process change watch and that watch's catch-up reads.
    ///
    /// While any logical owner of the observer is alive in this process
    /// (stores, storage bundles, handles or runtimes opened on the path,
    /// including read-only use, and store operations whose blocking work
    /// still runs, also once their caller was cancelled), it refuses and
    /// closes, stops and drains nothing: those owners keep observing, and a
    /// caller that retries the refusal waits such an operation out.
    /// Otherwise it closes the observer, under the registry lock, so no owner
    /// attaches to it again (an opener from then on gets a replacement
    /// observer, which the report names), waits out a catch-up read in
    /// flight on any thread, and joins every watch worker, waiting for a tick
    /// that is running. It holds no registry, catch-up or custody lock across
    /// that wait or a join. It never waits for a watch's notification
    /// registration, which the operating system can hold without bound: one
    /// still running is counted in the report (`retained_registrations`).
    ///
    /// Blocking and unbounded by design: it waits as long as a running
    /// catch-up read or tick runs. From async code run it on a blocking
    /// thread; cancelling the future that awaits that thread neither cancels
    /// nor settles the drain. On a watch worker thread, including one that
    /// a concurrent drain is joining, it neither waits nor joins, and its
    /// report says so.
    ///
    /// The result is scoped to that observer and the store operations that
    /// own it; see [`SqliteMobObserverDrain`]. It never states on its own
    /// that the database or its directory may be deleted: other processes,
    /// later openers, and the work that opens the file without a store (the
    /// identity runtime write fence, `MobStorage::read_member_binding_history`)
    /// are outside it. When `path` no longer resolves and is not itself the
    /// registered key, it refuses with
    /// [`SqliteMobObserverDrainRefused::UnresolvedPath`] instead of reading
    /// the miss as a missing observer.
    pub fn drain_observers(
        path: impl AsRef<Path>,
    ) -> Result<SqliteMobObserverDrain, SqliteMobObserverDrainRefused> {
        let path = path.as_ref();
        let resolved = std::fs::canonicalize(path);
        let (catch_up, key) = {
            let buses = lock_unpoisoned(sqlite_event_buses());
            // `open` registers observers under the canonical path. Without
            // resolution only an exact registered key identifies one; any
            // other spelling leaves it unknown whether one is live.
            let key = match resolved {
                Ok(canonical) => canonical,
                Err(_) if buses.contains_key(path) => path.to_path_buf(),
                Err(error) => {
                    return Err(SqliteMobObserverDrainRefused::UnresolvedPath {
                        kind: error.kind(),
                    });
                }
            };
            let Some(catch_up) = buses.get(&key).and_then(Weak::upgrade) else {
                return Ok(SqliteMobObserverDrain::NotFound);
            };
            if let Some(owner) = catch_up.live_owner() {
                // The count includes the upgrade just taken.
                let owner_handles = Arc::strong_count(&owner).saturating_sub(1);
                return Err(SqliteMobObserverDrainRefused::OtherOwners { owner_handles });
            }
            catch_up.closed.store(true, Ordering::Release);
            (catch_up, key)
        };
        Ok(SqliteMobObserverDrain::Closed(catch_up.drain(&key)))
    }

    pub fn event_store(&self) -> SqliteMobEventStore {
        SqliteMobEventStore {
            path: self.path.clone(),
            event_bus: Arc::clone(&self.event_bus),
        }
    }

    pub fn run_store(&self) -> SqliteMobRunStore {
        SqliteMobRunStore {
            path: self.path.clone(),
            event_bus: Arc::clone(&self.event_bus),
        }
    }

    pub fn spec_store(&self) -> SqliteMobSpecStore {
        SqliteMobSpecStore {
            path: self.path.clone(),
            owner: Arc::clone(&self.event_bus),
        }
    }

    pub fn runtime_metadata_store(&self) -> SqliteMobRuntimeMetadataStore {
        SqliteMobRuntimeMetadataStore {
            path: self.path.clone(),
            owner: Arc::clone(&self.event_bus),
        }
    }

    /// Durable forked-participant capability store for this database.
    pub fn forked_participant_store(&self) -> SqliteForkedParticipantStore {
        SqliteForkedParticipantStore {
            path: self.path.clone(),
            owner: Some(Arc::clone(&self.event_bus)),
        }
    }

    pub fn identity_store(&self) -> SqliteMobIdentityStore {
        SqliteMobIdentityStore {
            path: self.path.clone(),
            store_instance_id: self.identity_store_instance_id.clone(),
            clock: Arc::new(SystemMobIdentityStoreClock),
            event_bus: Some(Arc::clone(&self.event_bus)),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn identity_store_with_clock(
        &self,
        clock: Arc<dyn MobIdentityStoreClock>,
    ) -> SqliteMobIdentityStore {
        SqliteMobIdentityStore {
            path: self.path.clone(),
            store_instance_id: self.identity_store_instance_id.clone(),
            clock,
            event_bus: Some(Arc::clone(&self.event_bus)),
        }
    }

    pub fn identity_status_store(&self) -> SqliteMobIdentityStatusStore {
        SqliteMobIdentityStatusStore {
            path: self.path.clone(),
            store_instance_id: self.identity_store_instance_id.clone(),
            owner: Arc::clone(&self.event_bus),
        }
    }

    pub(crate) fn identity_status_projection_scope(&self) -> String {
        format!("sqlite:{}", self.identity_store_instance_id)
    }

    pub fn realm_profile_store(&self) -> SqliteRealmProfileStore {
        SqliteRealmProfileStore {
            path: self.path.clone(),
            owner: Some(Arc::clone(&self.event_bus)),
        }
    }
}

// ---------------------------------------------------------------------------
// SqliteMobIdentityStore / SqliteMobIdentityStatusStore
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct SqliteMobIdentityStore {
    path: PathBuf,
    store_instance_id: String,
    clock: Arc<dyn MobIdentityStoreClock>,
    event_bus: Option<Arc<SqliteMobEventBus>>,
}

/// The identity store's runtime write fence: one IMMEDIATE transaction on
/// mob.db that checks the identity's intent and lease and runs the runtime
/// write inside it.
///
/// It opens mob.db with `ConnectionProfile::Maintenance { write: true }`:
/// read-write access to the existing file without pragma mutation (no
/// journal-mode change, no schema work), with the busy wait named per entry:
/// none for `execute_if_current`, [`IDENTITY_RUNTIME_WRITE_FENCE_WAIT`] for
/// `execute_if_current_blocking`.
#[cfg(feature = "runtime-adapter")]
struct SqliteIdentityRuntimeWriteFence {
    path: PathBuf,
    store_instance_id: String,
    clock: Arc<dyn MobIdentityStoreClock>,
    permit: IdentityActuationPermit,
    expected_session: DesiredSessionTarget,
}

/// How long the identity runtime write fence's bounded-wait entry
/// (`execute_if_current_blocking`) waits for mob.db's write lock before it
/// answers Backoff. Only a caller on a blocking thread takes that entry: the
/// SQLite runtime store, inside its blocking tasks. `execute_if_current`
/// still waits for nothing; an async caller that holds a lock retries its
/// Backoff with the lock released instead.
///
/// Convergence statuses are written to mob.db right before each actuation,
/// and a status commit holds the write lock across its fsync. Without a wait
/// the fence lost to that commit on a host with slow disk writes, wrote
/// another status and lost again on the next pass. Basis for 2 seconds: a
/// convergence-status write took 4.4 ms at the median, 6.8 ms at the 99th
/// percentile and 7.9 ms at most over 200 writes on a development host (the
/// ignored `bench_convergence_status_write` test), so the bound covers
/// commits through fsyncs some 250 times slower than that. A status commit
/// slower than the bound still loses the fence, and the identity retries
/// with backoff, as before.
///
/// While the fence waits it holds runtime.sqlite3's write lock (the runtime
/// store's IMMEDIATE transaction). Under contention only:
/// - other runtime writers wait on their 60-second busy timeout;
/// - writers with a zero busy timeout are refused busy for up to the bound
///   (controller custody, `try_controller_mutation_custody`);
/// - WAL readers, the kept delivery-generation reader included, are not
///   affected.
///
/// A status commit can therefore delay an actuation by at most the bound.
/// The lock order is always runtime.sqlite3, then mob.db: no mob.db writer
/// takes runtime.sqlite3. A holder in the other order would still meet a
/// bounded wait and a Backoff, not a deadlock.
#[cfg(feature = "runtime-adapter")]
pub(crate) const IDENTITY_RUNTIME_WRITE_FENCE_WAIT: Duration = Duration::from_secs(2);

#[cfg(feature = "runtime-adapter")]
impl meerkat_runtime::RuntimeStoreWriteFence for SqliteIdentityRuntimeWriteFence {
    fn execute_if_current(
        &self,
        operation: Box<dyn FnOnce() -> Result<(), meerkat_runtime::RuntimeStoreError> + '_>,
    ) -> Result<meerkat_runtime::RuntimeStoreWriteFenceOutcome, meerkat_runtime::RuntimeStoreError>
    {
        self.execute_waiting(Duration::ZERO, operation)
    }

    fn execute_if_current_blocking(
        &self,
        operation: Box<dyn FnOnce() -> Result<(), meerkat_runtime::RuntimeStoreError> + '_>,
    ) -> Result<meerkat_runtime::RuntimeStoreWriteFenceOutcome, meerkat_runtime::RuntimeStoreError>
    {
        self.execute_waiting(IDENTITY_RUNTIME_WRITE_FENCE_WAIT, operation)
    }
}

#[cfg(feature = "runtime-adapter")]
impl SqliteIdentityRuntimeWriteFence {
    /// One fence attempt whose IMMEDIATE transaction on mob.db waits up to
    /// `wait` for the write lock.
    fn execute_waiting(
        &self,
        wait: Duration,
        operation: Box<dyn FnOnce() -> Result<(), meerkat_runtime::RuntimeStoreError> + '_>,
    ) -> Result<meerkat_runtime::RuntimeStoreWriteFenceOutcome, meerkat_runtime::RuntimeStoreError>
    {
        // Shared guard: while the exclusive maintenance fence is held the
        // probe backs off instead of writing through offline maintenance.
        let _guard = match meerkat_sqlite::OperationGuard::for_database(&self.path) {
            Ok(guard) => guard,
            Err(error) => {
                return Ok(meerkat_runtime::RuntimeStoreWriteFenceOutcome::Backoff {
                    reason: format!(
                        "identity runtime write fence deferred to the maintenance fence: {error}"
                    ),
                });
            }
        };
        // The Maintenance profile with this entry's wait (see the type). No
        // schema preflight: a preflight refusal here would surface as an
        // endlessly retried Backoff instead of a typed error, and the fence
        // probe's SQL fails typed on a restructured file anyway.
        #[cfg(test)]
        identity_fence_test_hooks::before_fence_attempt(&self.path, !wait.is_zero());
        #[cfg(test)]
        let started = std::time::Instant::now();
        let mut conn = match meerkat_sqlite::open_with(
            &self.path,
            meerkat_sqlite::ConnectionProfile::Maintenance { write: true },
            meerkat_sqlite::OpenOptions {
                busy_timeout: Some(wait),
                ..meerkat_sqlite::OpenOptions::default()
            },
        ) {
            Ok(conn) => conn,
            Err(error) => {
                return Ok(meerkat_runtime::RuntimeStoreWriteFenceOutcome::Backoff {
                    reason: format!(
                        "identity runtime write fence could not open the store: {error}"
                    ),
                });
            }
        };
        #[cfg(test)]
        let busy_timeout = conn
            .pragma_query_value(None, "busy_timeout", |row| row.get::<_, u64>(0))
            .map(Duration::from_millis)
            .unwrap_or(Duration::MAX);
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate);
        #[cfg(test)]
        identity_fence_test_hooks::fence_attempt(&self.path, || {
            identity_fence_test_hooks::FenceAttempt {
                identity: self.permit.identity.clone(),
                blocking: !wait.is_zero(),
                started,
                waited: started.elapsed(),
                took_lock: tx.is_ok(),
                busy_timeout,
            }
        });
        let tx = match tx {
            Ok(tx) => tx,
            Err(error) if meerkat_sqlite::is_busy_or_locked(&error) => {
                return Ok(meerkat_runtime::RuntimeStoreWriteFenceOutcome::Backoff {
                    reason: "identity runtime write fence authority guard is contended".to_string(),
                });
            }
            Err(error) => {
                return identity_runtime_fence_error(MobStoreError::WriteFailed(format!(
                    "identity runtime write fence could not begin its authority transaction: {error}"
                )));
            }
        };
        if let Err(error) = verify_identity_store_instance(&tx, &self.store_instance_id) {
            return identity_runtime_fence_error(error);
        }
        let intent = match query_identity_intent_observation(
            &tx,
            &self.permit.mob_id,
            &self.permit.identity,
        )
        .and_then(|observation| require_identity_authority(observation, "identity intent"))
        {
            Ok(intent) => intent,
            Err(error) => return identity_runtime_fence_error(error),
        };
        let lease =
            match query_identity_lease_observation(&tx, &self.permit.mob_id, &self.permit.identity)
                .and_then(|observation| require_identity_authority(observation, "identity lease"))
            {
                Ok(lease) => lease,
                Err(error) => return identity_runtime_fence_error(error),
            };
        let observed_at_ms = match self.clock.now_ms() {
            Ok(observed_at_ms) => observed_at_ms,
            Err(error) => return identity_runtime_fence_error(error),
        };
        if let Err(error) = validate_identity_runtime_write_authority(
            &self.permit,
            &self.expected_session,
            intent.as_ref(),
            lease.as_ref(),
            observed_at_ms,
        ) {
            return identity_runtime_fence_error(error);
        }
        operation()?;
        Ok(meerkat_runtime::RuntimeStoreWriteFenceOutcome::Applied)
    }
}

/// Test hooks of the identity runtime write fence, keyed by mob database
/// path: a fault-injection hold of convergence-status commits (a commit
/// through a slow fsync), a writer that holds the database across the start
/// of a bounded-wait fence attempt, and a record of fence attempts. Unit
/// tests only.
#[cfg(all(test, feature = "runtime-adapter"))]
pub(crate) mod identity_fence_test_hooks {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
    use std::time::{Duration, Instant};

    use crate::identity::IdentityReconcileDecision;
    use crate::ids::AgentIdentity;

    /// One identity runtime write fence attempt on a recorded database.
    #[derive(Debug, Clone)]
    pub(crate) struct FenceAttempt {
        pub(crate) identity: AgentIdentity,
        /// Whether the attempt came through the bounded-wait entry.
        pub(crate) blocking: bool,
        pub(crate) started: Instant,
        /// From the attempt's start until mob.db's write lock was taken or
        /// refused.
        pub(crate) waited: Duration,
        pub(crate) took_lock: bool,
        /// The attempt's connection's effective `PRAGMA busy_timeout`: the
        /// longest it waits for mob.db's write lock.
        pub(crate) busy_timeout: Duration,
    }

    #[derive(Default)]
    struct Hooks {
        status_commit_holds: HashMap<PathBuf, StatusCommitHold>,
        fence_attempts: HashMap<PathBuf, Vec<FenceAttempt>>,
        /// How long a writer holds the database's write lock across the
        /// start of the next bounded-wait fence attempt, until it does.
        contended_waits: HashMap<PathBuf, Duration>,
        /// What that writer did, once it ran.
        contending_writers: HashMap<PathBuf, String>,
    }

    /// How long a convergence-status commit holds its write transaction
    /// open, and for which decision only (`None`: every status).
    #[derive(Clone, Copy)]
    struct StatusCommitHold {
        hold: Duration,
        only: Option<IdentityReconcileDecision>,
    }

    fn hooks() -> MutexGuard<'static, Hooks> {
        static HOOKS: OnceLock<Mutex<Hooks>> = OnceLock::new();
        HOOKS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The stores key their database by its canonical path.
    fn key(path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }

    /// Every convergence-status commit to the database at `path` (with
    /// `only`, every one whose decision is `only`) holds its write
    /// transaction open for `hold` before it commits.
    pub(crate) fn hold_status_commits(
        path: &Path,
        hold: Duration,
        only: Option<IdentityReconcileDecision>,
    ) {
        hooks()
            .status_commit_holds
            .insert(key(path), StatusCommitHold { hold, only });
    }

    /// Records every identity runtime write fence attempt on the database
    /// at `path` from now on.
    pub(crate) fn record_fence_attempts(path: &Path) {
        hooks().fence_attempts.entry(key(path)).or_default();
    }

    /// The next bounded-wait fence attempt on the database at `path` starts
    /// while a writer holds the database's write lock, and the writer keeps
    /// it for `hold` more, as a convergence-status commit through a slow
    /// fsync holds it: the attempt waits about `hold` for the lock inside the
    /// fence, whatever the other writers' timing. The writer takes the lock
    /// on a connection of its own right before the attempt starts, after any
    /// commit that holds it then.
    pub(crate) fn contend_next_waiting_attempt(path: &Path, hold: Duration) {
        hooks().contended_waits.insert(key(path), hold);
    }

    /// What the writer of [`contend_next_waiting_attempt`] did on the
    /// database at `path`; `None` until a bounded-wait attempt started.
    pub(crate) fn contending_writer(path: &Path) -> Option<String> {
        hooks().contending_writers.get(&key(path)).cloned()
    }

    /// The fence attempts recorded on the database at `path`.
    pub(crate) fn fence_attempts(path: &Path) -> Vec<FenceAttempt> {
        hooks()
            .fence_attempts
            .get(&key(path))
            .cloned()
            .unwrap_or_default()
    }

    /// Drops every hook of the database at `path`.
    pub(crate) fn release(path: &Path) {
        let key = key(path);
        let mut hooks = hooks();
        hooks.status_commit_holds.remove(&key);
        hooks.fence_attempts.remove(&key);
        hooks.contended_waits.remove(&key);
        hooks.contending_writers.remove(&key);
    }

    pub(super) fn before_status_commit(path: &Path, decision: Option<IdentityReconcileDecision>) {
        let hold = hooks().status_commit_holds.get(path).copied();
        if let Some(StatusCommitHold { hold, only }) = hold
            && (only.is_none() || only == decision)
        {
            std::thread::sleep(hold);
        }
    }

    /// Runs the writer [`contend_next_waiting_attempt`] armed, right before
    /// a bounded-wait fence attempt on the database at `path` starts.
    pub(super) fn before_fence_attempt(path: &Path, blocking: bool) {
        if !blocking {
            return;
        }
        // Taken and released in one statement: the hooks lock is never held
        // across SQLite.
        let Some(hold) = hooks().contended_waits.remove(path) else {
            return;
        };
        let outcome = hold_write_lock(path, hold);
        hooks()
            .contending_writers
            .insert(path.to_path_buf(), outcome);
    }

    /// Take the write lock of the database at `path` (after any writer that
    /// holds it now) and hold it from a thread of its own for `hold`.
    fn hold_write_lock(path: &Path, hold: Duration) -> String {
        let conn = match meerkat_sqlite::open_with(
            path,
            meerkat_sqlite::ConnectionProfile::Maintenance { write: true },
            meerkat_sqlite::OpenOptions {
                busy_timeout: Some(Duration::from_secs(10)),
                ..meerkat_sqlite::OpenOptions::default()
            },
        ) {
            Ok(conn) => conn,
            Err(error) => return format!("could not open the database: {error}"),
        };
        if let Err(error) = conn.execute_batch("BEGIN IMMEDIATE") {
            return format!("could not take the write lock: {error}");
        }
        std::thread::spawn(move || {
            std::thread::sleep(hold);
            // The open transaction ends with the connection either way.
            let _ = conn.execute_batch("ROLLBACK");
        });
        format!("held the write lock for {hold:?} across the attempt's start")
    }

    pub(super) fn fence_attempt(path: &Path, attempt: impl FnOnce() -> FenceAttempt) {
        if let Some(attempts) = hooks().fence_attempts.get_mut(path) {
            attempts.push(attempt());
        }
    }
}

impl std::fmt::Debug for SqliteMobIdentityStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SqliteMobIdentityStore")
            .field("path", &self.path)
            .field("store_instance_id", &self.store_instance_id)
            .field("clock", &"<dyn MobIdentityStoreClock>")
            .field("member_event_capability", &self.event_bus.is_some())
            .finish()
    }
}

impl SqliteMobIdentityStore {
    /// Store `stored` as `identity`'s row of the intents table, in place of
    /// any row it had, as a later build would write it (a created entry's
    /// row carries no declaration scope, session or lineage projection).
    #[cfg(test)]
    pub(crate) async fn put_identity_row_for_test(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
        stored: Vec<u8>,
    ) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let identity = identity.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            tx.execute(
                "INSERT INTO mob_identity_intents
                     (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json)
                 VALUES (?1, ?2, NULL, NULL, NULL, ?3)
                 ON CONFLICT(mob_id, agent_identity) DO UPDATE SET
                     declaration_scope = NULL,
                     session_id = NULL,
                     lineage_id = NULL,
                     record_json = excluded.record_json",
                params![mob_id.as_str(), identity.as_str(), stored],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_clock(
        path: PathBuf,
        store_instance_id: String,
        clock: Arc<dyn MobIdentityStoreClock>,
    ) -> Self {
        Self {
            path,
            store_instance_id,
            clock,
            event_bus: None,
        }
    }
}

impl ObserverOwningStore for SqliteMobIdentityStore {
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        self.event_bus.clone()
    }
}

#[derive(Debug, Clone)]
pub struct SqliteMobIdentityStatusStore {
    path: PathBuf,
    store_instance_id: String,
    /// Owns the database's observer while this handle lives, so an observer
    /// drain counts this public reader.
    owner: Arc<SqliteMobEventBus>,
}

impl ObserverOwningStore for SqliteMobIdentityStatusStore {
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        Some(Arc::clone(&self.owner))
    }
}

fn sqlite_identity_write_error(error: rusqlite::Error, context: &str) -> MobStoreError {
    if matches!(
        &error,
        rusqlite::Error::SqliteFailure(sqlite_error, _)
            if sqlite_error.code == ErrorCode::ConstraintViolation
                && matches!(
                    sqlite_error.extended_code,
                    rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
                        | rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                )
    ) {
        MobStoreError::CasConflict(format!("{context}: {error}"))
    } else {
        MobStoreError::WriteFailed(format!("{context}: {error}"))
    }
}

/// The receipt of an identity change kept under `receipt_key` in `mob_id`'s
/// receipts table, if any. A stored receipt this build cannot read, or one
/// that names another mob or operation than its key, fails closed: it is
/// never read as absent.
fn query_identity_change_receipt(
    conn: &Connection,
    mob_id: &MobId,
    receipt_key: &str,
) -> Result<Option<crate::identity::IdentityChangeReceipt>, MobStoreError> {
    let stored: Option<Vec<u8>> = conn
        .query_row(
            "SELECT CAST(receipt_json AS BLOB)
             FROM mob_identity_intent_mutation_receipts
             WHERE mob_id = ?1 AND request_id = ?2",
            params![mob_id.as_str(), receipt_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(se)?;
    let Some(bytes) = stored else {
        return Ok(None);
    };
    let receipt: crate::identity::IdentityChangeReceipt =
        serde_json::from_slice(&bytes).map_err(|error| {
            identity_authority_blocked(
                Some(identity_raw_evidence_digest(&bytes)),
                format!(
                    "the identity change receipt under '{receipt_key}' cannot be read: {error}"
                ),
            )
        })?;
    receipt.validate().map_err(|error| {
        identity_authority_blocked(
            Some(identity_raw_evidence_digest(&bytes)),
            error.to_string(),
        )
    })?;
    if receipt.mob_id != *mob_id
        || super::identity_change_receipt_request_key(&receipt.operation_id) != receipt_key
    {
        return Err(identity_authority_blocked(
            Some(identity_raw_evidence_digest(&bytes)),
            "an identity change receipt does not match its physical key",
        ));
    }
    Ok(Some(receipt))
}

/// How the created identity scan reads `identity`'s row of `mob_id`'s
/// intents table, and whether the identity has any row there at all (a
/// host-adopted intent's row reads as no created row, yet holds the name).
fn query_created_row_observation(
    conn: &Connection,
    mob_id: &MobId,
    identity: &AgentIdentity,
) -> Result<(bool, Option<crate::identity::CreatedIdentityObservation>), MobStoreError> {
    let row: Option<(String, Vec<u8>)> = conn
        .query_row(
            "SELECT typeof(record_json), CAST(record_json AS BLOB)
             FROM mob_identity_intents
             WHERE mob_id = ?1 AND agent_identity = ?2",
            params![mob_id.as_str(), identity.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(se)?;
    let Some((storage_type, bytes)) = row else {
        return Ok((false, None));
    };
    Ok((
        true,
        classify_created_row(mob_id, identity, &storage_type, &bytes),
    ))
}

/// How the created identity scan reads one row of `mob_id`'s intents table
/// that `identity`'s key holds: its record, or why it does not read.
fn classify_created_row(
    mob_id: &MobId,
    identity: &AgentIdentity,
    storage_type: &str,
    bytes: &[u8],
) -> Option<crate::identity::CreatedIdentityObservation> {
    if storage_type != "blob" {
        return Some(crate::identity::CreatedIdentityObservation::Unreadable {
            evidence_digest: identity_raw_evidence_digest(bytes),
            detail: format!(
                "identity row uses SQLite storage class '{storage_type}', expected blob"
            ),
        });
    }
    match crate::identity::classify_created_identity_row(bytes) {
        Some(crate::identity::CreatedIdentityObservation::Created(record))
            if record.mob_id != *mob_id || record.agent_identity != *identity =>
        {
            Some(crate::identity::CreatedIdentityObservation::Unreadable {
                evidence_digest: identity_raw_evidence_digest(bytes),
                detail: "created identity row does not match its physical mob/identity key"
                    .to_string(),
            })
        }
        other => other,
    }
}

/// [`query_created_row_observation`] for every identity of `identities` in
/// one statement: each named identity's row as the created identity scan
/// reads it, absent when the identity has no created row.
fn query_created_rows_observation(
    conn: &Connection,
    mob_id: &MobId,
    identities: &[AgentIdentity],
) -> Result<BTreeMap<AgentIdentity, crate::identity::CreatedIdentityObservation>, MobStoreError> {
    let placeholders = (0..identities.len())
        .map(|index| format!("?{}", index + 2))
        .collect::<Vec<_>>()
        .join(", ");
    let mut statement = conn
        .prepare(&format!(
            "SELECT agent_identity, typeof(record_json), CAST(record_json AS BLOB)
             FROM mob_identity_intents
             WHERE mob_id = ?1 AND agent_identity IN ({placeholders})"
        ))
        .map_err(se)?;
    let names =
        std::iter::once(mob_id.as_str()).chain(identities.iter().map(AgentIdentity::as_str));
    let rows = statement
        .query_map(rusqlite::params_from_iter(names), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })
        .map_err(se)?;
    let mut observed = BTreeMap::new();
    for row in rows {
        let (name, storage_type, bytes) = row.map_err(se)?;
        let identity = AgentIdentity::from(name.as_str());
        if let Some(observation) = classify_created_row(mob_id, &identity, &storage_type, &bytes) {
            observed.insert(identity, observation);
        }
    }
    Ok(observed)
}

fn query_identity_intent_observation(
    conn: &Connection,
    mob_id: &MobId,
    identity: &AgentIdentity,
) -> Result<IdentityStoredObservation<IdentityIntentRecord>, MobStoreError> {
    let row: Option<(
        String,
        Option<Vec<u8>>,
        String,
        Option<Vec<u8>>,
        String,
        Option<Vec<u8>>,
        String,
        Vec<u8>,
    )> = conn
        .query_row(
            "SELECT typeof(declaration_scope), CAST(declaration_scope AS BLOB),
                    typeof(session_id), CAST(session_id AS BLOB),
                    typeof(lineage_id), CAST(lineage_id AS BLOB),
                    typeof(record_json), CAST(record_json AS BLOB)
             FROM mob_identity_intents
             WHERE mob_id = ?1 AND agent_identity = ?2",
            params![mob_id.as_str(), identity.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        )
        .optional()
        .map_err(se)?;
    let Some((
        declaration_scope_type,
        declaration_scope_bytes,
        session_id_type,
        session_id_bytes,
        lineage_id_type,
        lineage_id_bytes,
        storage_type,
        bytes,
    )) = row
    else {
        return Ok(IdentityStoredObservation::Missing);
    };
    let declaration_scope = decode_optional_identity_text(
        &declaration_scope_type,
        declaration_scope_bytes,
        "identity intent declaration_scope",
    );
    let session_id = decode_optional_identity_text(
        &session_id_type,
        session_id_bytes,
        "identity intent session_id",
    );
    let lineage_id = decode_optional_identity_text(
        &lineage_id_type,
        lineage_id_bytes,
        "identity intent lineage_id",
    );
    let projection_error = declaration_scope
        .as_ref()
        .err()
        .or_else(|| session_id.as_ref().err())
        .or_else(|| lineage_id.as_ref().err())
        .cloned();
    let declaration_scope = declaration_scope.unwrap_or(None);
    let session_id = session_id.unwrap_or(None);
    let lineage_id = lineage_id.unwrap_or(None);
    Ok(classify_identity_blob(
        &storage_type,
        &bytes,
        Some(IDENTITY_INTENT_SCHEMA_VERSION),
        IdentityIntentRecord::validate,
        |record| {
            if let Some(detail) = projection_error {
                return Err(detail);
            }
            identity_intent_physical_key_matches(
                record,
                mob_id,
                identity,
                declaration_scope.as_deref(),
                session_id.as_deref(),
                lineage_id.as_deref(),
            )
        },
    ))
}

struct LoadedIdentityLeaseRow {
    observation: IdentityStoredObservation<IdentityLeaseRecord>,
}

fn query_identity_lease_row(
    conn: &Connection,
    mob_id: &MobId,
    identity: &AgentIdentity,
) -> Result<Option<LoadedIdentityLeaseRow>, MobStoreError> {
    type LeaseSqlRow = (
        Vec<u8>,
        Option<String>,
        Option<String>,
        Option<Vec<u8>>,
        Option<Vec<u8>>,
        Option<Vec<u8>>,
        String,
        String,
        Vec<u8>,
    );
    let row: Option<LeaseSqlRow> = conn
        .query_row(
            "SELECT epoch_highwater, active_holder_id, active_incarnation_id,
                    active_epoch, active_renewed_at_ms, active_expires_at_ms,
                    authority_digest, typeof(record_json), CAST(record_json AS BLOB)
             FROM mob_identity_leases
             WHERE mob_id = ?1 AND agent_identity = ?2",
            params![mob_id.as_str(), identity.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ))
            },
        )
        .optional()
        .map_err(se)?;
    let Some((
        epoch_highwater,
        active_holder_id,
        active_incarnation_id,
        active_epoch,
        active_renewed_at_ms,
        active_expires_at_ms,
        authority_digest,
        storage_type,
        bytes,
    )) = row
    else {
        return Ok(None);
    };
    let evidence_digest = identity_raw_evidence_digest(&bytes);
    let authority = (|| -> Result<IdentityLeaseRecord, String> {
        let epoch_highwater = sql_key_to_u64(&epoch_highwater, "identity lease epoch highwater")
            .map_err(|error| error.to_string())?;
        let active = match (
            active_holder_id,
            active_incarnation_id,
            active_epoch,
            active_renewed_at_ms,
            active_expires_at_ms,
        ) {
            (None, None, None, None, None) => None,
            (Some(holder_id), Some(incarnation_id), Some(epoch), Some(renewed), Some(expires)) => {
                Some(IdentityLeaseClaim {
                    holder_id,
                    incarnation_id,
                    epoch: sql_key_to_u64(&epoch, "identity lease active epoch")
                        .map_err(|error| error.to_string())?,
                    renewed_at_ms: sql_key_to_u64(&renewed, "identity lease renewed time")
                        .map_err(|error| error.to_string())?,
                    expires_at_ms: sql_key_to_u64(&expires, "identity lease expiry time")
                        .map_err(|error| error.to_string())?,
                })
            }
            _ => {
                return Err(
                    "identity lease normalized active-claim columns are partially populated"
                        .to_string(),
                );
            }
        };
        let record = IdentityLeaseRecord {
            schema_version: IDENTITY_LEASE_SCHEMA_VERSION,
            epoch_highwater,
            active,
        };
        record.validate().map_err(|error| error.to_string())?;
        let expected_digest = identity_lease_authority_digest(mob_id, identity, &record)
            .map_err(|error| error.to_string())?;
        if authority_digest != expected_digest {
            return Err(
                "identity lease normalized authority seal does not match its physical mob/identity key"
                    .to_string(),
            );
        }
        Ok(record)
    })();
    let observation = match &authority {
        Ok(authority) => classify_identity_blob(
            &storage_type,
            &bytes,
            Some(IDENTITY_LEASE_SCHEMA_VERSION),
            IdentityLeaseRecord::validate,
            |record| {
                if record == authority {
                    Ok(())
                } else {
                    Err(
                        "identity lease projection differs from its sealed normalized authority"
                            .to_string(),
                    )
                }
            },
        ),
        Err(detail) => IdentityStoredObservation::Malformed {
            evidence_digest: evidence_digest.clone(),
            detail: detail.clone(),
        },
    };
    Ok(Some(LoadedIdentityLeaseRow { observation }))
}

fn query_identity_lease_observation(
    conn: &Connection,
    mob_id: &MobId,
    identity: &AgentIdentity,
) -> Result<IdentityStoredObservation<IdentityLeaseRecord>, MobStoreError> {
    Ok(query_identity_lease_row(conn, mob_id, identity)?
        .map_or(IdentityStoredObservation::Missing, |row| row.observation))
}

fn query_identity_lease_authority(
    conn: &Connection,
    mob_id: &MobId,
    identity: &AgentIdentity,
) -> Result<Option<IdentityLeaseRecord>, MobStoreError> {
    let Some(row) = query_identity_lease_row(conn, mob_id, identity)? else {
        return Ok(None);
    };
    match row.observation {
        IdentityStoredObservation::Valid(record) => Ok(Some(record)),
        IdentityStoredObservation::Unsupported {
            evidence_digest,
            detail,
        }
        | IdentityStoredObservation::Malformed {
            evidence_digest,
            detail,
        } => Err(identity_authority_blocked(
            Some(evidence_digest),
            format!("identity lease: {detail}"),
        )),
        IdentityStoredObservation::Missing => Err(identity_authority_blocked(
            None,
            "identity lease row disappeared while loading authority",
        )),
    }
}

enum IdentityStructuralEventLog {
    Valid(Vec<MobEvent>),
    Malformed {
        evidence_digest: String,
        detail: String,
    },
}

/// One read-only snapshot of a persistent mob store for
/// [`crate::MobStorage::read_member_binding_history`]. Holds the journal's
/// structural anchors and last event in cursor order, and how each
/// identity intent row reads, per mob.
#[derive(Debug)]
pub(crate) struct MemberBindingStoreRead {
    pub(crate) events: Vec<MobEvent>,
    pub(crate) intent_rows:
        BTreeMap<MobId, BTreeMap<AgentIdentity, crate::runtime::MemberIdentityManagement>>,
}

/// Read the persistent mob store at `path` for a member binding history with
/// no running mob: open it read-only (a missing file is never created),
/// check its schema without migrating it, and read the journal and the
/// identity intent rows in one read transaction.
pub(crate) async fn read_member_binding_store_at(
    path: PathBuf,
) -> Result<MemberBindingStoreRead, crate::runtime::MemberBindingHistoryReadError> {
    spawn_store_work(move || read_member_binding_store_at_sync(&path))
        .await
        .map_err(|error| MobStoreError::Internal(format!("sqlite task join failed: {error}")))?
}

fn read_member_binding_store_at_sync(
    path: &Path,
) -> Result<MemberBindingStoreRead, crate::runtime::MemberBindingHistoryReadError> {
    Ok(read_mob_store_file(path, |snapshot| {
        let events = query_file_binding_history_events(snapshot)?;
        let mob_ids = {
            let mut statement = snapshot
                .prepare("SELECT DISTINCT mob_id FROM mob_identity_intents")
                .map_err(se)?;
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(se)?;
            rows.map(|row| row.map(MobId::from).map_err(se))
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut intent_rows = BTreeMap::new();
        for mob_id in mob_ids {
            let rows = query_member_binding_intent_rows(snapshot, &mob_id)?;
            intent_rows.insert(mob_id, rows);
        }
        Ok(MemberBindingStoreRead {
            events,
            intent_rows,
        })
    })?)
}

/// Count the identity-store rows of schema version 2 and later of the
/// persistent mob store at `path`, per mob, with no running mob, for
/// [`crate::MobStorage::read_identity_record_rows`]: open it read-only (a
/// missing file is never created), check its schema without migrating it,
/// and read every mob's created identity scan in one read transaction. Each
/// row is read by the created identity scan's own page read and counted by
/// the census's rule ([`crate::runtime::IdentityRecordRows`]). The answer
/// holds each mob with at least one such row.
pub(crate) async fn read_identity_record_rows_at<T: Send + 'static>(
    path: PathBuf,
    project: fn(crate::IdentityStoreRowCensus) -> T,
) -> Result<BTreeMap<MobId, T>, crate::runtime::IdentityRecordRowsReadError> {
    spawn_store_work(move || read_identity_record_rows_at_sync(&path, project))
        .await
        .map_err(|error| MobStoreError::Internal(format!("sqlite task join failed: {error}")))?
}

fn read_identity_record_rows_at_sync<T>(
    path: &Path,
    project: fn(crate::IdentityStoreRowCensus) -> T,
) -> Result<BTreeMap<MobId, T>, crate::runtime::IdentityRecordRowsReadError> {
    Ok(read_mob_store_file(path, |snapshot| {
        // The census scans one mob by its text id (`WHERE mob_id = ?1`): a
        // row whose mob id is not text is in no mob's census.
        let mob_ids = {
            let mut statement = snapshot
                .prepare(
                    "SELECT DISTINCT mob_id FROM mob_identity_intents
                     WHERE typeof(mob_id) = 'text'
                     ORDER BY mob_id",
                )
                .map_err(se)?;
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(se)?;
            rows.map(|row| row.map(MobId::from).map_err(se))
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut counted = BTreeMap::new();
        for mob_id in mob_ids {
            let census = count_identity_record_rows(snapshot, &mob_id)?;
            if census.rows.created_rows > 0 {
                counted.insert(mob_id, project(census));
            }
        }
        Ok(counted)
    })?)
}

/// Every one of `mob_id`'s created identity rows, by identity, read page by
/// page as the created identity scan reads them, over the caller's
/// connection (inside its transaction): what a purge decides over.
fn query_all_created_rows(
    conn: &Connection,
    mob_id: &MobId,
) -> Result<BTreeMap<AgentIdentity, crate::identity::CreatedIdentityObservation>, MobStoreError> {
    let mut rows = BTreeMap::new();
    let mut after: Option<super::IdentityIntentScanCursor> = None;
    loop {
        let page = query_created_identities_page(
            conn,
            mob_id,
            after.as_ref(),
            super::IDENTITY_INTENT_SCAN_PAGE_MAX,
        )?;
        rows.extend(page.observations);
        match page.next {
            None => return Ok(rows),
            Some(next) if after.as_ref().is_none_or(|current| &next > current) => {
                after = Some(next);
            }
            Some(_) => {
                return Err(MobStoreError::Internal(format!(
                    "the created identity scan of mob '{mob_id}' returned a non-advancing cursor"
                )));
            }
        }
    }
}

/// Count every row of `mob_id`'s created identity scan inside the caller's
/// read transaction, page by page, as
/// [`crate::runtime::IdentityRecordRows`] counts a store's scan.
fn count_identity_record_rows(
    conn: &Connection,
    mob_id: &MobId,
) -> Result<crate::IdentityStoreRowCensus, MobStoreError> {
    let mut census = crate::IdentityStoreRowCensus::default();
    let mut after: Option<super::IdentityIntentScanCursor> = None;
    loop {
        let page = query_created_identities_page(
            conn,
            mob_id,
            after.as_ref(),
            super::IDENTITY_INTENT_SCAN_PAGE_MAX,
        )?;
        for observation in page.observations.values() {
            census.rows.count_row(observation);
            if let crate::identity::CreatedIdentityObservation::Created(record) = observation
                && record
                    .spec
                    .as_ref()
                    .is_some_and(|spec| !spec.tool_overrides.is_inherit())
            {
                census.tool_choices += 1;
            }
        }
        match page.next {
            None => return Ok(census),
            Some(next) if after.as_ref().is_none_or(|current| &next > current) => {
                after = Some(next);
            }
            Some(_) => {
                return Err(MobStoreError::Internal(format!(
                    "the created identity scan of mob '{mob_id}' returned a non-advancing cursor"
                )));
            }
        }
    }
}

/// One page of `mob_id`'s created identity rows, read and classified as the
/// created identity scan reads them
/// ([`super::MobIdentityStore::scan_created_identities_page`]), over the
/// caller's connection (inside its read transaction, when it holds one).
/// `limit` is in `1..=IDENTITY_INTENT_SCAN_PAGE_MAX`; the callers check it.
fn query_created_identities_page(
    conn: &Connection,
    mob_id: &MobId,
    after: Option<&super::IdentityIntentScanCursor>,
    limit: usize,
) -> Result<super::CreatedIdentityScanPage, MobStoreError> {
    let after_storage_class = after.map(super::IdentityIntentScanCursor::storage_class);
    let after_identity = after.map(super::IdentityIntentScanCursor::physical_identity);
    let fetch_limit = i64::try_from(limit.saturating_add(1))
        .map_err(|_| MobStoreError::Internal("created identity scan limit overflow".to_string()))?;
    // The prefilter leaves out in SQL only rows the classifier below
    // never reads as created: a blob row of canonical JSON whose
    // every top-level `schema_version` member (there may be none) is
    // an integer below the created schema version, a host-adopted
    // intent's row. The classifier reads the last such member of a
    // JSON object as an unsigned integer, so it answers nothing for
    // those rows. Every other row reaches it as before: a row of
    // another storage class, a row SQLite does not accept as
    // canonical JSON, and a row with a `schema_version` member of
    // any other type or value. A resume then reads the created rows
    // without reading every intent row of the mob. The CASE runs
    // `json_each` only over text `json_valid` accepted, so a
    // malformed row never fails the scan.
    let created_schema_version = i64::from(crate::identity::CREATED_IDENTITY_SCHEMA_VERSION);
    let mut stmt = conn
        .prepare(
            "SELECT typeof(agent_identity), CAST(agent_identity AS BLOB),
                    typeof(record_json), CAST(record_json AS BLOB)
             FROM mob_identity_intents
             WHERE mob_id = ?1
               AND (
                   ?2 IS NULL
                   OR typeof(agent_identity) > ?2
                   OR (
                       typeof(agent_identity) = ?2
                       AND CAST(agent_identity AS BLOB) > ?3
                   )
               )
               AND CASE
                   WHEN typeof(record_json) <> 'blob' THEN 1
                   WHEN NOT json_valid(CAST(record_json AS TEXT)) THEN 1
                   ELSE EXISTS (
                       SELECT 1
                       FROM json_each(CAST(mob_identity_intents.record_json AS TEXT))
                           AS member
                       WHERE member.key = 'schema_version'
                         AND NOT (member.type = 'integer' AND member.value < ?5)
                   )
               END
             ORDER BY typeof(agent_identity), CAST(agent_identity AS BLOB)
             LIMIT ?4",
        )
        .map_err(se)?;
    let rows = stmt
        .query_map(
            params![
                mob_id.as_str(),
                after_storage_class,
                after_identity,
                fetch_limit,
                created_schema_version
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Vec<u8>>(3)?,
                ))
            },
        )
        .map_err(se)?;
    let mut selected = rows.collect::<Result<Vec<_>, _>>().map_err(se)?;
    let has_more = selected.len() > limit;
    if has_more {
        selected.pop();
    }
    let next = if has_more {
        let Some((identity_type, identity_bytes, ..)) = selected.last() else {
            return Err(MobStoreError::Internal(
                "created identity scan continuation has no returned row".to_string(),
            ));
        };
        Some(super::IdentityIntentScanCursor::new(
            identity_type.clone(),
            identity_bytes.clone(),
        ))
    } else {
        None
    };
    let mut observations = BTreeMap::new();
    for (identity_type, identity_bytes, storage_type, bytes) in selected {
        // A row of another storage class than this build writes is
        // unreadable for the identity its key names: the intent
        // readers report it malformed, and its name is reserved,
        // never read as free.
        let observation = if storage_type == "blob" {
            let Some(observation) = crate::identity::classify_created_identity_row(&bytes) else {
                continue;
            };
            observation
        } else {
            crate::identity::CreatedIdentityObservation::Unreadable {
                evidence_digest: identity_raw_evidence_digest(&bytes),
                detail: format!(
                    "identity row uses SQLite storage class '{storage_type}', expected \
                     blob"
                ),
            }
        };
        // A row whose physical key cannot name its identity, or names
        // another identity than the row, is unreadable for the
        // identity the key names.
        let identity_key =
            decode_required_identity_text(&identity_type, identity_bytes.clone(), "agent_identity");
        let identity = AgentIdentity::from(identity_key.clone().unwrap_or_else(|_| {
            format!(
                "malformed-physical-identity:{identity_type}:{}",
                identity_raw_evidence_digest(&identity_bytes)
            )
        }));
        let observation = match observation {
            crate::identity::CreatedIdentityObservation::Created(record)
                if identity_key.is_err()
                    || record.mob_id != *mob_id
                    || record.agent_identity != identity =>
            {
                crate::identity::CreatedIdentityObservation::Unreadable {
                    evidence_digest: identity_raw_evidence_digest(&bytes),
                    detail: "created identity row does not match its physical \
                             mob/identity key"
                        .to_string(),
                }
            }
            other => other,
        };
        observations.insert(identity, observation);
    }
    Ok(super::CreatedIdentityScanPage { observations, next })
}

/// Read every journal event of the persistent mob store at `path`, in cursor
/// order, with no running mob, for
/// [`crate::MobStorage::read_definition_snapshot`]: open it read-only (a
/// missing file is never created), check its schema without migrating it,
/// and read the journal in one read transaction.
pub(crate) async fn read_definition_journal_at(
    path: PathBuf,
) -> Result<Vec<MobEvent>, crate::MobDefinitionSnapshotReadError> {
    spawn_store_work(move || read_definition_journal_at_sync(&path))
        .await
        .map_err(|error| MobStoreError::Internal(format!("sqlite task join failed: {error}")))?
}

fn read_definition_journal_at_sync(
    path: &Path,
) -> Result<Vec<MobEvent>, crate::MobDefinitionSnapshotReadError> {
    Ok(read_mob_store_file(path, query_member_binding_events)?)
}

/// Read the whole journal of the persistent mob store at `path`, its events
/// and its host records, each in cursor order, with no running mob, for
/// [`crate::MobStorage::read_stored_owner_bridge_binding`]: opened and read
/// as [`read_definition_journal_at`] reads the events, in one read
/// transaction.
pub(crate) async fn read_stored_journal_at(
    path: PathBuf,
) -> Result<MobJournal, crate::MobDefinitionSnapshotReadError> {
    spawn_store_work(move || read_stored_journal_at_sync(&path))
        .await
        .map_err(|error| MobStoreError::Internal(format!("sqlite task join failed: {error}")))?
}

fn read_stored_journal_at_sync(
    path: &Path,
) -> Result<MobJournal, crate::MobDefinitionSnapshotReadError> {
    Ok(read_mob_store_file(path, query_journal)?)
}

/// Read one page of the journal of the persistent mob store at `path`, with
/// no running mob, for [`crate::MobStorage::read_stored_events`]: the mob
/// the journal belongs to, the events whose cursor is greater than
/// `after_cursor`, in cursor order, at most `limit` of them, and the
/// journal's latest cursor.
pub(crate) async fn read_stored_events_at(
    path: PathBuf,
    after_cursor: u64,
    limit: usize,
) -> Result<(Option<MobId>, Vec<MobEvent>, u64), crate::MobStoredEventsReadError> {
    spawn_store_work(move || read_stored_events_at_sync(&path, after_cursor, limit))
        .await
        .map_err(|error| MobStoreError::Internal(format!("sqlite task join failed: {error}")))?
}

fn read_stored_events_at_sync(
    path: &Path,
    after_cursor: u64,
    limit: usize,
) -> Result<(Option<MobId>, Vec<MobEvent>, u64), crate::MobStoredEventsReadError> {
    Ok(read_mob_store_file(path, |snapshot| {
        // The page and the latest cursor are read in the one read
        // transaction, so the cursor is the journal's when the page was
        // read: the store's own poll and its latest cursor, on this
        // snapshot.
        let events = poll_events_from_connection(snapshot, after_cursor, limit)?;
        let latest_cursor = latest_event_cursor_from_connection(snapshot)?;
        // Whose journal it is, whatever the page holds: the mob its first
        // event names. It is read from the journal, which every schema
        // this read accepts has, and not from the creation record's table:
        // a store an earlier release wrote has none, and nothing is
        // migrated here.
        let mob_id = journal_mob_from_connection(snapshot)?;
        Ok((mob_id, events, latest_cursor))
    })?)
}

/// The mob the journal `conn` sees belongs to: the mob its first event
/// names. `None` for a journal that holds no event.
fn journal_mob_from_connection(conn: &Connection) -> Result<Option<MobId>, MobStoreError> {
    let first: Option<Vec<u8>> = conn
        .query_row(
            "SELECT event_json FROM mob_events ORDER BY cursor LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(se)?;
    first
        .map(|bytes| {
            decode_journal_row(&bytes).map(|row| match row {
                StoredJournalRow::Event(event) => event.mob_id,
                StoredJournalRow::Record(record) => record.mob_id,
            })
        })
        .transpose()
}

/// Read the creation record of the persistent mob store at `path`, with no
/// running mob, for [`crate::MobStorage::read_stored_creator`]: open it
/// read-only (a missing file is never created), check its schema without
/// migrating it, and read the record in one read transaction. A store an
/// earlier release wrote, whose schema holds no creation record yet, answers
/// [`StoredCreationRecord::PredatesRecords`]: nothing is migrated here.
pub(crate) async fn read_stored_creation_at(
    path: PathBuf,
) -> Result<StoredCreationRecord, crate::MobStoredCreationReadError> {
    spawn_store_work(move || read_stored_creation_at_sync(&path))
        .await
        .map_err(|error| MobStoreError::Internal(format!("sqlite task join failed: {error}")))?
}

/// What [`read_stored_creation_at`] found in a store file. The two empty
/// answers are different facts: a store that keeps creation records and
/// holds none has no mob; a store that predates them may hold a mob whose
/// creator is recorded nowhere.
pub(crate) enum StoredCreationRecord {
    /// The store's creation record, finalized or not.
    Record(MobCreationRecord),
    /// The store keeps creation records and holds none.
    NoRecord,
    /// An earlier release wrote the store: its schema has no table for
    /// creation records.
    PredatesRecords,
}

fn read_stored_creation_at_sync(
    path: &Path,
) -> Result<StoredCreationRecord, crate::MobStoredCreationReadError> {
    Ok(read_mob_store_file(path, |snapshot| {
        // The creation record's table came with a later schema than the
        // oldest one this read accepts: a store that has none holds no
        // record this read can answer.
        let has_record_table: bool = snapshot
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master
                 WHERE type = 'table' AND name = 'mob_runtime_incarnations')",
                [],
                |row| row.get(0),
            )
            .map_err(se)?;
        if !has_record_table {
            return Ok(StoredCreationRecord::PredatesRecords);
        }
        Ok(read_creation_record(snapshot)?
            .map_or(StoredCreationRecord::NoRecord, StoredCreationRecord::Record))
    })?)
}

/// Why a read-only read of a persistent mob store by its path refused or
/// failed: the cases each path reader's typed error names.
enum MobStoreFileReadFault {
    /// No store exists at the path.
    Missing { path: PathBuf },
    /// The file is not a mob store this build reads.
    ForeignSchema { path: PathBuf, detail: String },
    /// The store could not be read.
    Read(MobStoreError),
}

impl From<MobStoreError> for MobStoreFileReadFault {
    fn from(error: MobStoreError) -> Self {
        Self::Read(error)
    }
}

impl From<MobStoreFileReadFault> for crate::MobDefinitionSnapshotReadError {
    fn from(fault: MobStoreFileReadFault) -> Self {
        match fault {
            MobStoreFileReadFault::Missing { path } => Self::StoreMissing { path },
            MobStoreFileReadFault::ForeignSchema { path, detail } => {
                Self::ForeignSchema { path, detail }
            }
            MobStoreFileReadFault::Read(error) => Self::Read(error),
        }
    }
}

impl From<MobStoreFileReadFault> for crate::MobStoredEventsReadError {
    fn from(fault: MobStoreFileReadFault) -> Self {
        match fault {
            MobStoreFileReadFault::Missing { path } => Self::StoreMissing { path },
            MobStoreFileReadFault::ForeignSchema { path, detail } => {
                Self::ForeignSchema { path, detail }
            }
            MobStoreFileReadFault::Read(error) => Self::Read(error),
        }
    }
}

impl From<MobStoreFileReadFault> for crate::MobStoredCreationReadError {
    fn from(fault: MobStoreFileReadFault) -> Self {
        match fault {
            MobStoreFileReadFault::Missing { path } => Self::StoreMissing { path },
            MobStoreFileReadFault::ForeignSchema { path, detail } => {
                Self::ForeignSchema { path, detail }
            }
            MobStoreFileReadFault::Read(error) => Self::Read(error),
        }
    }
}

impl From<MobStoreFileReadFault> for crate::runtime::MemberBindingHistoryReadError {
    fn from(fault: MobStoreFileReadFault) -> Self {
        match fault {
            MobStoreFileReadFault::Missing { path } => Self::StoreMissing { path },
            MobStoreFileReadFault::ForeignSchema { path, detail } => {
                Self::ForeignSchema { path, detail }
            }
            MobStoreFileReadFault::Read(error) => Self::Read(error),
        }
    }
}

impl From<MobStoreFileReadFault> for crate::runtime::IdentityRecordRowsReadError {
    fn from(fault: MobStoreFileReadFault) -> Self {
        match fault {
            MobStoreFileReadFault::Missing { path } => Self::StoreMissing { path },
            MobStoreFileReadFault::ForeignSchema { path, detail } => {
                Self::ForeignSchema { path, detail }
            }
            MobStoreFileReadFault::Read(error) => Self::Read(error),
        }
    }
}

/// Read the persistent mob store at `path` with no running mob: open it
/// read-only (a missing file is never created), check its schema without
/// migrating it, and run `read` inside one read transaction, so every read
/// sees the snapshot whose schema the check verified. Nothing here takes a
/// lease, a fence or a write lock, and nothing is written; a read-only open
/// of a database in WAL mode may still touch its `-wal`/`-shm` sidecars.
fn read_mob_store_file<T>(
    path: &Path,
    read: impl FnOnce(&Connection) -> Result<T, MobStoreError>,
) -> Result<T, MobStoreFileReadFault> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(MobStoreFileReadFault::Missing {
                path: path.to_path_buf(),
            });
        }
        Err(error) => {
            return Err(MobStoreFileReadFault::Read(MobStoreError::ReadFailed(
                format!("mob store {} is unavailable: {error}", path.display()),
            )));
        }
    }
    let conn = meerkat_sqlite::open_with(
        path,
        meerkat_sqlite::ConnectionProfile::ReadOnly,
        door_options(path, meerkat_sqlite::OpenOptions::default()),
    )
    .map_err(|error| mob_store_file_refusal(path, error))?;
    let snapshot = conn.unchecked_transaction().map_err(engine_error)?;
    // The schema check runs inside the read transaction, so the reads below
    // see the schema it verified. It refuses and never migrates.
    match meerkat_sqlite::preflight_domain_version(&snapshot, &MOB_DOMAIN) {
        Ok(Some(_)) => {}
        Ok(None) => {
            return Err(MobStoreFileReadFault::ForeignSchema {
                path: path.to_path_buf(),
                detail: "the file carries no mob schema".to_string(),
            });
        }
        Err(error) => return Err(mob_store_file_refusal(path, error)),
    }
    let value = read(&snapshot)?;
    snapshot.commit().map_err(engine_error)?;
    Ok(value)
}

/// A store this build does not read is a typed refusal; a store that could
/// not be read for a reason that passes by itself answers
/// [`MobStoreError::Unavailable`] ([`passes_by_itself`]); any other failure
/// is a read failure.
fn mob_store_file_refusal(
    path: &Path,
    error: meerkat_sqlite::SqliteStoreError,
) -> MobStoreFileReadFault {
    use meerkat_sqlite::SqliteStoreError as Sqlite;
    match error {
        Sqlite::SchemaFromTheFuture { .. }
        | Sqlite::UnsupportedSchemaPredecessor { .. }
        | Sqlite::SchemaFingerprintMismatch { .. }
        | Sqlite::CurrentSchemaMismatch { .. }
        | Sqlite::UnledgeredDomainObjects { .. }
        | Sqlite::LedgerMalformed { .. }
        | Sqlite::UnsupportedDatabaseFile { .. } => MobStoreFileReadFault::ForeignSchema {
            path: path.to_path_buf(),
            detail: error.to_string(),
        },
        Sqlite::Sqlite(rusqlite::Error::SqliteFailure(failure, _))
            if failure.code == rusqlite::ErrorCode::NotADatabase =>
        {
            MobStoreFileReadFault::ForeignSchema {
                path: path.to_path_buf(),
                detail: "the file is not a SQLite database".to_string(),
            }
        }
        other if passes_by_itself(&other) => {
            MobStoreFileReadFault::Read(MobStoreError::Unavailable(format!(
                "mob store {} could not be read now: {other}",
                path.display()
            )))
        }
        other => MobStoreFileReadFault::Read(MobStoreError::ReadFailed(format!(
            "mob store {} could not be read: {other}",
            path.display()
        ))),
    }
}

/// Keep the inputs to definition authority and JournalFold. Both read
/// only structural anchors. The history also takes its cursor from the
/// last event (even one from another mob), never a trailing host record.
fn query_file_binding_history_events(conn: &Connection) -> Result<Vec<MobEvent>, MobStoreError> {
    let mut events = Vec::new();
    visit_member_binding_events_from(conn, 0, |event| {
        // Once a later event has decoded, a previous non-anchor is no
        // longer needed for the cursor. Retain anchors from every mob.
        if events
            .last()
            .is_some_and(|last: &MobEvent| !identity_structural_projection_is_anchor(&last.kind))
        {
            events.pop();
        }
        events.push(event);
    })?;
    Ok(events)
}

/// Every journal event, in cursor order; every row must decode.
fn query_member_binding_events(conn: &Connection) -> Result<Vec<MobEvent>, MobStoreError> {
    query_member_binding_events_from(conn, 0)
}

/// Every journal row, in cursor order: the events and the host records.
/// Every row must decode; the error of one that does not names its cursor.
fn query_journal(conn: &Connection) -> Result<MobJournal, MobStoreError> {
    query_journal_with(conn, se)
}

// Replay classifies busy/locked engine errors separately. The file reader
// uses its own mapping while sharing the same scan and row decoder.
fn query_journal_with(
    conn: &Connection,
    map_error: impl Fn(rusqlite::Error) -> MobStoreError + Copy,
) -> Result<MobJournal, MobStoreError> {
    let mut statement = conn
        .prepare("SELECT cursor, event_json FROM mob_events ORDER BY cursor")
        .map_err(map_error)?;
    let mut rows = statement.query([]).map_err(map_error)?;
    let mut events = Vec::new();
    let mut records = Vec::new();
    while let Some(row) = rows.next().map_err(map_error)? {
        let (cursor, bytes) = journal_columns(row).map_err(map_error)?;
        match decode_journal_row_at(cursor, bytes)? {
            StoredJournalRow::Event(event) => events.push(event),
            StoredJournalRow::Record(record) => records.push(record),
        }
    }
    Ok(MobJournal::new(events, records))
}

/// The journal events whose cursor is at least `from_cursor`, in cursor
/// order, read through the cursor key; every row must decode, and the error
/// of one that does not names its cursor.
fn query_member_binding_events_from(
    conn: &Connection,
    from_cursor: u64,
) -> Result<Vec<MobEvent>, MobStoreError> {
    let mut events = Vec::new();
    visit_member_binding_events_from(conn, from_cursor, |event| events.push(event))?;
    Ok(events)
}

fn visit_member_binding_events_from(
    conn: &Connection,
    from_cursor: u64,
    mut visit: impl FnMut(MobEvent),
) -> Result<(), MobStoreError> {
    // A cursor past the SQLite key domain selects no row.
    let from_cursor = i64::try_from(from_cursor).unwrap_or(i64::MAX);
    let mut statement = conn
        .prepare("SELECT cursor, event_json FROM mob_events WHERE cursor >= ?1 ORDER BY cursor")
        .map_err(se)?;
    let mut rows = statement.query(params![from_cursor]).map_err(se)?;
    while let Some(row) = rows.next().map_err(se)? {
        let (cursor, bytes) = journal_columns(row).map_err(se)?;
        // A host's record is no member binding event.
        if let Some(event) = decode_event_row_at(cursor, bytes)? {
            visit(event);
        }
    }
    Ok(())
}

/// Read the structural journal events whose cursor is at least
/// `from_cursor` and `mob_id`'s identity intent rows in one read
/// transaction, so a member binding history and its intent-row fact come
/// from one snapshot. Reads only; every event row read must decode.
fn read_member_binding_journal_snapshot(
    conn: &Connection,
    mob_id: &MobId,
    from_cursor: u64,
) -> Result<super::MemberBindingJournalRead, MobStoreError> {
    let snapshot = conn.unchecked_transaction().map_err(se)?;
    let events = query_member_binding_events_from(&snapshot, from_cursor)?;
    let intent_rows = query_member_binding_intent_rows(&snapshot, mob_id)?;
    snapshot.commit().map_err(se)?;
    Ok(super::MemberBindingJournalRead {
        events,
        intent_rows,
    })
}

/// How each of `mob_id`'s identity intent rows reads, each classified as
/// `observe_identity_intent` classifies it, inside the caller's read
/// transaction.
fn query_member_binding_intent_rows(
    conn: &Connection,
    mob_id: &MobId,
) -> Result<BTreeMap<AgentIdentity, crate::runtime::MemberIdentityManagement>, MobStoreError> {
    let identities = {
        let mut statement = conn
            .prepare(
                "SELECT agent_identity, typeof(record_json), CAST(record_json AS BLOB)
                 FROM mob_identity_intents WHERE mob_id = ?1",
            )
            .map_err(se)?;
        let rows = statement
            .query_map(params![mob_id.as_str()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            })
            .map_err(se)?;
        rows.map(|row| {
            row.map(|(identity, storage_type, bytes)| {
                (AgentIdentity::from(identity), storage_type, bytes)
            })
            .map_err(se)
        })
        .collect::<Result<Vec<_>, _>>()?
    };
    let mut intent_rows = BTreeMap::new();
    for (identity, storage_type, bytes) in identities {
        // A created entry's row is MobMachine's to drive; one this build
        // cannot read, or one that seals another mob or identity than its
        // physical key names, is unreadable, as the created scan reads it.
        if storage_type == "blob"
            && let Some(created) = crate::identity::classify_created_identity_row(&bytes)
        {
            let management = match &created {
                crate::identity::CreatedIdentityObservation::Created(record)
                    if record.mob_id != *mob_id || record.agent_identity != identity =>
                {
                    crate::runtime::MemberIdentityManagement::IntentUnreadable
                }
                created => super::created_row_management(created),
            };
            intent_rows.insert(identity, management);
            continue;
        }
        let observation = query_identity_intent_observation(conn, mob_id, &identity)?;
        if let Some(management) = super::intent_row_management(&observation) {
            intent_rows.insert(identity, management);
        }
    }
    Ok(intent_rows)
}

fn query_identity_structural_event_log(
    conn: &Connection,
    mob_id: &MobId,
) -> Result<IdentityStructuralEventLog, MobStoreError> {
    let mut statement = conn
        .prepare(
            "SELECT cursor, typeof(mob_id), CAST(mob_id AS BLOB),
                    typeof(event_json), event_json
             FROM mob_events
             WHERE mob_id = ?1
                OR mob_id IS NULL
                OR typeof(mob_id) <> 'text'
                OR length(mob_id) = 0
                OR trim(mob_id) <> mob_id
             ORDER BY cursor",
        )
        .map_err(se)?;
    let rows = statement
        .query_map(params![mob_id.as_str()], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<Vec<u8>>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, rusqlite::types::Value>(4)?,
            ))
        })
        .map_err(se)?;
    let mut events = Vec::new();
    let mut resettable_malformed: Option<(String, String)> = None;
    let mut unordered_malformed: Option<(String, String)> = None;
    for row in rows {
        let (physical_cursor, route_type, route_bytes, storage_type, raw) = row.map_err(se)?;
        let raw_bytes = match raw {
            rusqlite::types::Value::Blob(bytes) => bytes,
            rusqlite::types::Value::Text(text) => text.into_bytes(),
            rusqlite::types::Value::Integer(value) => value.to_string().into_bytes(),
            rusqlite::types::Value::Real(value) => value.to_string().into_bytes(),
            rusqlite::types::Value::Null => Vec::new(),
        };
        let evidence_digest = identity_raw_evidence_digest(&raw_bytes);
        let physical_route = match (route_type.as_str(), route_bytes) {
            ("text", Some(bytes)) => match String::from_utf8(bytes) {
                Ok(route) if !route.is_empty() && route.trim() == route => Ok(Some(route)),
                Ok(_) => Err("mob event row has a non-canonical physical mob route".to_string()),
                Err(error) => Err(format!(
                    "mob event physical mob route is not UTF-8: {error}"
                )),
            },
            ("null", None) => Ok(None),
            (observed, _) => Err(format!(
                "mob event physical mob route uses SQLite storage class '{observed}', expected text or null"
            )),
        };
        if physical_route
            .as_ref()
            .ok()
            .and_then(|route| route.as_deref())
            .is_some_and(|route| route != mob_id.as_str())
        {
            continue;
        }
        if !matches!(physical_route.as_ref(), Ok(Some(_)))
            && stored_event_envelope_mob_id(&raw_bytes)
                .as_deref()
                .is_some_and(|route| route != mob_id.as_str())
        {
            continue;
        }
        let physical_route = match physical_route {
            Ok(route) => route,
            Err(detail) => {
                resettable_malformed.get_or_insert_with(|| (evidence_digest.clone(), detail));
                None
            }
        };

        let cursor = match u64::try_from(physical_cursor)
            .ok()
            .filter(|cursor| *cursor > 0)
        {
            Some(cursor) => cursor,
            None => {
                unordered_malformed.get_or_insert_with(|| {
                    (
                        evidence_digest,
                        format!("mob event row has invalid physical cursor {physical_cursor}"),
                    )
                });
                continue;
            }
        };
        if storage_type != "blob" {
            resettable_malformed.get_or_insert_with(|| {
                (
                    evidence_digest,
                    format!(
                        "mob event row uses SQLite storage class '{storage_type}', expected blob"
                    ),
                )
            });
            continue;
        }
        let decoded = match decode_stored_journal_row(&raw_bytes) {
            Ok(decoded) => decoded,
            Err(error) => {
                resettable_malformed.get_or_insert_with(|| {
                    (
                        evidence_digest,
                        format!("mob event row is malformed or unsupported: {error}"),
                    )
                });
                continue;
            }
        };
        let (decoded_mob_id, decoded_cursor) = match &decoded {
            StoredJournalRow::Event(event) => (&event.mob_id, event.cursor),
            StoredJournalRow::Record(record) => (&record.mob_id, record.cursor),
        };
        if decoded_mob_id != mob_id {
            if physical_route.is_some() {
                resettable_malformed.get_or_insert_with(|| {
                    (
                        evidence_digest,
                        format!(
                            "mob event physical mob route '{mob_id}' differs from payload mob '{decoded_mob_id}'",
                        ),
                    )
                });
            }
            continue;
        }
        if decoded_cursor != cursor {
            resettable_malformed.get_or_insert_with(|| {
                (
                    evidence_digest,
                    format!(
                        "mob event row cursor mismatch: physical={cursor} payload={decoded_cursor}",
                    ),
                )
            });
            continue;
        }
        // A host's record is a well-formed journal row and no structural
        // event: it is neither evidence of a malformed log nor part of it.
        let StoredJournalRow::Event(decoded) = decoded else {
            continue;
        };
        if matches!(&decoded.kind, MobEventKind::MobReset) {
            // A valid, physically ordered reset is a content epoch boundary.
            // Earlier target-routed or unattributable structural garbage can
            // no longer affect the post-reset realization.
            events.clear();
            resettable_malformed = None;
        }
        events.push(decoded);
    }
    if let Some((evidence_digest, detail)) = unordered_malformed {
        return Ok(IdentityStructuralEventLog::Malformed {
            evidence_digest,
            detail,
        });
    }
    if let Some((evidence_digest, detail)) = resettable_malformed {
        return Ok(IdentityStructuralEventLog::Malformed {
            evidence_digest,
            detail,
        });
    }
    Ok(IdentityStructuralEventLog::Valid(events))
}

fn query_identity_member_target_state(
    conn: &Connection,
    mob_id: &MobId,
    identity: &AgentIdentity,
) -> Result<IdentityMemberTargetState, MobStoreError> {
    match query_identity_structural_event_log(conn, mob_id)? {
        IdentityStructuralEventLog::Valid(events) => {
            Ok(identity_member_target_state(&events, mob_id, identity))
        }
        IdentityStructuralEventLog::Malformed {
            evidence_digest,
            detail,
        } => Ok(IdentityMemberTargetState {
            observation: IdentityMemberTargetObservation::Malformed {
                observed_version: Some(evidence_digest),
                detail,
            },
            exact_current_spawn: None,
        }),
    }
}

fn query_identity_wiring_target_state(
    conn: &Connection,
    mob_id: &MobId,
    identity: &AgentIdentity,
) -> Result<IdentityWiringTargetState, MobStoreError> {
    match query_identity_structural_event_log(conn, mob_id)? {
        IdentityStructuralEventLog::Valid(events) => {
            Ok(identity_wiring_target_state(&events, mob_id, identity))
        }
        IdentityStructuralEventLog::Malformed {
            evidence_digest,
            detail,
        } => Ok(IdentityWiringTargetState {
            observation: IdentityWiringTargetObservation::Malformed {
                observed_version: Some(evidence_digest),
                detail,
            },
        }),
    }
}

fn query_identity_receipt_observation(
    conn: &Connection,
    mob_id: &MobId,
    subject: &IdentityOperationSubject,
    slot: &IdentityOperationSlot,
) -> Result<IdentityStoredObservation<IdentityOperationReceipt>, MobStoreError> {
    let (subject_kind, subject_id, slot_kind, slot_key_version, slot_digest) =
        identity_receipt_sql_key(subject, slot)?;
    let row: Option<(
        String,
        Vec<u8>,
        String,
        Vec<u8>,
        Option<String>,
        String,
        String,
        Vec<u8>,
    )> = conn
        .query_row(
            "SELECT typeof(subject_json), CAST(subject_json AS BLOB),
                    typeof(slot_json), CAST(slot_json AS BLOB),
                    subject_identity, effect_kind,
                    typeof(receipt_json), CAST(receipt_json AS BLOB)
             FROM mob_identity_operation_receipts
             WHERE mob_id = ?1
               AND subject_kind = ?2 AND subject_id = ?3
               AND slot_kind = ?4 AND slot_key_version = ?5 AND slot_digest = ?6",
            params![
                mob_id.as_str(),
                subject_kind,
                subject_id,
                slot_kind,
                slot_key_version,
                slot_digest,
            ],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        )
        .optional()
        .map_err(se)?;
    let Some((
        subject_type,
        stored_subject_key,
        slot_type,
        stored_slot_key,
        subject_identity,
        effect_kind,
        receipt_type,
        receipt_bytes,
    )) = row
    else {
        return Ok(IdentityStoredObservation::Missing);
    };
    if subject_type != "blob"
        || slot_type != "blob"
        || stored_subject_key != serde_json::to_vec(subject).map_err(se)?
        || stored_slot_key != serde_json::to_vec(slot).map_err(se)?
    {
        return Ok(IdentityStoredObservation::Malformed {
            evidence_digest: identity_raw_evidence_digest(&receipt_bytes),
            detail: "identity operation receipt key is not canonical blob JSON".to_string(),
        });
    }
    let expected_identity = identity_receipt_subject_identity(subject);
    Ok(classify_identity_blob(
        &receipt_type,
        &receipt_bytes,
        Some(IDENTITY_OPERATION_RECEIPT_SCHEMA_VERSION),
        IdentityOperationReceipt::validate,
        |receipt| {
            if receipt.mob_id != *mob_id
                || receipt.subject != *subject
                || receipt.slot != *slot
                || receipt.effect_kind != slot.kind()
                || subject_identity.as_deref() != Some(expected_identity)
                || effect_kind != identity_operation_kind_key(receipt.effect_kind)
            {
                Err("identity operation receipt does not match its physical key".to_string())
            } else {
                Ok(())
            }
        },
    ))
}

fn query_identity_status_observation(
    conn: &Connection,
    mob_id: &MobId,
    identity: &AgentIdentity,
) -> Result<IdentityStoredObservation<IdentityConvergenceStatus>, MobStoreError> {
    let row: Option<(String, Vec<u8>)> = conn
        .query_row(
            "SELECT typeof(status_json), CAST(status_json AS BLOB)
             FROM mob_identity_statuses
             WHERE mob_id = ?1 AND agent_identity = ?2",
            params![mob_id.as_str(), identity.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(se)?;
    let Some((storage_type, bytes)) = row else {
        return Ok(IdentityStoredObservation::Missing);
    };
    Ok(classify_identity_blob(
        &storage_type,
        &bytes,
        None,
        |_| Ok(()),
        |status: &IdentityConvergenceStatus| {
            if status.identity == *identity {
                Ok(())
            } else {
                Err("identity convergence status does not match its physical key".to_string())
            }
        },
    ))
}

fn write_identity_intent(
    tx: &Transaction<'_>,
    mob_id: &MobId,
    identity: &AgentIdentity,
    record: &IdentityIntentRecord,
) -> Result<(), MobStoreError> {
    record.validate().map_err(identity_contract_error)?;
    if record.mob_id != *mob_id || record.intent.identity() != identity {
        return Err(identity_authority_blocked(
            Some(identity_raw_evidence_digest(&encode_json(record)?)),
            "identity intent write does not match its physical mob/identity key",
        ));
    }
    let (declaration_scope, session_id, lineage_id) = identity_intent_projection(record);
    tx.execute(
        "INSERT INTO mob_identity_intents
             (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(mob_id, agent_identity) DO UPDATE SET
             declaration_scope = excluded.declaration_scope,
             session_id = excluded.session_id,
             lineage_id = excluded.lineage_id,
             record_json = excluded.record_json",
        params![
            mob_id.as_str(),
            identity.as_str(),
            declaration_scope,
            session_id,
            lineage_id,
            encode_json(record)?,
        ],
    )
    .map_err(|error| sqlite_identity_write_error(error, "write identity intent"))?;
    Ok(())
}

fn recompute_sqlite_present_incident_wiring(
    tx: &Transaction<'_>,
    mob_id: &MobId,
) -> Result<(), MobStoreError> {
    let mut statement = tx
        .prepare(
            "SELECT agent_identity, typeof(record_json), CAST(record_json AS BLOB)
             FROM mob_identity_intents
             WHERE mob_id = ?1
             ORDER BY agent_identity",
        )
        .map_err(se)?;
    let rows = statement
        .query_map(params![mob_id.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })
        .map_err(se)?;
    let mut records = Vec::new();
    for row in rows {
        let (physical_identity, storage_type, bytes) = row.map_err(se)?;
        // A created entry's row (schema version 2 and later) carries no
        // host-adopted wiring: the recompute leaves it out and never rewrites
        // it, as the intent scan leaves it out, so it blocks no adoption of
        // another identity.
        if storage_type == "blob"
            && crate::identity::classify_created_identity_row(&bytes).is_some()
        {
            continue;
        }
        let record: IdentityIntentRecord = decode_json(&bytes)?;
        record.validate().map_err(|error| {
            identity_authority_blocked(
                Some(identity_raw_evidence_digest(&bytes)),
                error.to_string(),
            )
        })?;
        if record.mob_id != *mob_id || record.intent.identity().as_str() != physical_identity {
            return Err(identity_authority_blocked(
                Some(identity_raw_evidence_digest(&bytes)),
                "identity intent does not match its physical key",
            ));
        }
        records.push(record);
    }
    drop(statement);
    let all_owned = records
        .iter()
        .filter_map(|record| match &record.intent {
            IdentityIntent::Present { owned_wiring, .. } => Some(owned_wiring.iter()),
            IdentityIntent::Absent { .. } => None,
        })
        .flatten()
        .cloned()
        .collect::<BTreeSet<_>>();
    for mut record in records {
        let IdentityIntent::Present {
            identity,
            session,
            member,
            ..
        } = &record.intent
        else {
            continue;
        };
        let expected = IdentityRetirementPlan::Targets {
            session: session.clone(),
            execution: member.execution().clone(),
            incident_wiring: all_owned
                .iter()
                .filter(|edge| edge.a == *identity || edge.b == *identity)
                .cloned()
                .collect(),
        };
        if record.retirement_plan != expected {
            record.retirement_plan = expected;
            record.authority_digest = record
                .canonical_authority_digest()
                .map_err(identity_contract_error)?;
            record.validate().map_err(identity_contract_error)?;
            let identity = record.intent.identity().clone();
            write_identity_intent(tx, mob_id, &identity, &record)?;
        }
    }
    Ok(())
}

fn write_identity_lease(
    tx: &Transaction<'_>,
    mob_id: &MobId,
    identity: &AgentIdentity,
    record: &IdentityLeaseRecord,
) -> Result<(), MobStoreError> {
    let record_json = encode_json(record)?;
    let authority_digest = identity_lease_authority_digest(mob_id, identity, record)?;
    let (active_holder_id, active_incarnation_id, active_epoch, active_renewed, active_expires) =
        record
            .active
            .as_ref()
            .map_or((None, None, None, None, None), |active| {
                (
                    Some(active.holder_id.as_str()),
                    Some(active.incarnation_id.as_str()),
                    Some(u64_to_sql_key(active.epoch)),
                    Some(u64_to_sql_key(active.renewed_at_ms)),
                    Some(u64_to_sql_key(active.expires_at_ms)),
                )
            });
    tx.execute(
        "INSERT INTO mob_identity_leases
             (mob_id, agent_identity, epoch_highwater, active_holder_id,
              active_incarnation_id, active_epoch, active_renewed_at_ms,
              active_expires_at_ms, authority_digest, record_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(mob_id, agent_identity) DO UPDATE SET
             epoch_highwater = excluded.epoch_highwater,
             active_holder_id = excluded.active_holder_id,
             active_incarnation_id = excluded.active_incarnation_id,
             active_epoch = excluded.active_epoch,
             active_renewed_at_ms = excluded.active_renewed_at_ms,
             active_expires_at_ms = excluded.active_expires_at_ms,
             authority_digest = excluded.authority_digest,
             record_json = excluded.record_json",
        params![
            mob_id.as_str(),
            identity.as_str(),
            u64_to_sql_key(record.epoch_highwater),
            active_holder_id,
            active_incarnation_id,
            active_epoch,
            active_renewed,
            active_expires,
            authority_digest,
            record_json,
        ],
    )
    .map_err(|error| sqlite_identity_write_error(error, "write identity lease"))?;
    Ok(())
}

fn insert_identity_receipt(
    tx: &Transaction<'_>,
    receipt: &IdentityOperationReceipt,
) -> Result<(), MobStoreError> {
    let (_, _, subject_key, slot_key) = identity_receipt_keys(&receipt.subject, &receipt.slot)?;
    let (subject_kind, subject_id, slot_kind, slot_key_version, slot_digest) =
        identity_receipt_sql_key(&receipt.subject, &receipt.slot)?;
    let subject_identity = identity_receipt_subject_identity(&receipt.subject);
    tx.execute(
        "INSERT INTO mob_identity_operation_receipts
             (mob_id, subject_kind, subject_id, slot_kind, slot_key_version, slot_digest,
              subject_json, slot_json, subject_identity, effect_kind,
              receipt_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            receipt.mob_id.as_str(),
            subject_kind,
            subject_id,
            slot_kind,
            slot_key_version,
            slot_digest,
            subject_key,
            slot_key,
            subject_identity,
            identity_operation_kind_key(receipt.effect_kind),
            encode_json(receipt)?,
        ],
    )
    .map_err(|error| sqlite_identity_write_error(error, "insert identity operation receipt"))?;
    Ok(())
}

#[async_trait]
impl MobIdentityStore for SqliteMobIdentityStore {
    // Canonical: `SqliteMobStores::open` canonicalizes the path that
    // `identity_store` hands on (see `identity_incarnation_custody`).
    fn incarnation_custody_store(&self) -> Option<&Path> {
        Some(&self.path)
    }

    #[cfg(feature = "runtime-adapter")]
    fn prepare_runtime_write_fence(
        &self,
        permit: IdentityActuationPermit,
        expected_session: DesiredSessionTarget,
        observed: &meerkat_runtime::RuntimeSessionLifecycleObservation,
    ) -> Result<Arc<dyn meerkat_runtime::RuntimeStoreWriteFence>, MobStoreError> {
        validate_identity_runtime_target_binding(&permit, &expected_session, observed)?;
        Ok(Arc::new(SqliteIdentityRuntimeWriteFence {
            path: self.path.clone(),
            store_instance_id: self.store_instance_id.clone(),
            clock: Arc::clone(&self.clock),
            permit,
            expected_session,
        }))
    }

    async fn observe_identity_intent(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<IdentityStoredObservation<IdentityIntentRecord>, MobStoreError> {
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let identity = identity.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            query_identity_intent_observation(&conn, &mob_id, &identity)
        })
        .await
    }

    async fn adopt_member_identity_declaration(
        &self,
        request: &AdoptMemberIdentityDeclaration,
        compiled: &IdentityIntentRecord,
    ) -> Result<IdentityAdoptionOutcome, MobStoreError> {
        request.validate().map_err(identity_contract_error)?;
        compiled.validate().map_err(identity_contract_error)?;
        let IdentityIntent::Present {
            identity,
            session,
            member,
            wiring_custody,
            owned_wiring,
        } = &compiled.intent
        else {
            return Err(identity_authority_blocked(
                None,
                "identity adoption compiled an absent desired intent",
            ));
        };
        if compiled.mob_id != request.mob_id
            || identity != &request.agent_identity
            || compiled.intent_revision != 1
            || compiled.declaration_scope.as_ref() != Some(&request.declaration_scope)
            || compiled.declaration_revision != Some(request.declaration_revision)
            || session != &request.session
            || member.material.profile_name != request.member.profile_name
            || member.material.execution != request.member.execution
            || wiring_custody != &request.wiring_custody
            || owned_wiring != &request.owned_wiring
        {
            return Err(identity_authority_blocked(
                None,
                "compiled identity adoption record does not match the explicit request",
            ));
        }
        let request_digest = request
            .canonical_digest()
            .map_err(identity_contract_error)?;
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let request = request.clone();
        let compiled = compiled.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            let existing_receipt: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT CAST(receipt_json AS BLOB)
                     FROM mob_identity_adoption_receipts
                     WHERE mob_id = ?1 AND request_id = ?2",
                    params![request.mob_id.as_str(), request.request_id.as_str()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            if let Some(bytes) = existing_receipt {
                let receipt: IdentityAdoptionReceipt = decode_json(&bytes)?;
                receipt.validate().map_err(|error| {
                    identity_authority_blocked(
                        Some(identity_raw_evidence_digest(&bytes)),
                        error.to_string(),
                    )
                })?;
                if receipt.mob_id != request.mob_id
                    || receipt.request_id != request.request_id
                    || receipt.agent_identity != request.agent_identity
                {
                    return Err(identity_authority_blocked(
                        Some(identity_raw_evidence_digest(&bytes)),
                        "identity adoption receipt does not match its physical key",
                    ));
                }
                return if receipt.request_digest == request_digest {
                    Ok(receipt.outcome)
                } else {
                    Ok(IdentityAdoptionOutcome::RequestConflict {
                        request_id: request.request_id,
                    })
                };
            }
            let outcome = match query_identity_intent_observation(
                &tx,
                &request.mob_id,
                &request.agent_identity,
            )? {
                IdentityStoredObservation::Valid(current) => {
                    IdentityAdoptionOutcome::PreconditionConflict {
                        actual_revision: current.intent_revision,
                    }
                }
                IdentityStoredObservation::Missing => {
                    write_identity_intent(
                        &tx,
                        &request.mob_id,
                        &request.agent_identity,
                        &compiled,
                    )?;
                    recompute_sqlite_present_incident_wiring(&tx, &request.mob_id)?;
                    IdentityAdoptionOutcome::Adopted {
                        desired_revision: 1,
                    }
                }
                IdentityStoredObservation::Unsupported {
                    evidence_digest,
                    detail,
                }
                | IdentityStoredObservation::Malformed {
                    evidence_digest,
                    detail,
                } => {
                    return Err(identity_authority_blocked(Some(evidence_digest), detail));
                }
            };
            let receipt = IdentityAdoptionReceipt::new(&request, outcome.clone())
                .map_err(identity_contract_error)?;
            tx.execute(
                "INSERT INTO mob_identity_adoption_receipts
                     (mob_id, request_id, agent_identity, request_digest, receipt_json)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    request.mob_id.as_str(),
                    request.request_id.as_str(),
                    request.agent_identity.as_str(),
                    receipt.request_digest,
                    encode_json(&receipt)?,
                ],
            )
            .map_err(|error| {
                sqlite_identity_write_error(error, "insert identity adoption receipt")
            })?;
            tx.commit().map_err(se)?;
            Ok(outcome)
        })
        .await
    }

    async fn apply_member_tool_declaration(
        &self,
        request: &ApplyMemberToolDeclaration,
    ) -> Result<MemberToolCommitOutcome, MobStoreError> {
        request.validate().map_err(identity_contract_error)?;
        let request_digest = request
            .canonical_digest()
            .map_err(identity_contract_error)?;
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let clock = Arc::clone(&self.clock);
        let request = request.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let committed_at_ms = clock.now_ms()?;
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            let existing: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT CAST(receipt_json AS BLOB)
                     FROM mob_identity_intent_mutation_receipts
                     WHERE mob_id = ?1 AND request_id = ?2",
                    params![request.mob_id.as_str(), request.request_id.as_str()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            if let Some(bytes) = existing {
                let receipt: IdentityIntentMutationReceipt = decode_json(&bytes)?;
                receipt.validate().map_err(|error| {
                    identity_authority_blocked(
                        Some(identity_raw_evidence_digest(&bytes)),
                        error.to_string(),
                    )
                })?;
                if receipt.mob_id != request.mob_id
                    || receipt.request_id != request.request_id
                    || receipt.agent_identity != request.agent_identity
                {
                    return Err(identity_authority_blocked(
                        Some(identity_raw_evidence_digest(&bytes)),
                        "identity intent mutation receipt does not match its physical key",
                    ));
                }
                return if receipt.request_digest == request_digest {
                    Ok(receipt.outcome)
                } else {
                    Ok(MemberToolCommitOutcome::RequestConflict {
                        request_id: request.request_id,
                    })
                };
            }

            let current =
                query_identity_intent_observation(&tx, &request.mob_id, &request.agent_identity)?;
            let (outcome, next) = match current {
                IdentityStoredObservation::Valid(current) => {
                    prepare_member_tool_intent_mutation(&current, &request, committed_at_ms)
                        .map_err(identity_contract_error)?
                }
                IdentityStoredObservation::Missing => (MemberToolCommitOutcome::MemberAbsent, None),
                IdentityStoredObservation::Unsupported {
                    evidence_digest,
                    detail,
                } => {
                    return Err(identity_authority_blocked(Some(evidence_digest), detail));
                }
                IdentityStoredObservation::Malformed {
                    evidence_digest,
                    detail,
                } => {
                    return Err(identity_authority_blocked(Some(evidence_digest), detail));
                }
            };
            let receipt = IdentityIntentMutationReceipt::new(&request, outcome.clone())
                .map_err(identity_contract_error)?;
            if let Some(next) = next {
                write_identity_intent(&tx, &request.mob_id, &request.agent_identity, &next)?;
            }
            tx.execute(
                "INSERT INTO mob_identity_intent_mutation_receipts
                     (mob_id, request_id, agent_identity, request_digest, receipt_json)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    request.mob_id.as_str(),
                    request.request_id.as_str(),
                    request.agent_identity.as_str(),
                    receipt.request_digest,
                    encode_json(&receipt)?,
                ],
            )
            .map_err(|error| {
                sqlite_identity_write_error(error, "insert identity intent mutation receipt")
            })?;
            tx.commit().map_err(se)?;
            Ok(outcome)
        })
        .await
    }

    async fn resolve_identity_convergence_block(
        &self,
        request: &ResolveIdentityConvergenceBlock,
        actual_active_revision: u64,
    ) -> Result<IdentityConvergenceResolutionOutcome, MobStoreError> {
        request.validate().map_err(identity_contract_error)?;
        let request_digest = request
            .canonical_digest()
            .map_err(identity_contract_error)?;
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let clock = Arc::clone(&self.clock);
        let request = request.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let committed_at_ms = clock.now_ms()?;
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            let existing: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT CAST(receipt_json AS BLOB)
                     FROM mob_identity_convergence_resolution_receipts
                     WHERE mob_id = ?1 AND request_id = ?2",
                    params![request.mob_id.as_str(), request.request_id.as_str()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            if let Some(bytes) = existing {
                let receipt: IdentityConvergenceResolutionReceipt = decode_json(&bytes)?;
                receipt.validate().map_err(|error| {
                    identity_authority_blocked(
                        Some(identity_raw_evidence_digest(&bytes)),
                        error.to_string(),
                    )
                })?;
                if receipt.mob_id != request.mob_id
                    || receipt.request_id != request.request_id
                    || receipt.agent_identity != request.agent_identity
                {
                    return Err(identity_authority_blocked(
                        Some(identity_raw_evidence_digest(&bytes)),
                        "identity convergence resolution receipt does not match its physical key",
                    ));
                }
                return if receipt.request_digest == request_digest {
                    Ok(receipt.outcome)
                } else {
                    Ok(IdentityConvergenceResolutionOutcome::RequestConflict {
                        request_id: request.request_id,
                    })
                };
            }

            let current =
                query_identity_intent_observation(&tx, &request.mob_id, &request.agent_identity)?;
            let (outcome, next) = match current {
                IdentityStoredObservation::Valid(current) => {
                    prepare_identity_convergence_resolution(
                        &current,
                        &request,
                        actual_active_revision,
                        committed_at_ms,
                    )
                    .map_err(identity_contract_error)?
                }
                IdentityStoredObservation::Missing => {
                    (IdentityConvergenceResolutionOutcome::MemberAbsent, None)
                }
                IdentityStoredObservation::Unsupported {
                    evidence_digest,
                    detail,
                } => {
                    return Err(identity_authority_blocked(Some(evidence_digest), detail));
                }
                IdentityStoredObservation::Malformed {
                    evidence_digest,
                    detail,
                } => {
                    return Err(identity_authority_blocked(Some(evidence_digest), detail));
                }
            };
            let receipt = IdentityConvergenceResolutionReceipt::new(&request, outcome.clone())
                .map_err(identity_contract_error)?;
            if let Some(next) = next {
                write_identity_intent(&tx, &request.mob_id, &request.agent_identity, &next)?;
            }
            tx.execute(
                "INSERT INTO mob_identity_convergence_resolution_receipts
                     (mob_id, request_id, agent_identity, request_digest, receipt_json)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    request.mob_id.as_str(),
                    request.request_id.as_str(),
                    request.agent_identity.as_str(),
                    receipt.request_digest,
                    encode_json(&receipt)?,
                ],
            )
            .map_err(|error| {
                sqlite_identity_write_error(error, "insert identity convergence resolution receipt")
            })?;
            tx.commit().map_err(se)?;
            Ok(outcome)
        })
        .await
    }

    async fn list_identity_intents(
        &self,
        mob_id: &MobId,
    ) -> Result<
        BTreeMap<AgentIdentity, IdentityStoredObservation<IdentityIntentRecord>>,
        MobStoreError,
    > {
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            let mut stmt = conn
                .prepare(
                    "SELECT typeof(agent_identity), CAST(agent_identity AS BLOB),
                            typeof(declaration_scope), CAST(declaration_scope AS BLOB),
                            typeof(session_id), CAST(session_id AS BLOB),
                            typeof(lineage_id), CAST(lineage_id AS BLOB),
                            typeof(record_json), CAST(record_json AS BLOB)
                     FROM mob_identity_intents
                     WHERE mob_id = ?1
                     ORDER BY agent_identity",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<Vec<u8>>>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, Option<Vec<u8>>>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, Option<Vec<u8>>>(7)?,
                        row.get::<_, String>(8)?,
                        row.get::<_, Vec<u8>>(9)?,
                    ))
                })
                .map_err(se)?;
            let mut observations = BTreeMap::new();
            for row in rows {
                let (
                    identity_type,
                    identity_bytes,
                    declaration_scope_type,
                    declaration_scope_bytes,
                    session_id_type,
                    session_id_bytes,
                    lineage_id_type,
                    lineage_id_bytes,
                    storage_type,
                    bytes,
                ) = row.map_err(se)?;
                // A created entry's row (schema version 2 and later) is no
                // identity intent: the created identity scan reads it.
                if storage_type == "blob"
                    && crate::identity::classify_created_identity_row(&bytes).is_some()
                {
                    continue;
                }
                let identity_key = decode_required_identity_text(
                    &identity_type,
                    identity_bytes.clone(),
                    "agent_identity",
                );
                let identity_key_error = identity_key.as_ref().err().cloned();
                let identity = AgentIdentity::from(identity_key.unwrap_or_else(|_| {
                    format!(
                        "malformed-physical-identity:{identity_type}:{}",
                        identity_raw_evidence_digest(&identity_bytes)
                    )
                }));
                let declaration_scope = decode_optional_identity_text(
                    &declaration_scope_type,
                    declaration_scope_bytes,
                    "identity intent declaration_scope",
                );
                let session_id = decode_optional_identity_text(
                    &session_id_type,
                    session_id_bytes,
                    "identity intent session_id",
                );
                let lineage_id = decode_optional_identity_text(
                    &lineage_id_type,
                    lineage_id_bytes,
                    "identity intent lineage_id",
                );
                let projection_error = identity_key_error
                    .or_else(|| declaration_scope.as_ref().err().cloned())
                    .or_else(|| session_id.as_ref().err().cloned())
                    .or_else(|| lineage_id.as_ref().err().cloned());
                let declaration_scope = declaration_scope.unwrap_or(None);
                let session_id = session_id.unwrap_or(None);
                let lineage_id = lineage_id.unwrap_or(None);
                let observation = classify_identity_blob(
                    &storage_type,
                    &bytes,
                    Some(IDENTITY_INTENT_SCHEMA_VERSION),
                    IdentityIntentRecord::validate,
                    |record| {
                        if let Some(detail) = projection_error {
                            return Err(detail);
                        }
                        identity_intent_physical_key_matches(
                            record,
                            &mob_id,
                            &identity,
                            declaration_scope.as_deref(),
                            session_id.as_deref(),
                            lineage_id.as_deref(),
                        )
                    },
                );
                observations.insert(identity, observation);
            }
            Ok(observations)
        })
        .await
    }

    async fn scan_identity_intents_page(
        &self,
        mob_id: &MobId,
        after: Option<&super::IdentityIntentScanCursor>,
        limit: usize,
    ) -> Result<super::IdentityIntentScanPage, MobStoreError> {
        if limit == 0 || limit > super::IDENTITY_INTENT_SCAN_PAGE_MAX {
            return Err(MobStoreError::Internal(format!(
                "identity intent scan limit must be in 1..={}, got {limit}",
                super::IDENTITY_INTENT_SCAN_PAGE_MAX
            )));
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let after = after.cloned();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            let after_storage_class = after
                .as_ref()
                .map(super::IdentityIntentScanCursor::storage_class);
            let after_identity = after
                .as_ref()
                .map(super::IdentityIntentScanCursor::physical_identity);
            let fetch_limit = i64::try_from(limit.saturating_add(1)).map_err(|_| {
                MobStoreError::Internal("identity intent scan limit overflow".to_string())
            })?;
            let mut stmt = conn
                .prepare(
                    "SELECT typeof(agent_identity), CAST(agent_identity AS BLOB),
                            typeof(declaration_scope), CAST(declaration_scope AS BLOB),
                            typeof(session_id), CAST(session_id AS BLOB),
                            typeof(lineage_id), CAST(lineage_id AS BLOB),
                            typeof(record_json), CAST(record_json AS BLOB)
                     FROM mob_identity_intents
                     WHERE mob_id = ?1
                       AND (
                           ?2 IS NULL
                           OR typeof(agent_identity) > ?2
                           OR (
                               typeof(agent_identity) = ?2
                               AND CAST(agent_identity AS BLOB) > ?3
                           )
                       )
                     ORDER BY typeof(agent_identity), CAST(agent_identity AS BLOB)
                     LIMIT ?4",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(
                    params![
                        mob_id.as_str(),
                        after_storage_class,
                        after_identity,
                        fetch_limit
                    ],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Vec<u8>>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Option<Vec<u8>>>(3)?,
                            row.get::<_, String>(4)?,
                            row.get::<_, Option<Vec<u8>>>(5)?,
                            row.get::<_, String>(6)?,
                            row.get::<_, Option<Vec<u8>>>(7)?,
                            row.get::<_, String>(8)?,
                            row.get::<_, Vec<u8>>(9)?,
                        ))
                    },
                )
                .map_err(se)?;
            let mut selected = rows.collect::<Result<Vec<_>, _>>().map_err(se)?;
            let has_more = selected.len() > limit;
            if has_more {
                selected.pop();
            }
            let next = if has_more {
                let Some((identity_type, identity_bytes, ..)) = selected.last() else {
                    return Err(MobStoreError::Internal(
                        "identity intent scan continuation has no returned row".to_string(),
                    ));
                };
                Some(super::IdentityIntentScanCursor::new(
                    identity_type.clone(),
                    identity_bytes.clone(),
                ))
            } else {
                None
            };

            let mut observations = BTreeMap::new();
            for (
                identity_type,
                identity_bytes,
                declaration_scope_type,
                declaration_scope_bytes,
                session_id_type,
                session_id_bytes,
                lineage_id_type,
                lineage_id_bytes,
                storage_type,
                bytes,
            ) in selected
            {
                // A created entry's row (schema version 2 and later) is no
                // identity intent: the created identity scan reads it.
                if storage_type == "blob"
                    && crate::identity::classify_created_identity_row(&bytes).is_some()
                {
                    continue;
                }
                let identity_key = decode_required_identity_text(
                    &identity_type,
                    identity_bytes.clone(),
                    "agent_identity",
                );
                let identity_key_error = identity_key.as_ref().err().cloned();
                let identity = AgentIdentity::from(identity_key.unwrap_or_else(|_| {
                    format!(
                        "malformed-physical-identity:{identity_type}:{}",
                        identity_raw_evidence_digest(&identity_bytes)
                    )
                }));
                let declaration_scope = decode_optional_identity_text(
                    &declaration_scope_type,
                    declaration_scope_bytes,
                    "identity intent declaration_scope",
                );
                let session_id = decode_optional_identity_text(
                    &session_id_type,
                    session_id_bytes,
                    "identity intent session_id",
                );
                let lineage_id = decode_optional_identity_text(
                    &lineage_id_type,
                    lineage_id_bytes,
                    "identity intent lineage_id",
                );
                let projection_error = identity_key_error
                    .or_else(|| declaration_scope.as_ref().err().cloned())
                    .or_else(|| session_id.as_ref().err().cloned())
                    .or_else(|| lineage_id.as_ref().err().cloned());
                let declaration_scope = declaration_scope.unwrap_or(None);
                let session_id = session_id.unwrap_or(None);
                let lineage_id = lineage_id.unwrap_or(None);
                let observation = classify_identity_blob(
                    &storage_type,
                    &bytes,
                    Some(IDENTITY_INTENT_SCHEMA_VERSION),
                    IdentityIntentRecord::validate,
                    |record| {
                        if let Some(detail) = projection_error {
                            return Err(detail);
                        }
                        identity_intent_physical_key_matches(
                            record,
                            &mob_id,
                            &identity,
                            declaration_scope.as_deref(),
                            session_id.as_deref(),
                            lineage_id.as_deref(),
                        )
                    },
                );
                observations.insert(identity, observation);
            }
            Ok(super::IdentityIntentScanPage { observations, next })
        })
        .await
    }

    async fn scan_created_identities_page(
        &self,
        mob_id: &MobId,
        after: Option<&super::IdentityIntentScanCursor>,
        limit: usize,
    ) -> Result<super::CreatedIdentityScanPage, MobStoreError> {
        if limit == 0 || limit > super::IDENTITY_INTENT_SCAN_PAGE_MAX {
            return Err(MobStoreError::Internal(format!(
                "created identity scan limit must be in 1..={}, got {limit}",
                super::IDENTITY_INTENT_SCAN_PAGE_MAX
            )));
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let after = after.cloned();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            query_created_identities_page(&conn, &mob_id, after.as_ref(), limit)
        })
        .await
    }

    async fn observe_identity_lease(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<IdentityStoredObservation<IdentityLeaseRecord>, MobStoreError> {
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let identity = identity.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            query_identity_lease_observation(&conn, &mob_id, &identity)
        })
        .await
    }

    async fn claim_or_renew_identity_lease(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
        holder_id: &str,
        incarnation_id: &str,
        ttl_ms: u64,
    ) -> Result<IdentityLeaseClaimOutcome, MobStoreError> {
        validate_identity_store_text("mob_id", mob_id.as_str())?;
        validate_identity_store_text("identity", identity.as_str())?;
        validate_identity_store_text("holder_id", holder_id)?;
        validate_identity_store_text("incarnation_id", incarnation_id)?;
        if ttl_ms == 0 || ttl_ms > IDENTITY_LEASE_MAX_TTL_MS {
            return Err(identity_contract_error(
                IdentityIntentError::InvalidLeaseLifetime,
            ));
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let clock = Arc::clone(&self.clock);
        let mob_id = mob_id.clone();
        let identity = identity.clone();
        let holder_id = holder_id.to_string();
        let incarnation_id = incarnation_id.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            // Time is sampled only after the writer lock is held, so a queued
            // claimant cannot author a lease that was already stale at commit.
            let observed_at_ms = clock.now_ms()?;
            let expires_at_ms = observed_at_ms.checked_add(ttl_ms).ok_or_else(|| {
                MobStoreError::WriteFailed("identity lease expiry overflow".to_string())
            })?;
            let current = query_identity_lease_authority(&tx, &mob_id, &identity)?;
            if let Some(record) = &current
                && let Some(active) = &record.active
                && observed_at_ms < active.expires_at_ms
            {
                if active.holder_id != holder_id || active.incarnation_id != incarnation_id {
                    return Ok(IdentityLeaseClaimOutcome::HeldByOther(active.clone()));
                }
                if observed_at_ms < active.renewed_at_ms {
                    return Err(MobStoreError::WriteFailed(
                        "identity lease clock regressed before the last renewal".to_string(),
                    ));
                }
                let claim = IdentityLeaseClaim {
                    holder_id,
                    incarnation_id,
                    epoch: active.epoch,
                    renewed_at_ms: observed_at_ms,
                    expires_at_ms,
                };
                let record = IdentityLeaseRecord {
                    schema_version: IDENTITY_LEASE_SCHEMA_VERSION,
                    epoch_highwater: record.epoch_highwater,
                    active: Some(claim.clone()),
                };
                record.validate().map_err(identity_contract_error)?;
                write_identity_lease(&tx, &mob_id, &identity, &record)?;
                tx.commit().map_err(se)?;
                return Ok(IdentityLeaseClaimOutcome::Renewed(claim));
            }

            let epoch = current
                .as_ref()
                .map_or(0, |record| record.epoch_highwater)
                .checked_add(1)
                .ok_or_else(|| MobStoreError::IdentityCounterExhausted {
                    counter: "identity lease epoch".to_string(),
                })?;
            let claim = IdentityLeaseClaim {
                holder_id,
                incarnation_id,
                epoch,
                renewed_at_ms: observed_at_ms,
                expires_at_ms,
            };
            let record = IdentityLeaseRecord {
                schema_version: IDENTITY_LEASE_SCHEMA_VERSION,
                epoch_highwater: epoch,
                active: Some(claim.clone()),
            };
            record.validate().map_err(identity_contract_error)?;
            write_identity_lease(&tx, &mob_id, &identity, &record)?;
            tx.commit().map_err(se)?;
            Ok(IdentityLeaseClaimOutcome::Acquired(claim))
        })
        .await
    }

    async fn release_identity_lease(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
        expected: &IdentityLeaseClaim,
    ) -> Result<bool, MobStoreError> {
        let expected_record = IdentityLeaseRecord {
            schema_version: IDENTITY_LEASE_SCHEMA_VERSION,
            epoch_highwater: expected.epoch,
            active: Some(expected.clone()),
        };
        expected_record
            .validate()
            .map_err(identity_contract_error)?;
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let identity = identity.clone();
        let expected = expected.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            let Some(current) = query_identity_lease_authority(&tx, &mob_id, &identity)? else {
                return Ok(false);
            };
            if current.active.as_ref() != Some(&expected) {
                return Ok(false);
            }
            let released = IdentityLeaseRecord {
                schema_version: IDENTITY_LEASE_SCHEMA_VERSION,
                epoch_highwater: current.epoch_highwater,
                active: None,
            };
            released.validate().map_err(identity_contract_error)?;
            write_identity_lease(&tx, &mob_id, &identity, &released)?;
            tx.commit().map_err(se)?;
            Ok(true)
        })
        .await
    }

    async fn validate_identity_actuation_permit(
        &self,
        permit: &IdentityActuationPermit,
    ) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let clock = Arc::clone(&self.clock);
        let permit = permit.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let observed_at_ms = clock.now_ms()?;
            permit.validate_for_write(observed_at_ms).map_err(|error| {
                MobStoreError::CasConflict(format!(
                    "identity actuation permit is no longer current: {error}"
                ))
            })?;
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            let intent = require_identity_authority(
                query_identity_intent_observation(&conn, &permit.mob_id, &permit.identity)?,
                "identity intent",
            )?
            .ok_or_else(|| {
                MobStoreError::CasConflict(
                    "identity actuation observed no current intent".to_string(),
                )
            })?;
            if intent.intent_revision != permit.intent_revision
                || intent.intent_digest != permit.intent_digest
                || intent.authority_digest != permit.intent_authority_digest
            {
                return Err(MobStoreError::CasConflict(
                    "identity actuation intent authority is stale".to_string(),
                ));
            }
            let lease = query_identity_lease_authority(&conn, &permit.mob_id, &permit.identity)?
                .ok_or_else(|| {
                    MobStoreError::CasConflict(
                        "identity actuation observed no current lease".to_string(),
                    )
                })?;
            let active = lease.active.ok_or_else(|| {
                MobStoreError::CasConflict(
                    "identity actuation observed no active lease".to_string(),
                )
            })?;
            if active.epoch != permit.lease_epoch
                || active.holder_id != permit.lease_holder_id
                || active.incarnation_id != permit.lease_incarnation_id
                || active.expires_at_ms != permit.lease_expires_at_ms
                || observed_at_ms >= active.expires_at_ms
            {
                return Err(MobStoreError::CasConflict(
                    "identity actuation lease authority is stale".to_string(),
                ));
            }
            Ok(())
        })
        .await
    }

    async fn observe_identity_operation_receipt(
        &self,
        mob_id: &MobId,
        subject: &IdentityOperationSubject,
        slot: &IdentityOperationSlot,
    ) -> Result<IdentityStoredObservation<IdentityOperationReceipt>, MobStoreError> {
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let subject = subject.clone();
        let slot = slot.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            query_identity_receipt_observation(&conn, &mob_id, &subject, &slot)
        })
        .await
    }

    async fn insert_identity_operation_receipt_if_absent(
        &self,
        receipt: &IdentityOperationReceipt,
        permit: &IdentityActuationPermit,
    ) -> Result<IdentityOperationReceiptInsertOutcome, MobStoreError> {
        receipt.validate().map_err(identity_contract_error)?;
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let clock = Arc::clone(&self.clock);
        let receipt = receipt.clone();
        let permit = permit.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            if let Some(existing) = require_identity_authority(
                query_identity_receipt_observation(
                    &tx,
                    &receipt.mob_id,
                    &receipt.subject,
                    &receipt.slot,
                )?,
                "identity operation receipt",
            )? {
                return Ok(if existing.request_digest == receipt.request_digest {
                    IdentityOperationReceiptInsertOutcome::ExistingExact(existing)
                } else {
                    IdentityOperationReceiptInsertOutcome::Conflict(existing)
                });
            }

            let observed_at_ms = clock.now_ms()?;
            permit.validate_for_write(observed_at_ms).map_err(|error| {
                MobStoreError::CasConflict(format!(
                    "identity receipt insertion permit is no longer current: {error}"
                ))
            })?;
            let IdentityOperationSubject::Identity { identity } = &receipt.subject;
            if receipt.mob_id != permit.mob_id
                || identity != &permit.identity
                || identity_receipt_target(&receipt) != Some(permit.target)
                || receipt.intent_revision != Some(permit.intent_revision)
                || receipt.intent_digest.as_ref() != Some(&permit.intent_digest)
                || receipt.intent_authority_digest.as_ref() != Some(&permit.intent_authority_digest)
                || !matches!(
                    permit.target_observation,
                    IdentityTargetObservationVersion::InsertIfAbsent
                )
            {
                return Err(MobStoreError::CasConflict(
                    "identity receipt insertion permit does not match the immutable receipt slot"
                        .to_string(),
                ));
            }

            let intent = require_identity_authority(
                query_identity_intent_observation(&tx, &receipt.mob_id, identity)?,
                "identity intent",
            )?
            .ok_or_else(|| {
                MobStoreError::CasConflict(
                    "identity receipt insertion observed no current intent".to_string(),
                )
            })?;
            if intent.intent_revision != permit.intent_revision
                || intent.intent_digest != permit.intent_digest
                || intent.authority_digest != permit.intent_authority_digest
                || !identity_actuator_receipt_matches_intent(&receipt, &intent)
                || receipt
                    .audit_lease_epoch
                    .is_some_and(|epoch| epoch != permit.lease_epoch)
            {
                return Err(MobStoreError::CasConflict(
                    "identity receipt insertion intent authority is stale".to_string(),
                ));
            }

            let lease = query_identity_lease_authority(&tx, &receipt.mob_id, identity)?
                .ok_or_else(|| {
                    MobStoreError::CasConflict(
                        "identity receipt insertion observed no current lease".to_string(),
                    )
                })?;
            let active = lease.active.ok_or_else(|| {
                MobStoreError::CasConflict(
                    "identity receipt insertion observed no active lease".to_string(),
                )
            })?;
            if active.epoch != permit.lease_epoch
                || active.holder_id != permit.lease_holder_id
                || active.incarnation_id != permit.lease_incarnation_id
                || active.expires_at_ms != permit.lease_expires_at_ms
                || observed_at_ms >= active.expires_at_ms
            {
                return Err(MobStoreError::CasConflict(
                    "identity receipt insertion lease authority is stale".to_string(),
                ));
            }
            insert_identity_receipt(&tx, &receipt)?;
            tx.commit().map_err(se)?;
            Ok(IdentityOperationReceiptInsertOutcome::Inserted(receipt))
        })
        .await
    }
}

#[async_trait]
impl MobIdentityMemberStore for SqliteMobIdentityStore {
    async fn read_member_binding_journal(
        &self,
        mob_id: &MobId,
    ) -> Result<super::MemberBindingJournalRead, MobStoreError> {
        self.read_member_binding_journal_from(mob_id, 0).await
    }

    async fn read_member_binding_journal_from(
        &self,
        mob_id: &MobId,
        from_cursor: u64,
    ) -> Result<super::MemberBindingJournalRead, MobStoreError> {
        if self.event_bus.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            read_member_binding_journal_snapshot(&conn, &mob_id, from_cursor)
        })
        .await
    }

    async fn commit_identity_change(
        &self,
        write: &super::IdentityChangeWrite,
    ) -> Result<super::IdentityChangeCommit, MobStoreError> {
        let Some(event_bus) = self.event_bus.clone() else {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        };
        write.validate()?;
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let write = write.clone();
        let outcome = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            // Everything is read and checked inside the one IMMEDIATE
            // transaction before anything is written: a refusal commits
            // nothing.
            let receipt_key =
                super::identity_change_receipt_request_key(&write.receipt.operation_id);
            if let Some(existing) =
                query_identity_change_receipt(&tx, &write.receipt.mob_id, &receipt_key)?
            {
                return Ok(if existing.request_digest == write.receipt.request_digest {
                    super::IdentityChangeCommit::Replayed { receipt: existing }
                } else {
                    super::IdentityChangeCommit::OperationReused { receipt: existing }
                });
            }
            for row in &write.rows {
                let (present, current) = query_created_row_observation(
                    &tx,
                    &row.record.mob_id,
                    &row.record.agent_identity,
                )?;
                if !super::created_row_matches(&row.expected, present, current.as_ref()) {
                    return Ok(super::IdentityChangeCommit::RowConflict {
                        identity: row.record.agent_identity.clone(),
                        current,
                    });
                }
            }
            validate_raw_mob_created_sqlite(&tx, &write.events)?;
            for row in &write.rows {
                let stored = serde_json::to_vec(&row.record)
                    .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
                // A store-owned identity's row carries no declaration scope,
                // session or lineage projection: those index host-adopted
                // intents only.
                tx.execute(
                    "INSERT INTO mob_identity_intents
                         (mob_id, agent_identity, declaration_scope, session_id, lineage_id,
                          record_json)
                     VALUES (?1, ?2, NULL, NULL, NULL, ?3)
                     ON CONFLICT(mob_id, agent_identity) DO UPDATE SET
                         declaration_scope = NULL,
                         session_id = NULL,
                         lineage_id = NULL,
                         record_json = excluded.record_json",
                    params![
                        row.record.mob_id.as_str(),
                        row.record.agent_identity.as_str(),
                        stored
                    ],
                )
                .map_err(se)?;
            }
            let receipt_json = serde_json::to_vec(&write.receipt)
                .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
            tx.execute(
                "INSERT INTO mob_identity_intent_mutation_receipts
                     (mob_id, request_id, agent_identity, request_digest, receipt_json)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    write.receipt.mob_id.as_str(),
                    receipt_key,
                    write.receipt.key_identity().as_str(),
                    write.receipt.request_digest.as_str(),
                    receipt_json
                ],
            )
            .map_err(se)?;
            let mut cursor = next_event_cursor(&tx)?;
            let mut stored_events = Vec::with_capacity(write.events.len());
            for event in &write.events {
                let stored = MobEvent {
                    cursor,
                    timestamp: event.timestamp.unwrap_or_else(Utc::now),
                    mob_id: event.mob_id.clone(),
                    kind: event.kind.clone(),
                };
                let encoded = encode_stored_mob_event(&stored)
                    .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
                tx.execute(
                    "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                    params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
                )
                .map_err(se)?;
                stored_events.push(stored);
                cursor = checked_event_cursor_successor(cursor)?;
            }
            set_next_cursor(&tx, cursor)?;
            tx.commit().map_err(se)?;
            Ok(super::IdentityChangeCommit::Committed {
                events: stored_events,
            })
        })
        .await?;
        // Publish only after the SQLite transaction committed: a change that
        // did not land is never observable through the append bus.
        if let super::IdentityChangeCommit::Committed { events } = &outcome {
            event_bus.publish_committed_batch(events);
        }
        Ok(outcome)
    }

    async fn settle_created_identity_row(
        &self,
        row: &super::CreatedIdentityRowWrite,
    ) -> Result<bool, MobStoreError> {
        if self.event_bus.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        row.record
            .validate()
            .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let row = row.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            let (present, current) =
                query_created_row_observation(&tx, &row.record.mob_id, &row.record.agent_identity)?;
            if !super::created_row_matches(&row.expected, present, current.as_ref()) {
                return Ok(false);
            }
            let stored = serde_json::to_vec(&row.record)
                .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
            tx.execute(
                "INSERT INTO mob_identity_intents
                     (mob_id, agent_identity, declaration_scope, session_id, lineage_id,
                      record_json)
                 VALUES (?1, ?2, NULL, NULL, NULL, ?3)
                 ON CONFLICT(mob_id, agent_identity) DO UPDATE SET
                     declaration_scope = NULL,
                     session_id = NULL,
                     lineage_id = NULL,
                     record_json = excluded.record_json",
                params![
                    row.record.mob_id.as_str(),
                    row.record.agent_identity.as_str(),
                    stored
                ],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(true)
        })
        .await
    }

    async fn observe_identity_change_receipt(
        &self,
        mob_id: &MobId,
        operation_id: &str,
    ) -> Result<Option<crate::identity::IdentityChangeReceipt>, MobStoreError> {
        if self.event_bus.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let receipt_key = super::identity_change_receipt_request_key(operation_id);
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            query_identity_change_receipt(&conn, &mob_id, &receipt_key)
        })
        .await
    }

    async fn scan_created_identity_rows(
        &self,
        mob_id: &MobId,
        after: Option<&super::IdentityIntentScanCursor>,
        limit: usize,
    ) -> Result<super::CreatedIdentityScanPage, MobStoreError> {
        MobIdentityStore::scan_created_identities_page(self, mob_id, after, limit).await
    }

    async fn observe_created_identity(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<Option<crate::identity::CreatedIdentityObservation>, MobStoreError> {
        if self.event_bus.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let identity = identity.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            Ok(query_created_row_observation(&conn, &mob_id, &identity)?.1)
        })
        .await
    }

    async fn observe_created_identities(
        &self,
        mob_id: &MobId,
        identities: &[AgentIdentity],
    ) -> Result<BTreeMap<AgentIdentity, crate::identity::CreatedIdentityObservation>, MobStoreError>
    {
        if self.event_bus.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        if identities.is_empty() {
            return Ok(BTreeMap::new());
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let identities = identities.to_vec();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            query_created_rows_observation(&conn, &mob_id, &identities)
        })
        .await
    }

    async fn purge_created_identity_rows(
        &self,
        write: &super::CreatedRowsPurgeWrite,
    ) -> Result<super::CreatedRowsPurge, MobStoreError> {
        if self.event_bus.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        write
            .receipt
            .validate()
            .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let write = write.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            // Everything is read and checked inside the one IMMEDIATE
            // transaction before anything is removed: a refusal changes
            // nothing.
            let receipt_key =
                super::identity_change_receipt_request_key(&write.receipt.operation_id);
            if let Some(existing) =
                query_identity_change_receipt(&tx, &write.receipt.mob_id, &receipt_key)?
            {
                return Ok(if existing.request_digest == write.receipt.request_digest {
                    super::CreatedRowsPurge::Replayed { receipt: existing }
                } else {
                    super::CreatedRowsPurge::OperationReused { receipt: existing }
                });
            }
            let rows = query_all_created_rows(&tx, &write.receipt.mob_id)?;
            if let Some(refusal) = super::created_rows_purge_refusal(&write, &rows)? {
                return Ok(refusal);
            }
            // The rows the created identity scan reads, and only those: a
            // host-adopted intent's row (schema version 1) stays.
            for identity in rows.keys() {
                tx.execute(
                    "DELETE FROM mob_identity_intents WHERE mob_id = ?1 AND agent_identity = ?2",
                    params![write.receipt.mob_id.as_str(), identity.as_str()],
                )
                .map_err(se)?;
            }
            let receipt_json = serde_json::to_vec(&write.receipt)
                .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
            tx.execute(
                "INSERT INTO mob_identity_intent_mutation_receipts
                     (mob_id, request_id, agent_identity, request_digest, receipt_json)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    write.receipt.mob_id.as_str(),
                    receipt_key,
                    write.receipt.key_identity().as_str(),
                    write.receipt.request_digest.as_str(),
                    receipt_json
                ],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(super::CreatedRowsPurge::Purged)
        })
        .await
    }

    async fn observe_identity_member_target(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<IdentityMemberTargetObservation, MobStoreError> {
        if self.event_bus.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let identity = identity.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            Ok(query_identity_member_target_state(&conn, &mob_id, &identity)?.observation)
        })
        .await
    }

    async fn commit_identity_member_spawned(
        &self,
        permit: &IdentityActuationPermit,
        event: &NewMobEvent,
    ) -> Result<IdentityMemberEventCommitOutcome, MobStoreError> {
        let Some(event_bus) = self.event_bus.clone() else {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        };
        if let Err(error) = validate_mob_event_write_authority(&event.kind) {
            return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                evidence_digest: None,
                detail: error.to_string(),
            });
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let clock = Arc::clone(&self.clock);
        let permit = permit.clone();
        let event = event.clone();
        let result = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            // Sample only after BEGIN IMMEDIATE has acquired the writer lock.
            let observed_at_ms = match clock.now_ms() {
                Ok(observed_at_ms) => observed_at_ms,
                Err(error) => {
                    return Ok(IdentityMemberEventCommitOutcome::Backoff {
                        detail: error.to_string(),
                    });
                }
            };
            let proposed = MobEvent {
                cursor: 0,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id,
                kind: event.kind,
            };

            let intent =
                match query_identity_intent_observation(&tx, &permit.mob_id, &permit.identity)? {
                    IdentityStoredObservation::Valid(intent) => intent,
                    IdentityStoredObservation::Missing => {
                        return Ok(IdentityMemberEventCommitOutcome::Conflict {
                            current: None,
                            detail: "identity member commit observed no current intent".to_string(),
                        });
                    }
                    IdentityStoredObservation::Unsupported {
                        evidence_digest,
                        detail,
                    }
                    | IdentityStoredObservation::Malformed {
                        evidence_digest,
                        detail,
                    } => {
                        return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                            evidence_digest: Some(evidence_digest),
                            detail: format!(
                                "identity member commit observed unsafe intent authority: {detail}"
                            ),
                        });
                    }
                };
            let lease =
                match query_identity_lease_observation(&tx, &permit.mob_id, &permit.identity)? {
                    IdentityStoredObservation::Valid(lease) => lease,
                    IdentityStoredObservation::Missing => {
                        return Ok(IdentityMemberEventCommitOutcome::Conflict {
                            current: None,
                            detail: "identity member commit observed no current lease".to_string(),
                        });
                    }
                    IdentityStoredObservation::Unsupported {
                        evidence_digest,
                        detail,
                    }
                    | IdentityStoredObservation::Malformed {
                        evidence_digest,
                        detail,
                    } => {
                        return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                            evidence_digest: Some(evidence_digest),
                            detail: format!(
                                "identity member commit observed unsafe lease authority: {detail}"
                            ),
                        });
                    }
                };
            if let Err(outcome) = validate_identity_member_commit_authority(
                &permit,
                &intent,
                &lease,
                &proposed,
                observed_at_ms,
            ) {
                return Ok(outcome);
            }

            let current =
                query_identity_member_target_state(&tx, &permit.mob_id, &permit.identity)?;
            if let IdentityMemberTargetObservation::Malformed {
                observed_version,
                detail,
            } = &current.observation
            {
                return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                    evidence_digest: observed_version.clone(),
                    detail: detail.clone(),
                });
            }
            let expected = current.observation.target_precondition();
            if expected.as_ref() != Some(&permit.target_observation) {
                tx.commit().map_err(se)?;
                return Ok(IdentityMemberEventCommitOutcome::Conflict {
                    current: Some(current.observation),
                    detail: "identity member target observation is stale".to_string(),
                });
            }
            if let Some(existing) = current.exact_current_spawn
                && existing.kind == proposed.kind
            {
                tx.commit().map_err(se)?;
                return Ok(IdentityMemberEventCommitOutcome::AlreadyExact { event: existing });
            }
            if !matches!(
                permit.target_observation,
                IdentityTargetObservationVersion::Absent { .. }
            ) {
                tx.commit().map_err(se)?;
                return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                    evidence_digest: current
                        .observation
                        .target_precondition()
                        .and_then(|target| match target {
                            IdentityTargetObservationVersion::Version { version } => Some(version),
                            _ => None,
                        }),
                    detail: "MemberSpawned append requires an exact absent-target witness"
                        .to_string(),
                });
            }

            let cursor = next_event_cursor(&tx)?;
            if cursor == 0 || cursor >= i64::MAX as u64 {
                return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                    evidence_digest: None,
                    detail: "mob event cursor is exhausted".to_string(),
                });
            }
            let stored = MobEvent {
                cursor,
                timestamp: proposed.timestamp,
                mob_id: proposed.mob_id,
                kind: proposed.kind,
            };
            let encoded = match encode_stored_mob_event(&stored) {
                Ok(encoded) => encoded,
                Err(error) => {
                    return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                        evidence_digest: None,
                        detail: format!("MemberSpawned event is not serializable: {error}"),
                    });
                }
            };
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            let Some(next_cursor) = cursor.checked_add(1) else {
                return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                    evidence_digest: None,
                    detail: "mob event cursor is exhausted".to_string(),
                });
            };
            set_next_cursor(&tx, next_cursor)?;
            tx.commit().map_err(se)?;
            Ok(IdentityMemberEventCommitOutcome::Applied { event: stored })
        })
        .await;

        let outcome = match result {
            Ok(outcome) => outcome,
            Err(MobStoreError::IdentityAuthorityBlocked {
                evidence_digest,
                detail,
            }) => IdentityMemberEventCommitOutcome::RepairBlocked {
                evidence_digest,
                detail,
            },
            Err(error) => IdentityMemberEventCommitOutcome::Backoff {
                detail: error.to_string(),
            },
        };
        if let IdentityMemberEventCommitOutcome::Applied { event } = &outcome {
            // Publish only after the SQLite transaction committed. A failed
            // transaction is never observable through the append bus.
            event_bus.publish_committed(event.clone());
        }
        Ok(outcome)
    }

    async fn observe_identity_wiring_target(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<IdentityWiringTargetObservation, MobStoreError> {
        if self.event_bus.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let identity = identity.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            Ok(query_identity_wiring_target_state(&conn, &mob_id, &identity)?.observation)
        })
        .await
    }

    async fn commit_identity_wiring_event(
        &self,
        permit: &IdentityActuationPermit,
        event: &NewMobEvent,
    ) -> Result<IdentityWiringEventCommitOutcome, MobStoreError> {
        let Some(event_bus) = self.event_bus.clone() else {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        };
        if let Err(error) = validate_mob_event_write_authority(&event.kind) {
            return Ok(IdentityWiringEventCommitOutcome::RepairBlocked {
                evidence_digest: None,
                detail: error.to_string(),
            });
        }
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let clock = Arc::clone(&self.clock);
        let permit = permit.clone();
        let event = event.clone();
        let result = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            let observed_at_ms = match clock.now_ms() {
                Ok(observed_at_ms) => observed_at_ms,
                Err(error) => {
                    return Ok(IdentityWiringEventCommitOutcome::Backoff {
                        detail: error.to_string(),
                    });
                }
            };
            let proposed = MobEvent {
                cursor: 0,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id,
                kind: event.kind,
            };
            let intent =
                match query_identity_intent_observation(&tx, &permit.mob_id, &permit.identity)? {
                    IdentityStoredObservation::Valid(intent) => intent,
                    IdentityStoredObservation::Missing => {
                        return Ok(IdentityWiringEventCommitOutcome::Conflict {
                            current: None,
                            detail: "identity wiring commit observed no current intent".to_string(),
                        });
                    }
                    IdentityStoredObservation::Unsupported {
                        evidence_digest,
                        detail,
                    }
                    | IdentityStoredObservation::Malformed {
                        evidence_digest,
                        detail,
                    } => {
                        return Ok(IdentityWiringEventCommitOutcome::RepairBlocked {
                            evidence_digest: Some(evidence_digest),
                            detail: format!(
                                "identity wiring commit observed unsafe intent authority: {detail}"
                            ),
                        });
                    }
                };
            let lease =
                match query_identity_lease_observation(&tx, &permit.mob_id, &permit.identity)? {
                    IdentityStoredObservation::Valid(lease) => lease,
                    IdentityStoredObservation::Missing => {
                        return Ok(IdentityWiringEventCommitOutcome::Conflict {
                            current: None,
                            detail: "identity wiring commit observed no current lease".to_string(),
                        });
                    }
                    IdentityStoredObservation::Unsupported {
                        evidence_digest,
                        detail,
                    }
                    | IdentityStoredObservation::Malformed {
                        evidence_digest,
                        detail,
                    } => {
                        return Ok(IdentityWiringEventCommitOutcome::RepairBlocked {
                            evidence_digest: Some(evidence_digest),
                            detail: format!(
                                "identity wiring commit observed unsafe lease authority: {detail}"
                            ),
                        });
                    }
                };
            let (edge, adding) = match validate_identity_wiring_commit_authority(
                &permit,
                &intent,
                &lease,
                &proposed,
                observed_at_ms,
            ) {
                Ok(validated) => validated,
                Err(outcome) => return Ok(outcome),
            };

            let current =
                query_identity_wiring_target_state(&tx, &permit.mob_id, &permit.identity)?;
            if let IdentityWiringTargetObservation::Malformed {
                observed_version,
                detail,
            } = &current.observation
            {
                return Ok(IdentityWiringEventCommitOutcome::RepairBlocked {
                    evidence_digest: observed_version.clone(),
                    detail: detail.clone(),
                });
            }
            if current.observation.target_precondition().as_ref()
                != Some(&permit.target_observation)
            {
                tx.commit().map_err(se)?;
                return Ok(IdentityWiringEventCommitOutcome::Conflict {
                    current: Some(current.observation),
                    detail: "identity wiring target observation is stale".to_string(),
                });
            }
            if current.observation.contains(&edge) == adding {
                tx.commit().map_err(se)?;
                return Ok(IdentityWiringEventCommitOutcome::AlreadyExact {
                    current: current.observation,
                });
            }

            let cursor = next_event_cursor(&tx)?;
            if cursor == 0 || cursor >= i64::MAX as u64 {
                return Ok(IdentityWiringEventCommitOutcome::RepairBlocked {
                    evidence_digest: None,
                    detail: "mob event cursor is exhausted".to_string(),
                });
            }
            let stored = MobEvent {
                cursor,
                timestamp: proposed.timestamp,
                mob_id: proposed.mob_id,
                kind: proposed.kind,
            };
            let encoded = match encode_stored_mob_event(&stored) {
                Ok(encoded) => encoded,
                Err(error) => {
                    return Ok(IdentityWiringEventCommitOutcome::RepairBlocked {
                        evidence_digest: None,
                        detail: format!("identity wiring event is not serializable: {error}"),
                    });
                }
            };
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            let Some(next_cursor) = cursor.checked_add(1) else {
                return Ok(IdentityWiringEventCommitOutcome::RepairBlocked {
                    evidence_digest: None,
                    detail: "mob event cursor is exhausted".to_string(),
                });
            };
            set_next_cursor(&tx, next_cursor)?;
            tx.commit().map_err(se)?;
            Ok(IdentityWiringEventCommitOutcome::Applied { event: stored })
        })
        .await;

        let outcome = match result {
            Ok(outcome) => outcome,
            Err(MobStoreError::IdentityAuthorityBlocked {
                evidence_digest,
                detail,
            }) => IdentityWiringEventCommitOutcome::RepairBlocked {
                evidence_digest,
                detail,
            },
            Err(error) => IdentityWiringEventCommitOutcome::Backoff {
                detail: error.to_string(),
            },
        };
        if let IdentityWiringEventCommitOutcome::Applied { event } = &outcome {
            event_bus.publish_committed(event.clone());
        }
        Ok(outcome)
    }
}

#[async_trait]
impl MobIdentityStatusStore for SqliteMobIdentityStatusStore {
    async fn load_identity_convergence_status(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<IdentityStoredObservation<IdentityConvergenceStatus>, MobStoreError> {
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let identity = identity.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            query_identity_status_observation(&conn, &mob_id, &identity)
        })
        .await
    }

    async fn list_identity_convergence_statuses(
        &self,
        mob_id: &MobId,
    ) -> Result<
        BTreeMap<AgentIdentity, IdentityStoredObservation<IdentityConvergenceStatus>>,
        MobStoreError,
    > {
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_identity_read_connection(&path, &store_instance_id)?;
            let mut stmt = conn
                .prepare(
                    "SELECT agent_identity, typeof(status_json), CAST(status_json AS BLOB)
                     FROM mob_identity_statuses
                     WHERE mob_id = ?1
                     ORDER BY agent_identity",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                    ))
                })
                .map_err(se)?;
            let mut observations = BTreeMap::new();
            for row in rows {
                let (identity, storage_type, bytes) = row.map_err(se)?;
                let identity = AgentIdentity::from(identity);
                let observation = classify_identity_blob(
                    &storage_type,
                    &bytes,
                    None,
                    |_| Ok(()),
                    |status: &IdentityConvergenceStatus| {
                        if status.identity == identity {
                            Ok(())
                        } else {
                            Err(
                                "identity convergence status does not match its physical key"
                                    .to_string(),
                            )
                        }
                    },
                );
                observations.insert(identity, observation);
            }
            Ok(observations)
        })
        .await
    }

    async fn replace_identity_convergence_status(
        &self,
        mob_id: &MobId,
        status: &IdentityConvergenceStatus,
    ) -> Result<(), MobStoreError> {
        validate_identity_store_text("mob_id", mob_id.as_str())?;
        validate_identity_store_text("identity", status.identity.as_str())?;
        let path = self.path.clone();
        let store_instance_id = self.store_instance_id.clone();
        let mob_id = mob_id.clone();
        let status = status.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_identity_write_connection(&path, &store_instance_id)?;
            let tx = begin_identity_immediate(&mut conn, &store_instance_id)?;
            tx.execute(
                "INSERT INTO mob_identity_statuses (mob_id, agent_identity, status_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(mob_id, agent_identity) DO UPDATE SET
                     status_json = excluded.status_json",
                params![
                    mob_id.as_str(),
                    status.identity.as_str(),
                    encode_json(&status)?,
                ],
            )
            .map_err(|error| {
                sqlite_identity_write_error(error, "replace identity convergence status")
            })?;
            #[cfg(all(test, feature = "runtime-adapter"))]
            identity_fence_test_hooks::before_status_commit(&path, status.decision);
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }
}

// ---------------------------------------------------------------------------
// SqliteMobRuntimeMetadataStore
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct SqliteMobRuntimeMetadataStore {
    path: PathBuf,
    /// Owns the database's observer while this handle lives, so an observer
    /// drain counts this public reader.
    owner: Arc<SqliteMobEventBus>,
}

impl std::fmt::Debug for SqliteMobRuntimeMetadataStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteMobRuntimeMetadataStore")
            .field("path", &self.path)
            .finish()
    }
}

impl ObserverOwningStore for SqliteMobRuntimeMetadataStore {
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        Some(Arc::clone(&self.owner))
    }
}

#[async_trait]
impl MobRuntimeMetadataStore for SqliteMobRuntimeMetadataStore {
    async fn load_supervisor_authority(
        &self,
        mob_id: &MobId,
    ) -> Result<Option<SupervisorAuthorityRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let row: Option<Vec<u8>> = conn
                .query_row(
                    "SELECT record_json FROM mob_runtime_supervisors WHERE mob_id = ?1",
                    params![mob_id.as_str()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            row.map(|bytes| decode_json(&bytes)).transpose()
        })
        .await
    }

    async fn put_supervisor_authority(
        &self,
        mob_id: &MobId,
        record: &SupervisorAuthorityRecord,
        authority: &SupervisorAuthorityPersistenceAuthority,
    ) -> Result<(), MobStoreError> {
        authority.verify_record(record)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute(
                "INSERT INTO mob_runtime_supervisors (mob_id, record_json) VALUES (?1, ?2)
                 ON CONFLICT(mob_id) DO UPDATE SET record_json = excluded.record_json",
                params![mob_id.as_str(), encode_json(&record)?],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn compare_and_put_supervisor_authority(
        &self,
        mob_id: &MobId,
        expected: &SupervisorAuthorityRecord,
        record: &SupervisorAuthorityRecord,
        authority: &SupervisorAuthorityPersistenceAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(record)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "UPDATE mob_runtime_supervisors
                     SET record_json = ?2
                     WHERE mob_id = ?1 AND record_json = ?3",
                    params![
                        mob_id.as_str(),
                        encode_json(&record)?,
                        encode_json(&expected)?
                    ],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn put_supervisor_authority_if_absent(
        &self,
        mob_id: &MobId,
        record: &SupervisorAuthorityRecord,
        authority: &SupervisorAuthorityPersistenceAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(record)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO mob_runtime_supervisors (mob_id, record_json) VALUES (?1, ?2)",
                    params![mob_id.as_str(), encode_json(&record)?],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn delete_supervisor_authority(
        &self,
        mob_id: &MobId,
        expected: &SupervisorAuthorityRecord,
        authority: &SupervisorAuthorityDeletionAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(expected)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "DELETE FROM mob_runtime_supervisors WHERE mob_id = ?1 AND record_json = ?2",
                    params![mob_id.as_str(), encode_json(&expected)?],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn put_callback_claim_verifier_if_absent(
        &self,
        mob_id: &MobId,
        verifier: &crate::MobClaimVerifier,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let verifier = *verifier.as_bytes();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO mob_runtime_callback_claim_verifiers (mob_id, verifier)
                     VALUES (?1, ?2)",
                    params![mob_id.as_str(), verifier.as_slice()],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn load_callback_claim_verifier(
        &self,
        mob_id: &MobId,
    ) -> Result<Option<crate::MobClaimVerifier>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let row: Option<Vec<u8>> = conn
                .query_row(
                    "SELECT verifier FROM mob_runtime_callback_claim_verifiers WHERE mob_id = ?1",
                    params![mob_id.as_str()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            row.map(|bytes| {
                <[u8; 32]>::try_from(bytes.as_slice())
                    .map(crate::MobClaimVerifier::from_bytes)
                    .map_err(|_| {
                        MobStoreError::Internal(format!(
                            "callback claim verifier of mob '{mob_id}' is {} bytes, not 32",
                            bytes.len()
                        ))
                    })
            })
            .transpose()
        })
        .await
    }

    async fn delete_callback_claim_verifier(&self, mob_id: &MobId) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let deleted = tx
                .execute(
                    "DELETE FROM mob_runtime_callback_claim_verifiers WHERE mob_id = ?1",
                    params![mob_id.as_str()],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(deleted > 0)
        })
        .await
    }

    async fn load_mob_host_authority(
        &self,
        mob_id: &MobId,
        host_id: &str,
    ) -> Result<Option<MobHostAuthorityRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let host_id = host_id.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let row: Option<Vec<u8>> = conn
                .query_row(
                    "SELECT record_json FROM mob_runtime_host_authorities
                     WHERE mob_id = ?1 AND host_id = ?2",
                    params![mob_id.as_str(), host_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            row.map(|bytes| decode_json(&bytes)).transpose()
        })
        .await
    }

    async fn list_mob_host_authorities(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobHostAuthorityRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT record_json FROM mob_runtime_host_authorities
                     WHERE mob_id = ?1
                     ORDER BY host_id",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            let mut records = Vec::new();
            for row in rows {
                let bytes = row.map_err(se)?;
                records.push(decode_json(&bytes)?);
            }
            Ok(records)
        })
        .await
    }

    async fn put_mob_host_authority(
        &self,
        mob_id: &MobId,
        record: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityPersistenceAuthority,
    ) -> Result<(), MobStoreError> {
        authority.verify_record(record)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute(
                "INSERT INTO mob_runtime_host_authorities (mob_id, host_id, record_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(mob_id, host_id) DO UPDATE SET record_json = excluded.record_json",
                params![mob_id.as_str(), record.host_id, encode_json(&record)?],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn put_mob_host_authority_if_absent(
        &self,
        mob_id: &MobId,
        record: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityPersistenceAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(record)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO mob_runtime_host_authorities (mob_id, host_id, record_json)
                     VALUES (?1, ?2, ?3)",
                    params![mob_id.as_str(), record.host_id, encode_json(&record)?],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn compare_and_put_mob_host_authority(
        &self,
        mob_id: &MobId,
        expected: &MobHostAuthorityRecord,
        record: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityPersistenceAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(record)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "UPDATE mob_runtime_host_authorities
                     SET record_json = ?3
                     WHERE mob_id = ?1 AND host_id = ?2 AND record_json = ?4",
                    params![
                        mob_id.as_str(),
                        record.host_id,
                        encode_json(&record)?,
                        encode_json(&expected)?
                    ],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn delete_mob_host_authority(
        &self,
        mob_id: &MobId,
        expected: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityDeletionAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(expected)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "DELETE FROM mob_runtime_host_authorities
                     WHERE mob_id = ?1 AND host_id = ?2 AND record_json = ?3",
                    params![mob_id.as_str(), expected.host_id, encode_json(&expected)?],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn put_mob_host_binding_generation_highwater(
        &self,
        mob_id: &MobId,
        expected: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityDeletionAuthority,
    ) -> Result<(), MobStoreError> {
        authority.verify_record(expected)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let host_id = expected.host_id.clone();
        let binding_generation = u64_to_sql_key(expected.binding_generation);
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute(
                "INSERT INTO mob_runtime_host_binding_generation_highwaters
                    (mob_id, host_id, binding_generation)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(mob_id, host_id) DO UPDATE SET binding_generation =
                    CASE
                        WHEN excluded.binding_generation > mob_runtime_host_binding_generation_highwaters.binding_generation
                        THEN excluded.binding_generation
                        ELSE mob_runtime_host_binding_generation_highwaters.binding_generation
                    END",
                params![mob_id.as_str(), host_id, binding_generation],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn list_mob_host_binding_generation_highwaters(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<(String, u64)>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT host_id, binding_generation
                     FROM mob_runtime_host_binding_generation_highwaters
                     WHERE mob_id = ?1
                     ORDER BY host_id",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
                })
                .map_err(se)?;
            let mut highwaters = Vec::new();
            for row in rows {
                let (host_id, encoded) = row.map_err(se)?;
                highwaters.push((host_id, sql_key_to_u64(&encoded, "binding_generation")?));
            }
            Ok(highwaters)
        })
        .await
    }

    async fn begin_member_operator_request(
        &self,
        mob_id: &MobId,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<MobMemberOperatorRequestBegin, MobStoreError> {
        record.validate_pending()?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let generation = u64_to_sql_key(record.generation);
            let fence_token = u64_to_sql_key(record.fence_token);
            let binding_generation = u64_to_sql_key(record.host_binding_generation);
            let existing_bytes: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT record_json FROM mob_runtime_member_operator_requests
                     WHERE mob_id = ?1 AND agent_identity = ?2
                       AND generation = ?3 AND fence_token = ?4
                       AND host_id = ?5 AND binding_generation = ?6
                       AND member_session_id = ?7 AND request_id = ?8",
                    params![
                        mob_id.as_str(),
                        &record.agent_identity,
                        generation,
                        fence_token,
                        &record.host_id,
                        binding_generation,
                        &record.member_session_id,
                        &record.request_id,
                    ],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let result = if let Some(bytes) = existing_bytes {
                let existing: MobMemberOperatorRequestRecord = decode_json(&bytes)?;
                validate_member_operator_request_row(&existing, &record.key())?;
                MobMemberOperatorRequestBegin::Existing(existing)
            } else {
                let incarnation_rows: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM mob_runtime_member_operator_requests
                         WHERE mob_id = ?1 AND agent_identity = ?2
                           AND generation = ?3 AND fence_token = ?4
                           AND host_id = ?5 AND binding_generation = ?6
                           AND member_session_id = ?7",
                        params![
                            mob_id.as_str(),
                            &record.agent_identity,
                            generation,
                            fence_token,
                            &record.host_id,
                            binding_generation,
                            &record.member_session_id,
                        ],
                        |row| row.get(0),
                    )
                    .map_err(se)?;
                if incarnation_rows
                    >= i64::try_from(super::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION)
                        .unwrap_or(i64::MAX)
                {
                    return Err(MobStoreError::WriteFailed(format!(
                        "member operator request quota exhausted for '{}' generation {} fence {} host '{}' binding generation {} session '{}' (max {})",
                        record.agent_identity,
                        record.generation,
                        record.fence_token,
                        record.host_id,
                        record.host_binding_generation,
                        record.member_session_id,
                        super::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION,
                    )));
                }
                let mob_rows: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM mob_runtime_member_operator_requests
                         WHERE mob_id = ?1",
                        params![mob_id.as_str()],
                        |row| row.get(0),
                    )
                    .map_err(se)?;
                if mob_rows
                    >= i64::try_from(super::MEMBER_OPERATOR_REQUEST_MAX_PER_MOB)
                        .unwrap_or(i64::MAX)
                {
                    return Err(MobStoreError::WriteFailed(format!(
                        "member operator request quota exhausted for mob '{}' (max {})",
                        mob_id,
                        super::MEMBER_OPERATOR_REQUEST_MAX_PER_MOB,
                    )));
                }
                tx.execute(
                    "INSERT INTO mob_runtime_member_operator_requests
                     (mob_id, agent_identity, generation, fence_token, host_id, binding_generation, member_session_id, request_id, record_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![
                        mob_id.as_str(),
                        &record.agent_identity,
                        generation,
                        fence_token,
                        &record.host_id,
                        binding_generation,
                        &record.member_session_id,
                        &record.request_id,
                        encode_json(&record)?,
                    ],
                )
                .map_err(se)?;
                MobMemberOperatorRequestBegin::Started
            };
            tx.commit().map_err(se)?;
            Ok(result)
        })
        .await
    }

    async fn load_member_operator_request(
        &self,
        mob_id: &MobId,
        key: &MobMemberOperatorRequestKey,
    ) -> Result<Option<MobMemberOperatorRequestRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let key = key.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let row: Option<Vec<u8>> = conn
                .query_row(
                    "SELECT record_json FROM mob_runtime_member_operator_requests
                     WHERE mob_id = ?1 AND agent_identity = ?2
                       AND generation = ?3 AND fence_token = ?4
                       AND host_id = ?5 AND binding_generation = ?6
                       AND member_session_id = ?7 AND request_id = ?8",
                    params![
                        mob_id.as_str(),
                        &key.agent_identity,
                        u64_to_sql_key(key.generation),
                        u64_to_sql_key(key.fence_token),
                        &key.host_id,
                        u64_to_sql_key(key.host_binding_generation),
                        &key.member_session_id,
                        &key.request_id,
                    ],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let record: Option<MobMemberOperatorRequestRecord> =
                row.map(|bytes| decode_json(&bytes)).transpose()?;
            if let Some(record) = &record {
                validate_member_operator_request_row(record, &key)?;
            }
            Ok(record)
        })
        .await
    }

    async fn compare_and_put_member_operator_request(
        &self,
        mob_id: &MobId,
        expected: &MobMemberOperatorRequestRecord,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<bool, MobStoreError> {
        expected.validate_terminal_transition(record)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "UPDATE mob_runtime_member_operator_requests
                     SET record_json = ?1
                     WHERE mob_id = ?2 AND agent_identity = ?3
                       AND generation = ?4 AND fence_token = ?5
                       AND host_id = ?6 AND binding_generation = ?7
                       AND member_session_id = ?8 AND request_id = ?9
                       AND record_json = ?10",
                    params![
                        encode_json(&record)?,
                        mob_id.as_str(),
                        expected.agent_identity,
                        u64_to_sql_key(expected.generation),
                        u64_to_sql_key(expected.fence_token),
                        expected.host_id,
                        u64_to_sql_key(expected.host_binding_generation),
                        expected.member_session_id,
                        expected.request_id,
                        encode_json(&expected)?,
                    ],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed == 1)
        })
        .await
    }

    async fn list_member_operator_requests(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobMemberOperatorRequestRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT agent_identity, generation, fence_token, host_id, binding_generation, member_session_id, request_id, record_json
                     FROM mob_runtime_member_operator_requests
                     WHERE mob_id = ?1
                     ORDER BY agent_identity, generation, fence_token, host_id, binding_generation, member_session_id, request_id",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Vec<u8>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, Vec<u8>>(7)?,
                    ))
                })
                .map_err(se)?;
            let mut records = Vec::new();
            for row in rows {
                let (
                    agent_identity,
                    generation,
                    fence_token,
                    host_id,
                    binding_generation,
                    member_session_id,
                    request_id,
                    bytes,
                ) =
                    row.map_err(se)?;
                let generation = sql_key_to_u64(
                    &generation,
                    &format!("member operator request '{request_id}' generation"),
                )?;
                let fence_token = sql_key_to_u64(
                    &fence_token,
                    &format!("member operator request '{request_id}' fence token"),
                )?;
                let binding_generation = sql_key_to_u64(
                    &binding_generation,
                    &format!(
                        "member operator request '{request_id}' binding generation"
                    ),
                )?;
                let record: MobMemberOperatorRequestRecord = decode_json(&bytes)?;
                let key = MobMemberOperatorRequestKey::new(
                    agent_identity,
                    generation,
                    fence_token,
                    host_id,
                    binding_generation,
                    member_session_id,
                    request_id,
                );
                validate_member_operator_request_row(&record, &key)?;
                records.push(record);
            }
            Ok(records)
        })
        .await
    }

    async fn prune_stale_member_operator_requests(
        &self,
        mob_id: &MobId,
        authority: &MobMemberOperatorPruneAuthority,
    ) -> Result<u64, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let authority = authority.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let stale = {
                let mut stmt = tx
                    .prepare(
                        "SELECT agent_identity, generation, fence_token, host_id,
                                binding_generation, member_session_id, request_id, record_json
                         FROM mob_runtime_member_operator_requests
                         WHERE mob_id = ?1",
                    )
                    .map_err(se)?;
                let rows = stmt
                    .query_map(params![mob_id.as_str()], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, Vec<u8>>(1)?,
                            row.get::<_, Vec<u8>>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, Vec<u8>>(4)?,
                            row.get::<_, String>(5)?,
                            row.get::<_, String>(6)?,
                            row.get::<_, Vec<u8>>(7)?,
                        ))
                    })
                    .map_err(se)?;
                let mut stale = Vec::new();
                for row in rows {
                    let (
                        agent_identity,
                        generation,
                        fence_token,
                        host_id,
                        binding_generation,
                        member_session_id,
                        request_id,
                        bytes,
                    ) = row.map_err(se)?;
                    let generation = sql_key_to_u64(
                        &generation,
                        &format!("member operator request '{request_id}' generation"),
                    )?;
                    let fence_token = sql_key_to_u64(
                        &fence_token,
                        &format!("member operator request '{request_id}' fence token"),
                    )?;
                    let binding_generation = sql_key_to_u64(
                        &binding_generation,
                        &format!("member operator request '{request_id}' binding generation"),
                    )?;
                    let record: MobMemberOperatorRequestRecord = decode_json(&bytes)?;
                    let key = MobMemberOperatorRequestKey::new(
                        agent_identity,
                        generation,
                        fence_token,
                        host_id,
                        binding_generation,
                        member_session_id,
                        request_id,
                    );
                    validate_member_operator_request_row(&record, &key)?;
                    if !authority.preserves(&record) {
                        stale.push(record);
                    }
                }
                stale
            };

            let mut deleted = 0usize;
            for record in stale {
                deleted += tx
                    .execute(
                        "DELETE FROM mob_runtime_member_operator_requests
                         WHERE mob_id = ?1 AND agent_identity = ?2
                           AND generation = ?3 AND fence_token = ?4
                           AND host_id = ?5 AND binding_generation = ?6
                           AND member_session_id = ?7 AND request_id = ?8",
                        params![
                            mob_id.as_str(),
                            record.agent_identity,
                            u64_to_sql_key(record.generation),
                            u64_to_sql_key(record.fence_token),
                            record.host_id,
                            u64_to_sql_key(record.host_binding_generation),
                            record.member_session_id,
                            record.request_id,
                        ],
                    )
                    .map_err(se)?;
            }
            tx.commit().map_err(se)?;
            u64::try_from(deleted).map_err(|_| {
                MobStoreError::Internal(
                    "member operator request SQLite prune count overflow".to_string(),
                )
            })
        })
        .await
    }

    async fn delete_member_operator_requests(&self, mob_id: &MobId) -> Result<u64, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let deleted = tx
                .execute(
                    "DELETE FROM mob_runtime_member_operator_requests WHERE mob_id = ?1",
                    params![mob_id.as_str()],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            u64::try_from(deleted).map_err(|_| {
                MobStoreError::Internal("member operator request delete count overflow".to_string())
            })
        })
        .await
    }

    async fn load_placed_spawn(
        &self,
        mob_id: &MobId,
        agent_identity: &str,
    ) -> Result<Option<MobPlacedSpawnCarrierRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let agent_identity = agent_identity.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_read_connection(&path)?;
            let row: Option<Vec<u8>> = conn
                .query_row(
                    "SELECT record_json FROM mob_runtime_placed_spawns
                     WHERE mob_id = ?1 AND agent_identity = ?2",
                    params![mob_id.as_str(), agent_identity],
                    |row| row.get(0),
                )
                .optional()
                .map_err(engine_error)?;
            let record: Option<MobPlacedSpawnCarrierRecord> =
                row.map(|bytes| decode_json(&bytes)).transpose()?;
            if let Some(record) = &record {
                record.validate_for_store_key(&mob_id, &agent_identity)?;
            }
            Ok(record)
        })
        .await
    }

    async fn list_placed_spawns(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobPlacedSpawnCarrierRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_read_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT agent_identity, record_json FROM mob_runtime_placed_spawns
                     WHERE mob_id = ?1 ORDER BY agent_identity",
                )
                .map_err(engine_error)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
                })
                .map_err(engine_error)?;
            let mut records = Vec::new();
            for row in rows {
                let (agent_identity, bytes) = row.map_err(engine_error)?;
                let record: MobPlacedSpawnCarrierRecord = decode_json(&bytes)?;
                record.validate_for_store_key(&mob_id, &agent_identity)?;
                records.push(record);
            }
            Ok(records)
        })
        .await
    }

    async fn begin_placed_spawn_if_absent(
        &self,
        mob_id: &MobId,
        record: &MobPlacedSpawnCarrierRecord,
        authority: &MobPlacedSpawnPendingPersistenceAuthority,
    ) -> Result<BeginPlacedSpawnResult, MobStoreError> {
        record.validate_for_mob(mob_id)?;
        authority.verify_record(record)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let row: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT record_json FROM mob_runtime_placed_spawns
                     WHERE mob_id = ?1 AND agent_identity = ?2",
                    params![mob_id.as_str(), record.agent_identity],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let result = if let Some(bytes) = row {
                let existing: MobPlacedSpawnCarrierRecord = decode_json(&bytes)?;
                existing.validate_for_store_key(&mob_id, &record.agent_identity)?;
                if !existing.same_attempt_as(&record) {
                    BeginPlacedSpawnResult::Conflict
                } else {
                    match existing.phase {
                        PlacedSpawnCarrierPhase::Pending => {
                            BeginPlacedSpawnResult::ExistingExactPending
                        }
                        PlacedSpawnCarrierPhase::Committed(_) => {
                            BeginPlacedSpawnResult::ExistingExactCommitted
                        }
                    }
                }
            } else {
                tx.execute(
                    "INSERT INTO mob_runtime_placed_spawns
                     (mob_id, agent_identity, record_json) VALUES (?1, ?2, ?3)",
                    params![
                        mob_id.as_str(),
                        record.agent_identity,
                        encode_json(&record)?
                    ],
                )
                .map_err(se)?;
                BeginPlacedSpawnResult::Inserted
            };
            tx.commit().map_err(se)?;
            Ok(result)
        })
        .await
    }

    async fn compare_and_commit_placed_spawn(
        &self,
        mob_id: &MobId,
        expected_pending: &MobPlacedSpawnCarrierRecord,
        committed: &MobPlacedSpawnCarrierRecord,
        authority: &MobPlacedSpawnCommitPersistenceAuthority,
    ) -> Result<CommitPlacedSpawnResult, MobStoreError> {
        expected_pending.validate_for_mob(mob_id)?;
        committed.validate_for_mob(mob_id)?;
        authority.verify_record(committed)?;
        if !matches!(expected_pending.phase, PlacedSpawnCarrierPhase::Pending)
            || !expected_pending.same_attempt_as(committed)
        {
            return Err(MobStoreError::Internal(
                "placed-spawn commit CAS changed its attempt tuple or expected non-pending state"
                    .to_string(),
            ));
        }
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected_pending = expected_pending.clone();
        let committed = committed.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let row: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT record_json FROM mob_runtime_placed_spawns
                     WHERE mob_id = ?1 AND agent_identity = ?2",
                    params![mob_id.as_str(), expected_pending.agent_identity],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let result = match row {
                None => CommitPlacedSpawnResult::Conflict,
                Some(bytes) => {
                    let existing: MobPlacedSpawnCarrierRecord = decode_json(&bytes)?;
                    existing.validate_for_store_key(&mob_id, &expected_pending.agent_identity)?;
                    if existing == committed {
                        CommitPlacedSpawnResult::AlreadyCommittedExact
                    } else if existing == expected_pending {
                        tx.execute(
                            "UPDATE mob_runtime_placed_spawns SET record_json = ?3
                             WHERE mob_id = ?1 AND agent_identity = ?2",
                            params![
                                mob_id.as_str(),
                                expected_pending.agent_identity,
                                encode_json(&committed)?
                            ],
                        )
                        .map_err(se)?;
                        CommitPlacedSpawnResult::Committed
                    } else if existing.same_attempt_as(&expected_pending)
                        && matches!(existing.phase, PlacedSpawnCarrierPhase::Pending)
                    {
                        CommitPlacedSpawnResult::StillPending
                    } else {
                        CommitPlacedSpawnResult::Conflict
                    }
                }
            };
            tx.commit().map_err(se)?;
            Ok(result)
        })
        .await
    }

    async fn compare_and_promote_placed_spawn_binding(
        &self,
        mob_id: &MobId,
        expected: &MobPlacedSpawnCarrierRecord,
        promoted: &MobPlacedSpawnCarrierRecord,
        authority: &MobPlacedSpawnBindingPromotionAuthority,
    ) -> Result<PromotePlacedSpawnBindingResult, MobStoreError> {
        expected.validate_for_mob(mob_id)?;
        promoted.validate_for_mob(mob_id)?;
        authority.verify_records(expected, promoted)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        let promoted = promoted.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let row: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT record_json FROM mob_runtime_placed_spawns
                     WHERE mob_id = ?1 AND agent_identity = ?2",
                    params![mob_id.as_str(), expected.agent_identity],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let result = match row {
                None => PromotePlacedSpawnBindingResult::Conflict,
                Some(bytes) => {
                    let existing: MobPlacedSpawnCarrierRecord = decode_json(&bytes)?;
                    existing.validate_for_store_key(&mob_id, &expected.agent_identity)?;
                    if existing == promoted {
                        PromotePlacedSpawnBindingResult::AlreadyPromotedExact
                    } else if existing == expected {
                        tx.execute(
                            "UPDATE mob_runtime_placed_spawns SET record_json = ?3
                             WHERE mob_id = ?1 AND agent_identity = ?2",
                            params![
                                mob_id.as_str(),
                                expected.agent_identity,
                                encode_json(&promoted)?
                            ],
                        )
                        .map_err(se)?;
                        PromotePlacedSpawnBindingResult::Promoted
                    } else {
                        PromotePlacedSpawnBindingResult::Conflict
                    }
                }
            };
            tx.commit().map_err(se)?;
            Ok(result)
        })
        .await
    }

    async fn compare_and_delete_placed_spawn(
        &self,
        mob_id: &MobId,
        expected: &MobPlacedSpawnCarrierRecord,
        authority: &MobPlacedSpawnCleanupAuthority,
    ) -> Result<DeletePlacedSpawnResult, MobStoreError> {
        expected.validate_for_mob(mob_id)?;
        authority.verify_record(expected)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let row: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT record_json FROM mob_runtime_placed_spawns
                     WHERE mob_id = ?1 AND agent_identity = ?2",
                    params![mob_id.as_str(), expected.agent_identity],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let result = match row {
                None => DeletePlacedSpawnResult::AlreadyAbsent,
                Some(bytes) => {
                    let existing: MobPlacedSpawnCarrierRecord = decode_json(&bytes)?;
                    existing.validate_for_store_key(&mob_id, &expected.agent_identity)?;
                    if existing != expected {
                        DeletePlacedSpawnResult::Conflict
                    } else {
                        tx.execute(
                            "DELETE FROM mob_runtime_placed_spawns
                             WHERE mob_id = ?1 AND agent_identity = ?2",
                            params![mob_id.as_str(), expected.agent_identity],
                        )
                        .map_err(se)?;
                        DeletePlacedSpawnResult::Deleted
                    }
                }
            };
            tx.commit().map_err(se)?;
            Ok(result)
        })
        .await
    }

    async fn list_mob_operator_grants(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobOperatorGrantRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT record_json FROM mob_runtime_operator_grants
                     WHERE mob_id = ?1
                     ORDER BY principal",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            let mut records = Vec::new();
            for row in rows {
                let bytes = row.map_err(se)?;
                records.push(decode_json(&bytes)?);
            }
            Ok(records)
        })
        .await
    }

    async fn put_mob_operator_grant(
        &self,
        mob_id: &MobId,
        record: &MobOperatorGrantRecord,
        authority: &MobOperatorGrantPersistenceAuthority,
    ) -> Result<(), MobStoreError> {
        authority.verify_record(record)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute(
                "INSERT INTO mob_runtime_operator_grants (mob_id, principal, record_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(mob_id, principal) DO UPDATE SET record_json = excluded.record_json",
                params![mob_id.as_str(), record.principal, encode_json(&record)?],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn delete_mob_operator_grant(
        &self,
        mob_id: &MobId,
        principal: &str,
        authority: &MobOperatorGrantDeletionAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_principal(principal)?;
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let principal = principal.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "DELETE FROM mob_runtime_operator_grants
                     WHERE mob_id = ?1 AND principal = ?2",
                    params![mob_id.as_str(), principal],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn delete_mob_operator_grants(&self, mob_id: &MobId) -> Result<u64, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "DELETE FROM mob_runtime_operator_grants WHERE mob_id = ?1",
                    params![mob_id.as_str()],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed as u64)
        })
        .await
    }

    async fn list_member_event_cursors(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobMemberEventCursorRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT record_json FROM mob_runtime_member_event_cursors
                     WHERE mob_id = ?1
                     ORDER BY agent_identity",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            let mut records = Vec::new();
            for row in rows {
                let bytes = row.map_err(se)?;
                records.push(decode_json(&bytes)?);
            }
            Ok(records)
        })
        .await
    }

    async fn put_member_event_cursor(
        &self,
        mob_id: &MobId,
        record: &MobMemberEventCursorRecord,
    ) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute(
                "INSERT INTO mob_runtime_member_event_cursors (mob_id, agent_identity, record_json)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(mob_id, agent_identity) DO UPDATE SET record_json = excluded.record_json",
                params![mob_id.as_str(), record.agent_identity, encode_json(&record)?],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn delete_member_event_cursor(
        &self,
        mob_id: &MobId,
        agent_identity: &str,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let agent_identity = agent_identity.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "DELETE FROM mob_runtime_member_event_cursors
                     WHERE mob_id = ?1 AND agent_identity = ?2",
                    params![mob_id.as_str(), agent_identity],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn delete_member_event_cursors(&self, mob_id: &MobId) -> Result<u64, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "DELETE FROM mob_runtime_member_event_cursors WHERE mob_id = ?1",
                    params![mob_id.as_str()],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed as u64)
        })
        .await
    }

    async fn list_member_live_cleanup_records(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobMemberLiveCleanupRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT record_json FROM mob_runtime_member_live_cleanups
                     WHERE mob_id = ?1 ORDER BY cleanup_id",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            let mut records = Vec::new();
            for row in rows {
                records.push(decode_json(&row.map_err(se)?)?);
            }
            Ok(records)
        })
        .await
    }

    async fn put_member_live_cleanup_record_if_absent(
        &self,
        mob_id: &MobId,
        record: &MobMemberLiveCleanupRecord,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let encoded = encode_json(&record)?;
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO mob_runtime_member_live_cleanups
                     (mob_id, cleanup_id, record_json) VALUES (?1, ?2, ?3)",
                    params![mob_id.as_str(), record.cleanup_id.as_str(), encoded],
                )
                .map_err(se)?;
            if changed == 0 {
                let existing: Vec<u8> = tx
                    .query_row(
                        "SELECT record_json FROM mob_runtime_member_live_cleanups
                         WHERE mob_id = ?1 AND cleanup_id = ?2",
                        params![mob_id.as_str(), record.cleanup_id.as_str()],
                        |row| row.get(0),
                    )
                    .map_err(se)?;
                let existing: MobMemberLiveCleanupRecord = decode_json(&existing)?;
                if existing != record {
                    return Err(MobStoreError::Internal(format!(
                        "member-live cleanup id '{}' was reused for a conflicting record",
                        record.cleanup_id
                    )));
                }
            }
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn delete_member_live_cleanup_record(
        &self,
        mob_id: &MobId,
        expected: &MobMemberLiveCleanupRecord,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let expected_encoded = encode_json(&expected)?;
            let changed = tx
                .execute(
                    "DELETE FROM mob_runtime_member_live_cleanups
                     WHERE mob_id = ?1 AND cleanup_id = ?2 AND record_json = ?3",
                    params![
                        mob_id.as_str(),
                        expected.cleanup_id.as_str(),
                        expected_encoded.as_slice()
                    ],
                )
                .map_err(se)?;
            if changed == 0 {
                let existing: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT record_json FROM mob_runtime_member_live_cleanups
                         WHERE mob_id = ?1 AND cleanup_id = ?2",
                        params![mob_id.as_str(), expected.cleanup_id.as_str()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(se)?;
                if existing.is_some_and(|bytes| bytes != expected_encoded) {
                    return Err(MobStoreError::Internal(format!(
                        "member-live cleanup id '{}' no longer matches its expected immutable record",
                        expected.cleanup_id
                    )));
                }
            }
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn list_forked_participant_member_associations(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobForkedParticipantMemberAssociation>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT record_json FROM mob_forked_participant_member_associations
                     WHERE mob_id = ?1 ORDER BY association_key",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            let mut records = Vec::new();
            for row in rows {
                records.push(decode_json(&row.map_err(se)?)?);
            }
            Ok(records)
        })
        .await
    }

    async fn put_forked_participant_member_association(
        &self,
        mob_id: &MobId,
        record: &MobForkedParticipantMemberAssociation,
    ) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let encoded = encode_json(&record)?;
            tx.execute(
                "INSERT INTO mob_forked_participant_member_associations
                     (mob_id, association_key, record_json) VALUES (?1, ?2, ?3)
                 ON CONFLICT(mob_id, association_key)
                     DO UPDATE SET record_json = excluded.record_json",
                params![mob_id.as_str(), record.association_key.as_str(), encoded],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn delete_forked_participant_member_association(
        &self,
        mob_id: &MobId,
        expected: &MobForkedParticipantMemberAssociation,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let expected_encoded = encode_json(&expected)?;
            let changed = tx
                .execute(
                    "DELETE FROM mob_forked_participant_member_associations
                     WHERE mob_id = ?1 AND association_key = ?2 AND record_json = ?3",
                    params![
                        mob_id.as_str(),
                        expected.association_key.as_str(),
                        expected_encoded.as_slice()
                    ],
                )
                .map_err(se)?;
            if changed == 0 {
                let existing: Option<Vec<u8>> = tx
                    .query_row(
                        "SELECT record_json FROM mob_forked_participant_member_associations
                         WHERE mob_id = ?1 AND association_key = ?2",
                        params![mob_id.as_str(), expected.association_key.as_str()],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(se)?;
                if existing.is_some_and(|bytes| bytes != expected_encoded) {
                    return Err(MobStoreError::CasConflict(format!(
                        "forked participant association '{}' no longer matches the expected record",
                        expected.association_key
                    )));
                }
            }
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn list_external_binding_overlays(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<ExternalBindingOverlayRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT record_json
                     FROM mob_runtime_binding_overlays
                     WHERE mob_id = ?1
                     ORDER BY agent_identity, generation",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map(params![mob_id.as_str()], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            let mut records = Vec::new();
            for row in rows {
                let bytes = row.map_err(se)?;
                records.push(decode_json(&bytes)?);
            }
            Ok(records)
        })
        .await
    }

    async fn put_external_binding_overlay_if_absent(
        &self,
        mob_id: &MobId,
        record: &ExternalBindingOverlayRecord,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO mob_runtime_binding_overlays
                     (mob_id, agent_identity, generation, record_json)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        mob_id.as_str(),
                        record.agent_identity.as_str(),
                        i64::try_from(record.generation.get()).map_err(|_| {
                            MobStoreError::Internal(format!(
                                "generation {} exceeds i64::MAX",
                                record.generation.get()
                            ))
                        })?,
                        encode_json(&record)?,
                    ],
                )
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(changed > 0)
        })
        .await
    }

    async fn upsert_external_binding_overlay(
        &self,
        mob_id: &MobId,
        record: &ExternalBindingOverlayRecord,
    ) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let record = record.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute(
                "INSERT INTO mob_runtime_binding_overlays
                 (mob_id, agent_identity, generation, record_json)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(mob_id, agent_identity, generation)
                 DO UPDATE SET record_json = excluded.record_json",
                params![
                    mob_id.as_str(),
                    record.agent_identity.as_str(),
                    i64::try_from(record.generation.get()).map_err(|_| {
                        MobStoreError::Internal(format!(
                            "generation {} exceeds i64::MAX",
                            record.generation.get()
                        ))
                    })?,
                    encode_json(&record)?,
                ],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn compare_and_set_external_direct_bind(
        &self,
        mob_id: &MobId,
        expected: &ExternalBindingOverlayRecord,
        desired: &ExternalBindingOverlayRecord,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        let desired = desired.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let current = tx
                .query_row(
                    "SELECT record_json FROM mob_runtime_binding_overlays
                     WHERE mob_id = ?1 AND agent_identity = ?2 AND generation = ?3",
                    params![
                        mob_id.as_str(),
                        expected.agent_identity.as_str(),
                        i64::try_from(expected.generation.get()).map_err(|_| {
                            MobStoreError::Internal(format!(
                                "generation {} exceeds i64::MAX",
                                expected.generation.get()
                            ))
                        })?,
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .map(|bytes| decode_json::<ExternalBindingOverlayRecord>(&bytes))
                .transpose()?;
            let applied = match current {
                Some(current) if current == desired => true,
                Some(current) if current == expected => {
                    tx.execute(
                        "UPDATE mob_runtime_binding_overlays SET record_json = ?4
                         WHERE mob_id = ?1 AND agent_identity = ?2 AND generation = ?3",
                        params![
                            mob_id.as_str(),
                            expected.agent_identity.as_str(),
                            i64::try_from(expected.generation.get()).map_err(|_| {
                                MobStoreError::Internal(format!(
                                    "generation {} exceeds i64::MAX",
                                    expected.generation.get()
                                ))
                            })?,
                            encode_json(&desired)?,
                        ],
                    )
                    .map_err(se)?;
                    true
                }
                _ => false,
            };
            tx.commit().map_err(se)?;
            Ok(applied)
        })
        .await
    }

    async fn compare_and_delete_external_direct_bind(
        &self,
        mob_id: &MobId,
        expected: &ExternalBindingOverlayRecord,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let expected = expected.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let generation = i64::try_from(expected.generation.get()).map_err(|_| {
                MobStoreError::Internal(format!(
                    "generation {} exceeds i64::MAX",
                    expected.generation.get()
                ))
            })?;
            let current = tx
                .query_row(
                    "SELECT record_json FROM mob_runtime_binding_overlays
                     WHERE mob_id = ?1 AND agent_identity = ?2 AND generation = ?3",
                    params![
                        mob_id.as_str(),
                        expected.agent_identity.as_str(),
                        generation
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .map(|bytes| decode_json::<ExternalBindingOverlayRecord>(&bytes))
                .transpose()?;
            let applied = match current {
                None => true,
                Some(current) if current == expected => {
                    tx.execute(
                        "DELETE FROM mob_runtime_binding_overlays
                         WHERE mob_id = ?1 AND agent_identity = ?2 AND generation = ?3",
                        params![
                            mob_id.as_str(),
                            expected.agent_identity.as_str(),
                            generation
                        ],
                    )
                    .map_err(se)?;
                    true
                }
                Some(_) => false,
            };
            tx.commit().map_err(se)?;
            Ok(applied)
        })
        .await
    }

    async fn delete_external_binding_overlay(
        &self,
        mob_id: &MobId,
        agent_identity: &AgentIdentity,
        generation: Generation,
    ) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let agent_identity = agent_identity.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute(
                "DELETE FROM mob_runtime_binding_overlays
                 WHERE mob_id = ?1 AND agent_identity = ?2 AND generation = ?3",
                params![
                    mob_id.as_str(),
                    agent_identity.as_str(),
                    i64::try_from(generation.get()).map_err(|_| {
                        MobStoreError::Internal(format!(
                            "generation {} exceeds i64::MAX",
                            generation.get()
                        ))
                    })?,
                ],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn delete_external_binding_overlays(&self, mob_id: &MobId) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute(
                "DELETE FROM mob_runtime_binding_overlays WHERE mob_id = ?1",
                params![mob_id.as_str()],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }
}

// ---------------------------------------------------------------------------
// SqliteMobEventStore
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct SqliteMobEventStore {
    path: PathBuf,
    event_bus: Arc<SqliteMobEventBus>,
}

impl std::fmt::Debug for SqliteMobEventStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteMobEventStore")
            .field("path", &self.path)
            .finish()
    }
}

impl ObserverOwningStore for SqliteMobEventStore {
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        Some(Arc::clone(&self.event_bus))
    }
}

const EVENT_CURSOR_KEY: &str = "next_cursor";

fn validate_initial_mob_created_sqlite(
    tx: &Transaction<'_>,
    proposed: &[NewMobEvent],
) -> Result<(), MobStoreError> {
    if !proposed
        .iter()
        .any(|event| matches!(&event.kind, MobEventKind::MobCreated { .. }))
    {
        return Ok(());
    }
    let has_existing = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM mob_events LIMIT 1)",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(se)?;
    if has_existing {
        let mob_id = proposed
            .iter()
            .find(|event| matches!(&event.kind, MobEventKind::MobCreated { .. }))
            .map(|event| event.mob_id.clone())
            .ok_or_else(|| {
                MobStoreError::Internal(
                    "MobCreated SQLite validation lost its proposed creation event".to_string(),
                )
            })?;
        return Err(MobStoreError::MobDefinitionAlreadyCreated { mob_id });
    }
    validate_initial_mob_created_events(&[], proposed)
}

/// A raw append of `proposed`, refused when it holds a `MobCreated` and the
/// store holds a creation record (see `refuse_raw_creation_over_record`).
fn validate_raw_mob_created_sqlite(
    tx: &Transaction<'_>,
    proposed: &[NewMobEvent],
) -> Result<(), MobStoreError> {
    validate_initial_mob_created_sqlite(tx, proposed)?;
    if !proposed
        .iter()
        .any(|event| matches!(&event.kind, MobEventKind::MobCreated { .. }))
    {
        return Ok(());
    }
    refuse_raw_creation_over_record(read_creation_record(tx)?.as_ref(), proposed)
}

/// The store's creation record ([`MobCreationRecord`]).
fn read_creation_record(conn: &Connection) -> Result<Option<MobCreationRecord>, MobStoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT mob_id, incarnation, origin, provenance, finalized_at_ms
             FROM mob_runtime_incarnations",
        )
        .map_err(se)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<i64>>(4)?,
            ))
        })
        .map_err(se)?;
    let mut records = Vec::new();
    for row in rows {
        let (mob_id, incarnation, origin, provenance, finalized_at_ms) = row.map_err(se)?;
        let incarnation = incarnation.parse().map_err(|error| {
            MobStoreError::Serialization(format!("creation record of mob '{mob_id}': {error}"))
        })?;
        records.push(MobCreationRecord {
            mob_id: MobId::from(mob_id),
            incarnation,
            origin: MobCreationOrigin::parse(&origin)?,
            provenance,
            finalized_at_ms,
        });
    }
    match records.len() {
        0 | 1 => Ok(records.pop()),
        count => Err(MobStoreError::IncarnationInconsistent {
            mob_id: records[0].mob_id.clone(),
            inconsistency: IncarnationInconsistency::MultipleRecords {
                count: u64::try_from(count).unwrap_or(u64::MAX),
            },
        }),
    }
}

fn insert_creation_record(
    tx: &Transaction<'_>,
    record: &MobCreationRecord,
) -> Result<(), MobStoreError> {
    tx.execute(
        "INSERT INTO mob_runtime_incarnations
             (mob_id, incarnation, origin, provenance, finalized_at_ms)
         VALUES (?1, ?2, ?3, ?4, NULL)",
        params![
            record.mob_id.as_str(),
            record.incarnation.to_string(),
            record.origin.as_str(),
            record.provenance,
        ],
    )
    .map_err(se)?;
    Ok(())
}

#[async_trait]
impl private::MobEventStoreSealed for SqliteMobEventStore {
    fn definition_resume_gate(&self) -> Arc<tokio::sync::RwLock<()>> {
        Arc::clone(&self.event_bus.definition_resume_gate)
    }

    async fn acquire_definition_update_claim(
        &self,
    ) -> Result<MobDefinitionUpdateClaim, MobStoreError> {
        let process = self.definition_resume_gate().write_owned().await;
        let path = self.path.clone();
        // Through the store's runner for an answer that is a hold: the
        // wait is counted for the calling task's owner like a store
        // operation's work, and the fence it answers stays counted until
        // this caller has taken it or, with the caller gone, it is released.
        let fence = spawn_store_hold(move || {
            meerkat_sqlite::ExclusiveFence::acquire(&path, fence_claim_wait(&path))
        })
        .await
        .map_err(|error| {
            MobStoreError::Internal(format!(
                "definition update fence task failed before acquisition: {error}"
            ))
        })?
        .take()
        // A fence that could not be taken within its bound (operations in
        // flight, or another holder) has written nothing and passes by
        // itself: the typed answer ([`door_error`]).
        .map_err(door_error)?;
        Ok(MobDefinitionUpdateClaim::Sqlite {
            _process: process,
            _fence: fence,
        })
    }

    async fn acquire_definition_resume_claim(
        &self,
    ) -> Result<MobDefinitionResumeClaim, MobStoreError> {
        let process = self.definition_resume_gate().read_owned().await;
        let path = self.path.clone();
        // Through the store's runner for an answer that is a hold, as the
        // definition update's claim.
        let guard = spawn_store_hold(move || {
            let started = std::time::Instant::now();
            let wait = fence_claim_wait(&path);
            loop {
                match meerkat_sqlite::OperationGuard::for_database(&path) {
                    Ok(guard) => return Ok(guard),
                    Err(meerkat_sqlite::SqliteStoreError::MaintenanceFenceHeld { .. })
                        if started.elapsed() < wait =>
                    {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    Err(error) => return Err(error),
                }
            }
        })
        .await
        .map_err(|error| {
            MobStoreError::Internal(format!(
                "verified resume fence task failed before acquisition: {error}"
            ))
        })?
        .take()
        // The fence another holder still has after the wait above refuses
        // this resume for now: the typed answer ([`door_error`]), so a
        // restore that meets it here is classed as it is at the open.
        .map_err(door_error)?;
        Ok(MobDefinitionResumeClaim::Sqlite {
            _process: process,
            _guard: guard,
        })
    }

    async fn append_definition_epoch(
        &self,
        event: NewMobEvent,
        authority: &MobDefinitionEpochPersistenceAuthority,
    ) -> Result<MobDefinitionEpochAppendOutcome, MobStoreError> {
        authority.verify_event(&event)?;
        let path = self.path.clone();
        let previous_epoch = authority.previous_epoch;
        let epoch = authority.epoch;
        let expected_event_head_cursor = authority.event_head_cursor;
        let (outcome, appended) = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let mut stmt = tx
                .prepare("SELECT event_json FROM mob_events ORDER BY cursor")
                .map_err(se)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            let mut events = Vec::new();
            for row in rows {
                let bytes = row.map_err(se)?;
                // The mob's event head is its last event: a host's record
                // after it does not move the head, here or where the
                // authority's expected head is read.
                if let Some(existing) = decode_event_row(&bytes)? {
                    events.push(existing);
                }
            }
            drop(stmt);

            let event_head_cursor = events
                .iter()
                .filter(|existing| existing.mob_id == event.mob_id)
                .map(|existing| existing.cursor)
                .max()
                .unwrap_or(0);
            if event_head_cursor != expected_event_head_cursor {
                return Err(MobStoreError::DefinitionEpochEventHeadConflict {
                    mob_id: event.mob_id,
                    expected: expected_event_head_cursor,
                    actual: event_head_cursor,
                });
            }
            let current = current_definition_authority(&events, &event.mob_id)?;
            let current_epoch = current.as_ref().map_or(0, |(_, epoch)| *epoch);
            let projected_bytes: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT spec_json FROM mob_specs WHERE mob_id = ?1",
                    params![event.mob_id.as_str()],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let projected = projected_bytes
                .as_deref()
                .map(decode_json::<StoredSpec>)
                .transpose()?;
            let proposed = match &event.kind {
                MobEventKind::MobDefinitionUpdated { definition, .. } => (**definition).clone(),
                _ => {
                    return Err(MobStoreError::Internal(
                        "definition epoch append received a non-definition event".to_string(),
                    ));
                }
            };
            if current_epoch == epoch {
                let existing = events
                    .into_iter()
                    .rev()
                    .find(|existing| {
                        existing.mob_id == event.mob_id && existing.kind == event.kind
                    })
                    .ok_or_else(|| {
                        MobStoreError::CasConflict(format!(
                            "mob '{}' definition epoch {epoch} is already committed with different authority",
                            event.mob_id
                        ))
                    })?;
                match projected {
                    Some(stored) if stored.revision == epoch && stored.definition == proposed => {}
                    Some(stored) if stored.revision < epoch => {
                        let payload = StoredSpec {
                            definition: proposed.clone(),
                            revision: epoch,
                        };
                        tx.execute(
                            "INSERT OR REPLACE INTO mob_specs (mob_id, spec_json) VALUES (?1, ?2)",
                            params![event.mob_id.as_str(), encode_json(&payload)?],
                        )
                        .map_err(se)?;
                    }
                    Some(stored) if stored.revision > epoch => {
                        return Err(MobStoreError::MobDefinitionProjectionMismatch {
                            mob_id: event.mob_id,
                            authority_epoch: epoch,
                            projection_revision: stored.revision,
                            kind: crate::error::MobDefinitionProjectionMismatchKind::ProjectionAhead,
                        });
                    }
                    Some(stored) => {
                        return Err(MobStoreError::MobDefinitionProjectionMismatch {
                            mob_id: event.mob_id,
                            authority_epoch: epoch,
                            projection_revision: stored.revision,
                            kind: crate::error::MobDefinitionProjectionMismatchKind::DefinitionMismatch,
                        });
                    }
                    None => {
                        let payload = StoredSpec {
                            definition: proposed.clone(),
                            revision: epoch,
                        };
                        tx.execute(
                            "INSERT INTO mob_specs (mob_id, spec_json) VALUES (?1, ?2)",
                            params![event.mob_id.as_str(), encode_json(&payload)?],
                        )
                        .map_err(se)?;
                    }
                }
                tx.commit().map_err(se)?;
                return Ok((
                    MobDefinitionEpochAppendOutcome::AlreadyCommitted(existing),
                    false,
                ));
            }
            if current_epoch != previous_epoch {
                return Err(MobStoreError::SpecRevisionConflict {
                    mob_id: event.mob_id,
                    expected: Some(previous_epoch),
                    actual: current_epoch,
                });
            }
            let Some(projected) = projected else {
                return Err(MobStoreError::CasConflict(format!(
                    "mob '{}' definition projection is absent at authority epoch {previous_epoch}",
                    event.mob_id
                )));
            };
            let exact_projection_ahead_residue =
                projected.revision == epoch && projected.definition == proposed;
            if projected.revision > previous_epoch && !exact_projection_ahead_residue {
                return Err(MobStoreError::MobDefinitionProjectionMismatch {
                    mob_id: event.mob_id,
                    authority_epoch: previous_epoch,
                    projection_revision: projected.revision,
                    kind: crate::error::MobDefinitionProjectionMismatchKind::ProjectionAhead,
                });
            }
            if projected.revision == previous_epoch
                && current
                    .as_ref()
                    .is_some_and(|(definition, _)| definition != &projected.definition)
            {
                return Err(MobStoreError::MobDefinitionProjectionMismatch {
                    mob_id: event.mob_id,
                    authority_epoch: previous_epoch,
                    projection_revision: projected.revision,
                    kind: crate::error::MobDefinitionProjectionMismatchKind::DefinitionMismatch,
                });
            }
            if projected.revision != previous_epoch && !exact_projection_ahead_residue {
                return Err(MobStoreError::CasConflict(format!(
                    "mob '{}' definition projection changed during epoch CAS",
                    event.mob_id
                )));
            }

            let cursor = next_event_cursor(&tx)?;
            let stored = MobEvent {
                cursor,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id,
                kind: event.kind,
            };
            let projected = StoredSpec {
                definition: proposed,
                revision: epoch,
            };
            tx.execute(
                "UPDATE mob_specs SET spec_json = ?2 WHERE mob_id = ?1",
                params![stored.mob_id.as_str(), encode_json(&projected)?],
            )
            .map_err(se)?;
            let encoded = encode_stored_mob_event(&stored)
                .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            set_next_cursor(&tx, checked_event_cursor_successor(cursor)?)?;
            tx.commit().map_err(se)?;
            Ok((
                MobDefinitionEpochAppendOutcome::Appended(stored),
                true,
            ))
        })
        .await?;
        if appended {
            match &outcome {
                MobDefinitionEpochAppendOutcome::Appended(event) => {
                    self.event_bus.publish_committed(event.clone());
                }
                MobDefinitionEpochAppendOutcome::AlreadyCommitted(_) => {}
            }
        }
        Ok(outcome)
    }

    async fn creation_record(&self) -> Result<Option<MobCreationRecord>, MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            read_creation_record(&conn)
        })
        .await
    }

    async fn append_creation(
        &self,
        event: NewMobEvent,
        owner_binding: Option<NewMobEvent>,
        incarnation: MobIncarnationId,
        provenance: &MobProvenance,
    ) -> Result<MobEvent, MobStoreError> {
        validate_mob_event_write_authority(&event.kind)?;
        let mob_id = validate_creation_event(&event)?.clone();
        if let Some(owner_binding) = owner_binding.as_ref() {
            validate_mob_event_write_authority(&owner_binding.kind)?;
            validate_creation_owner_binding(&mob_id, owner_binding)?;
        }
        let record = MobCreationRecord {
            mob_id,
            incarnation,
            origin: MobCreationOrigin::Created,
            provenance: encode_mob_provenance(provenance)?,
            finalized_at_ms: None,
        };
        let path = self.path.clone();
        let (stored, bound) = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            validate_initial_mob_created_sqlite(&tx, std::slice::from_ref(&event))?;
            // A finalized record is the finished destroy of an earlier mob
            // in a store kept for reuse: this creation replaces it. A live
            // record next to an empty log is a store that disagrees with
            // itself, and nothing is written over it.
            match read_creation_record(&tx)? {
                Some(existing) if !existing.is_finalized() => {
                    return Err(MobStoreError::IncarnationInconsistent {
                        mob_id: existing.mob_id,
                        inconsistency: IncarnationInconsistency::RecordWithoutCreation,
                    });
                }
                Some(_) => {
                    tx.execute(
                        "DELETE FROM mob_runtime_incarnations WHERE finalized_at_ms IS NOT NULL",
                        [],
                    )
                    .map_err(se)?;
                }
                None => {}
            }
            let cursor = next_event_cursor(&tx)?;
            let stored = MobEvent {
                cursor,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id,
                kind: event.kind,
            };
            let encoded = encode_stored_mob_event(&stored)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?;
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            insert_creation_record(&tx, &record)?;
            set_next_cursor(&tx, checked_event_cursor_successor(cursor)?)?;
            // The owner binding is the log's next event, written in this
            // transaction: the creation is committed with it or not at all.
            let bound = match owner_binding {
                Some(owner_binding) => {
                    let cursor = next_event_cursor(&tx)?;
                    let bound = MobEvent {
                        cursor,
                        timestamp: owner_binding.timestamp.unwrap_or_else(Utc::now),
                        mob_id: owner_binding.mob_id,
                        kind: owner_binding.kind,
                    };
                    let encoded = encode_stored_mob_event(&bound)
                        .map_err(|e| MobStoreError::Serialization(e.to_string()))?;
                    tx.execute(
                        "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                        params![cursor_to_i64(cursor)?, bound.mob_id.as_str(), encoded],
                    )
                    .map_err(se)?;
                    set_next_cursor(&tx, checked_event_cursor_successor(cursor)?)?;
                    Some(bound)
                }
                None => None,
            };
            tx.commit().map_err(se)?;
            Ok((stored, bound))
        })
        .await?;
        self.event_bus.publish_committed(stored.clone());
        if let Some(bound) = bound {
            self.event_bus.publish_committed(bound);
        }
        Ok(stored)
    }

    async fn assign_legacy_incarnation(
        &self,
        mob_id: &MobId,
        incarnation: MobIncarnationId,
    ) -> Result<MobCreationRecord, MobStoreError> {
        let record = MobCreationRecord {
            mob_id: mob_id.clone(),
            incarnation,
            origin: MobCreationOrigin::Migrated,
            provenance: encode_mob_provenance(&MobProvenance::Unrecorded)?,
            finalized_at_ms: None,
        };
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            if let Some(existing) = read_creation_record(&tx)? {
                tx.commit().map_err(se)?;
                return Ok(existing);
            }
            let has_events = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM mob_events WHERE mob_id = ?1 LIMIT 1)",
                    params![record.mob_id.as_str()],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(se)?;
            if !has_events {
                return Err(MobStoreError::Internal(format!(
                    "the store holds no events of mob '{}' to assign an incarnation to",
                    record.mob_id
                )));
            }
            insert_creation_record(&tx, &record)?;
            tx.commit().map_err(se)?;
            Ok(record)
        })
        .await
    }
}

#[async_trait]
impl MobEventStore for SqliteMobEventStore {
    async fn begin_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalDeliveryBeginOutcome, MobStoreError> {
        intent.validate()?;
        let path = self.path.clone();
        let intent = intent.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let existing = tx
                .query_row(
                    "SELECT CAST(record_json AS BLOB)
                     FROM mob_external_deliveries
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![
                        intent.mob_id.as_str(),
                        intent.identity.idempotency_key.as_str()
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .map(|bytes| decode_json::<MobExternalDeliveryRecord>(&bytes))
                .transpose()?;
            if let Some(existing) = existing {
                validate_external_delivery_record(
                    &existing,
                    &intent.mob_id,
                    &intent.identity.idempotency_key,
                )?;
                if existing.intent != intent {
                    return Err(MobStoreError::ExternalDeliveryConflict {
                        mob_id: intent.mob_id,
                        idempotency_key: intent.identity.idempotency_key,
                        detail: "stored correlation, target kind, or action digest differs"
                            .to_string(),
                    });
                }
                tx.commit().map_err(se)?;
                return Ok(match existing.phase {
                    MobExternalDeliveryPhase::Begun { repair } => {
                        MobExternalDeliveryBeginOutcome::ExistingBegun { repair }
                    }
                    MobExternalDeliveryPhase::Realizing { run_id, repair } => {
                        MobExternalDeliveryBeginOutcome::ExistingRealizing { run_id, repair }
                    }
                    MobExternalDeliveryPhase::Terminal { terminal } => {
                        MobExternalDeliveryBeginOutcome::ExistingTerminal(terminal)
                    }
                });
            }
            let record = MobExternalDeliveryRecord {
                intent: intent.clone(),
                phase: MobExternalDeliveryPhase::Begun {
                    repair: MobExternalDeliveryRepairState::default(),
                },
            };
            tx.execute(
                "INSERT INTO mob_external_deliveries
                     (mob_id, idempotency_key, record_json)
                 VALUES (?1, ?2, ?3)",
                params![
                    intent.mob_id.as_str(),
                    intent.identity.idempotency_key.as_str(),
                    encode_json(&record)?
                ],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(MobExternalDeliveryBeginOutcome::Begun)
        })
        .await
    }

    async fn complete_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
        terminal: &MobExternalDeliveryTerminal,
    ) -> Result<MobExternalDeliveryCompleteOutcome, MobStoreError> {
        intent.validate()?;
        validate_external_delivery_terminal(terminal)?;
        let path = self.path.clone();
        let intent = intent.clone();
        let terminal = terminal.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes = tx
                .query_row(
                    "SELECT CAST(record_json AS BLOB)
                     FROM mob_external_deliveries
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![
                        intent.mob_id.as_str(),
                        intent.identity.idempotency_key.as_str()
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .ok_or_else(|| {
                    MobStoreError::NotFound(format!(
                        "mob external delivery '{}'",
                        intent.identity.idempotency_key
                    ))
                })?;
            let mut record = decode_json::<MobExternalDeliveryRecord>(&bytes)?;
            validate_external_delivery_record(
                &record,
                &intent.mob_id,
                &intent.identity.idempotency_key,
            )?;
            if record.intent != intent {
                return Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id,
                    idempotency_key: intent.identity.idempotency_key,
                    detail: "terminal authority does not match stored admission".to_string(),
                });
            }
            let outcome = match &record.phase {
                MobExternalDeliveryPhase::Begun { .. } => {
                    record.phase = MobExternalDeliveryPhase::Terminal {
                        terminal: terminal.clone(),
                    };
                    MobExternalDeliveryCompleteOutcome::Completed
                }
                MobExternalDeliveryPhase::Realizing { .. } => {
                    return Err(MobStoreError::ExternalDeliveryConflict {
                        mob_id: intent.mob_id,
                        idempotency_key: intent.identity.idempotency_key,
                        detail: "realizing delivery requires run-bound completion authority"
                            .to_string(),
                    });
                }
                MobExternalDeliveryPhase::Terminal { terminal: existing }
                    if existing == &terminal =>
                {
                    MobExternalDeliveryCompleteOutcome::AlreadyCompleted
                }
                MobExternalDeliveryPhase::Terminal { .. } => {
                    return Err(MobStoreError::ExternalDeliveryConflict {
                        mob_id: intent.mob_id,
                        idempotency_key: intent.identity.idempotency_key,
                        detail: "a different terminal is already committed".to_string(),
                    });
                }
            };
            if outcome == MobExternalDeliveryCompleteOutcome::Completed {
                tx.execute(
                    "UPDATE mob_external_deliveries
                     SET record_json = ?3
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![
                        intent.mob_id.as_str(),
                        intent.identity.idempotency_key.as_str(),
                        encode_json(&record)?
                    ],
                )
                .map_err(se)?;
            }
            tx.commit().map_err(se)?;
            Ok(outcome)
        })
        .await
    }

    async fn claim_external_delivery_realization(
        &self,
        commit: &MobExternalDeliveryRealizationCommit,
    ) -> Result<MobExternalDeliveryClaimOutcome, MobStoreError> {
        let intent = commit.intent();
        intent.validate()?;
        let path = self.path.clone();
        let intent = intent.clone();
        let realization_run_id = commit.run_id().clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes = tx
                .query_row(
                    "SELECT CAST(record_json AS BLOB) FROM mob_external_deliveries
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![
                        intent.mob_id.as_str(),
                        intent.identity.idempotency_key.as_str()
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .ok_or_else(|| {
                    MobStoreError::NotFound(format!(
                        "mob external delivery '{}'",
                        intent.identity.idempotency_key
                    ))
                })?;
            let mut record = decode_json::<MobExternalDeliveryRecord>(&bytes)?;
            validate_external_delivery_record(
                &record,
                &intent.mob_id,
                &intent.identity.idempotency_key,
            )?;
            if record.intent != intent {
                return Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id,
                    idempotency_key: intent.identity.idempotency_key,
                    detail: "realization authority does not match stored admission".to_string(),
                });
            }
            let outcome = match &record.phase {
                MobExternalDeliveryPhase::Begun { repair } => {
                    let repair = *repair;
                    record.phase = MobExternalDeliveryPhase::Realizing {
                        run_id: realization_run_id,
                        repair,
                    };
                    MobExternalDeliveryClaimOutcome::Claimed
                }
                MobExternalDeliveryPhase::Realizing { run_id, repair } => {
                    if run_id != &realization_run_id {
                        return Err(MobStoreError::ExternalDeliveryConflict {
                            mob_id: intent.mob_id,
                            idempotency_key: intent.identity.idempotency_key,
                            detail: "external-delivery realization selected a different target run"
                                .to_string(),
                        });
                    }
                    tx.commit().map_err(se)?;
                    return Ok(MobExternalDeliveryClaimOutcome::ExistingRealizing {
                        run_id: run_id.clone(),
                        repair: *repair,
                    });
                }
                MobExternalDeliveryPhase::Terminal { terminal } => {
                    tx.commit().map_err(se)?;
                    return Ok(MobExternalDeliveryClaimOutcome::ExistingTerminal(
                        terminal.clone(),
                    ));
                }
            };
            tx.execute(
                "UPDATE mob_external_deliveries SET record_json = ?3
                 WHERE mob_id = ?1 AND idempotency_key = ?2",
                params![
                    intent.mob_id.as_str(),
                    intent.identity.idempotency_key.as_str(),
                    encode_json(&record)?
                ],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(outcome)
        })
        .await
    }

    async fn complete_external_delivery_realization(
        &self,
        commit: &MobExternalDeliveryRealizerCompletionCommit,
    ) -> Result<MobExternalDeliveryCompleteOutcome, MobStoreError> {
        let intent = commit.intent();
        intent.validate()?;
        let path = self.path.clone();
        let intent = intent.clone();
        let completion_run_id = commit.run_id().clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes = tx
                .query_row(
                    "SELECT CAST(record_json AS BLOB) FROM mob_external_deliveries
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![
                        intent.mob_id.as_str(),
                        intent.identity.idempotency_key.as_str()
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .ok_or_else(|| {
                    MobStoreError::NotFound(format!(
                        "mob external delivery '{}'",
                        intent.identity.idempotency_key
                    ))
                })?;
            let mut record = decode_json::<MobExternalDeliveryRecord>(&bytes)?;
            validate_external_delivery_record(
                &record,
                &intent.mob_id,
                &intent.identity.idempotency_key,
            )?;
            if record.intent != intent {
                return Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id,
                    idempotency_key: intent.identity.idempotency_key,
                    detail: "realizer completion authority does not match stored admission"
                        .to_string(),
                });
            }
            let outcome = match &record.phase {
                MobExternalDeliveryPhase::Realizing { run_id, .. }
                    if run_id == &completion_run_id =>
                {
                    record.phase = MobExternalDeliveryPhase::Terminal {
                        terminal: MobExternalDeliveryTerminal::Completed,
                    };
                    MobExternalDeliveryCompleteOutcome::Completed
                }
                MobExternalDeliveryPhase::Realizing { .. } => {
                    return Err(MobStoreError::ExternalDeliveryConflict {
                        mob_id: intent.mob_id,
                        idempotency_key: intent.identity.idempotency_key,
                        detail: "realizer completion selected a different target run".to_string(),
                    });
                }
                MobExternalDeliveryPhase::Terminal {
                    terminal: MobExternalDeliveryTerminal::Completed,
                } => MobExternalDeliveryCompleteOutcome::AlreadyCompleted,
                MobExternalDeliveryPhase::Begun { .. } => {
                    return Err(MobStoreError::ExternalDeliveryConflict {
                        mob_id: intent.mob_id,
                        idempotency_key: intent.identity.idempotency_key,
                        detail: "delivery has not crossed the realization fence".to_string(),
                    });
                }
                MobExternalDeliveryPhase::Terminal { .. } => {
                    return Err(MobStoreError::ExternalDeliveryConflict {
                        mob_id: intent.mob_id,
                        idempotency_key: intent.identity.idempotency_key,
                        detail: "a different terminal is already committed".to_string(),
                    });
                }
            };
            if outcome == MobExternalDeliveryCompleteOutcome::Completed {
                tx.execute(
                    "UPDATE mob_external_deliveries SET record_json = ?3
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![
                        intent.mob_id.as_str(),
                        intent.identity.idempotency_key.as_str(),
                        encode_json(&record)?
                    ],
                )
                .map_err(se)?;
            }
            tx.commit().map_err(se)?;
            Ok(outcome)
        })
        .await
    }

    async fn abandon_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
        terminal: &MobExternalDeliveryTerminal,
    ) -> Result<MobExternalDeliveryAbandonOutcome, MobStoreError> {
        intent.validate()?;
        validate_external_delivery_terminal(terminal)?;
        let path = self.path.clone();
        let intent = intent.clone();
        let terminal = terminal.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes = tx
                .query_row(
                    "SELECT CAST(record_json AS BLOB) FROM mob_external_deliveries
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![
                        intent.mob_id.as_str(),
                        intent.identity.idempotency_key.as_str()
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .ok_or_else(|| {
                    MobStoreError::NotFound(format!(
                        "mob external delivery '{}'",
                        intent.identity.idempotency_key
                    ))
                })?;
            let mut record = decode_json::<MobExternalDeliveryRecord>(&bytes)?;
            validate_external_delivery_record(
                &record,
                &intent.mob_id,
                &intent.identity.idempotency_key,
            )?;
            if record.intent != intent {
                return Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id,
                    idempotency_key: intent.identity.idempotency_key,
                    detail: "abandonment authority does not match stored admission".to_string(),
                });
            }
            match &record.phase {
                MobExternalDeliveryPhase::Begun { .. } => {
                    record.phase = MobExternalDeliveryPhase::Terminal {
                        terminal: terminal.clone(),
                    };
                }
                MobExternalDeliveryPhase::Realizing { run_id, repair } => {
                    tx.commit().map_err(se)?;
                    return Ok(MobExternalDeliveryAbandonOutcome::ExistingRealizing {
                        run_id: run_id.clone(),
                        repair: *repair,
                    });
                }
                MobExternalDeliveryPhase::Terminal { terminal } => {
                    tx.commit().map_err(se)?;
                    return Ok(MobExternalDeliveryAbandonOutcome::ExistingTerminal(
                        terminal.clone(),
                    ));
                }
            }
            tx.execute(
                "UPDATE mob_external_deliveries SET record_json = ?3
                 WHERE mob_id = ?1 AND idempotency_key = ?2",
                params![
                    intent.mob_id.as_str(),
                    intent.identity.idempotency_key.as_str(),
                    encode_json(&record)?
                ],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(MobExternalDeliveryAbandonOutcome::Abandoned)
        })
        .await
    }

    async fn resolve_external_delivery_after_realizer_fenced(
        &self,
        commit: &MobExternalDeliveryFencedResolutionCommit,
    ) -> Result<MobExternalDeliveryAbandonOutcome, MobStoreError> {
        let intent = commit.intent();
        let terminal = commit.terminal();
        let resolution_run_id = commit.run_id().clone();
        intent.validate()?;
        validate_external_delivery_terminal(terminal)?;
        let path = self.path.clone();
        let intent = intent.clone();
        let terminal = terminal.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes = tx
                .query_row(
                    "SELECT CAST(record_json AS BLOB) FROM mob_external_deliveries
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![
                        intent.mob_id.as_str(),
                        intent.identity.idempotency_key.as_str()
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .ok_or_else(|| {
                    MobStoreError::NotFound(format!(
                        "mob external delivery '{}'",
                        intent.identity.idempotency_key
                    ))
                })?;
            let mut record = decode_json::<MobExternalDeliveryRecord>(&bytes)?;
            validate_external_delivery_record(
                &record,
                &intent.mob_id,
                &intent.identity.idempotency_key,
            )?;
            if record.intent != intent {
                return Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id,
                    idempotency_key: intent.identity.idempotency_key,
                    detail: "owner-fenced resolution authority does not match stored admission"
                        .to_string(),
                });
            }
            match &record.phase {
                MobExternalDeliveryPhase::Begun { .. } => {
                    return Err(MobStoreError::ExternalDeliveryConflict {
                        mob_id: intent.mob_id,
                        idempotency_key: intent.identity.idempotency_key,
                        detail: "owner-fenced resolution requires a realizing delivery".to_string(),
                    });
                }
                MobExternalDeliveryPhase::Realizing { run_id, .. } => {
                    if run_id != &resolution_run_id {
                        return Err(MobStoreError::ExternalDeliveryConflict {
                            mob_id: intent.mob_id,
                            idempotency_key: intent.identity.idempotency_key,
                            detail: "owner-fenced resolution selected a different target run"
                                .to_string(),
                        });
                    }
                    record.phase = MobExternalDeliveryPhase::Terminal {
                        terminal: terminal.clone(),
                    };
                }
                MobExternalDeliveryPhase::Terminal { terminal } => {
                    tx.commit().map_err(se)?;
                    return Ok(MobExternalDeliveryAbandonOutcome::ExistingTerminal(
                        terminal.clone(),
                    ));
                }
            }
            tx.execute(
                "UPDATE mob_external_deliveries SET record_json = ?3
                 WHERE mob_id = ?1 AND idempotency_key = ?2",
                params![
                    intent.mob_id.as_str(),
                    intent.identity.idempotency_key.as_str(),
                    encode_json(&record)?
                ],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(MobExternalDeliveryAbandonOutcome::Abandoned)
        })
        .await
    }

    async fn schedule_external_delivery_repair(
        &self,
        intent: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalDeliveryRepairOutcome, MobStoreError> {
        intent.validate()?;
        let path = self.path.clone();
        let intent = intent.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes = tx
                .query_row(
                    "SELECT CAST(record_json AS BLOB)
                     FROM mob_external_deliveries
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![
                        intent.mob_id.as_str(),
                        intent.identity.idempotency_key.as_str()
                    ],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .ok_or_else(|| {
                    MobStoreError::NotFound(format!(
                        "mob external delivery '{}'",
                        intent.identity.idempotency_key
                    ))
                })?;
            let mut record = decode_json::<MobExternalDeliveryRecord>(&bytes)?;
            validate_external_delivery_record(
                &record,
                &intent.mob_id,
                &intent.identity.idempotency_key,
            )?;
            if record.intent != intent {
                return Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id,
                    idempotency_key: intent.identity.idempotency_key,
                    detail: "repair authority does not match stored admission".to_string(),
                });
            }
            let outcome = match &mut record.phase {
                MobExternalDeliveryPhase::Begun { repair } => {
                    *repair = next_external_delivery_repair_state(
                        *repair,
                        external_delivery_repair_now_ms()?,
                    );
                    MobExternalDeliveryRepairOutcome::Scheduled(*repair)
                }
                MobExternalDeliveryPhase::Realizing { repair, .. } => {
                    *repair = next_external_delivery_repair_state(
                        *repair,
                        external_delivery_repair_now_ms()?,
                    );
                    MobExternalDeliveryRepairOutcome::Scheduled(*repair)
                }
                MobExternalDeliveryPhase::Terminal { terminal } => {
                    tx.commit().map_err(se)?;
                    return Ok(MobExternalDeliveryRepairOutcome::ExistingTerminal(
                        terminal.clone(),
                    ));
                }
            };
            tx.execute(
                "UPDATE mob_external_deliveries
                 SET record_json = ?3
                 WHERE mob_id = ?1 AND idempotency_key = ?2",
                params![
                    intent.mob_id.as_str(),
                    intent.identity.idempotency_key.as_str(),
                    encode_json(&record)?
                ],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(outcome)
        })
        .await
    }

    async fn load_external_delivery(
        &self,
        mob_id: &MobId,
        idempotency_key: &str,
    ) -> Result<Option<MobExternalDeliveryRecord>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let idempotency_key = idempotency_key.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let record = conn
                .query_row(
                    "SELECT CAST(record_json AS BLOB)
                     FROM mob_external_deliveries
                     WHERE mob_id = ?1 AND idempotency_key = ?2",
                    params![mob_id.as_str(), idempotency_key.as_str()],
                    |row| row.get::<_, Vec<u8>>(0),
                )
                .optional()
                .map_err(se)?
                .map(|bytes| decode_json::<MobExternalDeliveryRecord>(&bytes))
                .transpose()?;
            if let Some(record) = &record {
                validate_external_delivery_record(record, &mob_id, &idempotency_key)?;
            }
            Ok(record)
        })
        .await
    }

    async fn append(&self, event: NewMobEvent) -> Result<MobEvent, MobStoreError> {
        validate_mob_event_write_authority(&event.kind)?;

        let path = self.path.clone();
        let stored = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            validate_raw_mob_created_sqlite(&tx, std::slice::from_ref(&event))?;
            let cursor = next_event_cursor(&tx)?;
            let stored = MobEvent {
                cursor,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id,
                kind: event.kind,
            };
            let encoded = encode_stored_mob_event(&stored)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?;
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            set_next_cursor(&tx, checked_event_cursor_successor(cursor)?)?;
            tx.commit().map_err(se)?;
            Ok(stored)
        })
        .await?;
        self.event_bus.publish_committed(stored.clone());
        Ok(stored)
    }

    async fn append_terminal_event_if_absent(
        &self,
        event: NewMobEvent,
    ) -> Result<Option<MobEvent>, MobStoreError> {
        let Some((run_id, flow_id)) = terminal_event_identity(&event.kind) else {
            return Err(MobStoreError::Internal(
                "append_terminal_event_if_absent requires a terminal flow event".to_string(),
            ));
        };
        let run_id = run_id.clone();
        let flow_id = flow_id.clone();
        let mob_id = event.mob_id.clone();

        let path = self.path.clone();
        let stored = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let mut stmt = tx
                .prepare("SELECT event_json FROM mob_events ORDER BY cursor")
                .map_err(se)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            for row in rows {
                let bytes = row.map_err(se)?;
                // A host's record is none of the events this scan looks for.
                let Some(existing) = decode_event_row(&bytes)? else {
                    continue;
                };
                if existing.mob_id == mob_id
                    && terminal_event_identity(&existing.kind).is_some_and(
                        |(existing_run_id, existing_flow_id)| {
                            existing_run_id == &run_id && existing_flow_id == &flow_id
                        },
                    )
                {
                    return Ok(None);
                }
            }
            drop(stmt);

            let cursor = next_event_cursor(&tx)?;
            let stored = MobEvent {
                cursor,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id,
                kind: event.kind,
            };
            let encoded = encode_stored_mob_event(&stored)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?;
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            set_next_cursor(&tx, checked_event_cursor_successor(cursor)?)?;
            tx.commit().map_err(se)?;
            Ok(Some(stored))
        })
        .await?;
        if let Some(stored) = stored.as_ref() {
            self.event_bus.publish_committed(stored.clone());
        }
        Ok(stored)
    }

    async fn append_step_failed_event_if_absent(
        &self,
        event: NewMobEvent,
    ) -> Result<Option<MobEvent>, MobStoreError> {
        validate_mob_event_write_authority(&event.kind)?;
        let Some((run_id, step_id, _)) = step_failed_event_identity(&event.kind) else {
            return Err(MobStoreError::Internal(
                "append_step_failed_event_if_absent requires a StepFailed event".to_string(),
            ));
        };
        let run_id = run_id.clone();
        let step_id = step_id.clone();
        let mob_id = event.mob_id.clone();

        let path = self.path.clone();
        let stored = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let mut stmt = tx
                .prepare("SELECT event_json FROM mob_events ORDER BY cursor")
                .map_err(se)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            let mut exact_replay = false;
            for row in rows {
                let bytes = row.map_err(se)?;
                // A host's record is none of the events this scan looks for.
                let Some(existing) = decode_event_row(&bytes)? else {
                    continue;
                };
                if existing.mob_id != mob_id {
                    continue;
                }
                let Some((existing_run_id, existing_step_id, _)) =
                    step_failed_event_identity(&existing.kind)
                else {
                    continue;
                };
                if existing_run_id == &run_id && existing_step_id == &step_id {
                    if existing.kind != event.kind {
                        return Err(MobStoreError::Internal(format!(
                            "StepFailed event conflict for run '{run_id}' step '{step_id}'"
                        )));
                    }
                    exact_replay = true;
                }
            }
            drop(stmt);
            if exact_replay {
                return Ok(None);
            }

            let cursor = next_event_cursor(&tx)?;
            let stored = MobEvent {
                cursor,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id,
                kind: event.kind,
            };
            let encoded = encode_stored_mob_event(&stored)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?;
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            set_next_cursor(&tx, checked_event_cursor_successor(cursor)?)?;
            tx.commit().map_err(se)?;
            Ok(Some(stored))
        })
        .await?;
        if let Some(stored) = stored.as_ref() {
            self.event_bus.publish_committed(stored.clone());
        }
        Ok(stored)
    }

    async fn append_fork_job_terminal_if_absent(
        &self,
        event: NewMobEvent,
    ) -> Result<Option<MobEvent>, MobStoreError> {
        validate_mob_event_write_authority(&event.kind)?;
        // Fail before opening a transaction when the event is not a terminal.
        super::ForkJobTerminalScan::new(&event)?;

        let path = self.path.clone();
        let stored = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let mut stmt = tx
                .prepare("SELECT event_json FROM mob_events ORDER BY cursor")
                .map_err(se)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, Vec<u8>>(0))
                .map_err(se)?;
            let mut scan = super::ForkJobTerminalScan::new(&event)?;
            for row in rows {
                let bytes = row.map_err(se)?;
                // A host's record is none of the events this scan looks for.
                let Some(existing) = decode_event_row(&bytes)? else {
                    continue;
                };
                scan.observe(&existing);
            }
            drop(stmt);
            if scan.finish()? {
                return Ok(None);
            }

            let cursor = next_event_cursor(&tx)?;
            let stored = MobEvent {
                cursor,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id,
                kind: event.kind,
            };
            let encoded = encode_stored_mob_event(&stored)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?;
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            set_next_cursor(&tx, checked_event_cursor_successor(cursor)?)?;
            tx.commit().map_err(se)?;
            Ok(Some(stored))
        })
        .await?;
        if let Some(stored) = stored.as_ref() {
            self.event_bus.publish_committed(stored.clone());
        }
        Ok(stored)
    }

    async fn append_batch(&self, batch: Vec<NewMobEvent>) -> Result<Vec<MobEvent>, MobStoreError> {
        for event in &batch {
            validate_mob_event_write_authority(&event.kind)?;
        }

        let path = self.path.clone();
        let stored = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            validate_raw_mob_created_sqlite(&tx, &batch)?;
            let mut cursor = next_event_cursor(&tx)?;
            let mut results = Vec::with_capacity(batch.len());
            for event in batch {
                let stored = MobEvent {
                    cursor,
                    timestamp: event.timestamp.unwrap_or_else(Utc::now),
                    mob_id: event.mob_id,
                    kind: event.kind,
                };
                let encoded = encode_stored_mob_event(&stored)
                    .map_err(|e| MobStoreError::Serialization(e.to_string()))?;
                tx.execute(
                    "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                    params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
                )
                .map_err(se)?;
                results.push(stored);
                cursor = checked_event_cursor_successor(cursor)?;
            }
            set_next_cursor(&tx, cursor)?;
            tx.commit().map_err(se)?;
            Ok(results)
        })
        .await?;
        self.event_bus.publish_committed_batch(&stored);
        Ok(stored)
    }

    async fn poll(&self, after_cursor: u64, limit: usize) -> Result<Vec<MobEvent>, MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            poll_events_sync(&path, after_cursor, limit)
        })
        .await
    }

    async fn replay_all(&self) -> Result<Vec<MobEvent>, MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            replay_journal_sync(&path).map(|journal| journal.events)
        })
        .await
    }

    async fn append_record(
        &self,
        record: NewMobJournalRecord,
    ) -> Result<MobJournalRecord, MobStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        let keep_fault = match record.kind {
            crate::event::MobJournalRecordKind::MobOwnerArchiveCleanupCleared => {
                keep_append_fault::take(&record.mob_id)
            }
            // The fault is the keep's: a record of another kind takes none.
            crate::event::MobJournalRecordKind::MemberOperationOwnerRecorded(_) => None,
        };
        #[cfg(any(test, feature = "test-support"))]
        if keep_fault.is_some_and(KeepAppendFaultForTest::read_back_fails) {
            keep_append_fault::arm_read_back_failure(&self.path);
        }
        #[cfg(any(test, feature = "test-support"))]
        if keep_fault.is_some_and(KeepAppendFaultForTest::before_write) {
            return Err(MobStoreError::Internal(
                "forced mob event store owner-archive cleanup clearing failure before append"
                    .to_string(),
            ));
        }

        let path = self.path.clone();
        let stored = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            // A record takes the journal's next cursor, as an event does.
            let cursor = next_event_cursor(&tx)?;
            let stored = MobJournalRecord {
                cursor,
                timestamp: record.timestamp.unwrap_or_else(Utc::now),
                mob_id: record.mob_id,
                kind: record.kind,
            };
            let encoded = encode_stored_mob_journal_record(&stored)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?;
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            set_next_cursor(&tx, checked_event_cursor_successor(cursor)?)?;
            tx.commit().map_err(se)?;
            Ok(stored)
        })
        .await?;
        // A record is not an event: nothing is sent to event subscribers.
        #[cfg(any(test, feature = "test-support"))]
        if keep_fault.is_some_and(|fault| !fault.before_write()) {
            return Err(MobStoreError::Internal(
                "forced mob event store owner-archive cleanup clearing lost append acknowledgement"
                    .to_string(),
            ));
        }
        Ok(stored)
    }

    async fn replay_journal(&self) -> Result<MobJournal, MobStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if keep_append_fault::take_read_back_failure(&self.path) {
            return Err(MobStoreError::Internal(
                "forced mob event store journal replay failure".to_string(),
            ));
        }
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || replay_journal_sync(&path)).await
    }

    async fn latest_cursor(&self) -> Result<u64, MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            latest_event_cursor_sync(&path)
        })
        .await
    }

    fn subscribe(&self) -> Result<super::MobEventReceiver, MobStoreError> {
        Ok(self.event_bus.subscribe())
    }

    async fn clear(&self) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute("DELETE FROM mob_events", []).map_err(se)?;
            // The cleared log is a finished destroy: its creation record
            // stays, finalized, until the store's files are removed.
            tx.execute(
                "UPDATE mob_runtime_incarnations SET finalized_at_ms = ?1
                 WHERE finalized_at_ms IS NULL",
                params![creation_finalized_at_ms()],
            )
            .map_err(se)?;
            tx.execute(
                "INSERT OR REPLACE INTO mob_event_meta (key, value) VALUES (?1, ?2)",
                params![EVENT_CURSOR_KEY, 1i64],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn prune(&self, older_than: DateTime<Utc>) -> Result<u64, MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;

            // Read all events, delete those older than the threshold.
            // Events store timestamp inside JSON, so we must deserialize to check.
            let mut stmt = tx
                .prepare("SELECT cursor, event_json FROM mob_events ORDER BY cursor")
                .map_err(se)?;
            let rows: Vec<(i64, Vec<u8>)> = stmt
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(se)?
                .collect::<Result<_, _>>()
                .map_err(se)?;
            drop(stmt);

            let mut removed = 0u64;
            for (cursor_val, bytes) in rows {
                // A host's record is never pruned: it is replayed into the
                // mob's machine state at every start.
                let Some(event) = decode_event_row(&bytes)? else {
                    continue;
                };
                if event.timestamp < older_than
                    && !identity_structural_projection_is_anchor(&event.kind)
                {
                    tx.execute(
                        "DELETE FROM mob_events WHERE cursor = ?1",
                        params![cursor_val],
                    )
                    .map_err(se)?;
                    removed = removed.saturating_add(1);
                }
            }
            tx.commit().map_err(se)?;
            Ok(removed)
        })
        .await
    }
}

fn get_next_cursor(conn: &Connection) -> Result<u64, MobStoreError> {
    repair_next_event_cursor(conn)
}

/// Reconcile the cached allocator high-water with the physical event table.
/// Missing, malformed, or regressed metadata can never turn into a permanent
/// primary-key conflict. A valid metadata value above MAX(cursor) is retained
/// so pruning never reuses a previously issued cursor.
fn repair_next_event_cursor(conn: &Connection) -> Result<u64, MobStoreError> {
    // The door runs this at every open, and an append runs it inside its
    // write transaction. Its statements answer as the door does
    // ([`engine_error`]); inside a write transaction the database is
    // already this connection's, so nothing changes for an append.
    let physical_max: Option<i64> = conn
        .query_row("SELECT MAX(cursor) FROM mob_events", [], |row| row.get(0))
        .map_err(engine_error)?;
    let physical_floor = match physical_max {
        Some(max) if max > 0 => {
            let cursor = u64::try_from(max).map_err(se)?;
            if cursor >= i64::MAX as u64 {
                i64::MAX as u64
            } else {
                cursor + 1
            }
        }
        _ => 1,
    };
    let stored: Option<rusqlite::types::Value> = conn
        .query_row(
            "SELECT value FROM mob_event_meta WHERE key = ?1",
            params![EVENT_CURSOR_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(engine_error)?;
    let stored_next = match &stored {
        Some(rusqlite::types::Value::Integer(value)) if *value > 0 => u64::try_from(*value).ok(),
        _ => None,
    };
    let next = stored_next.map_or(physical_floor, |stored| stored.max(physical_floor));
    if stored_next != Some(next) {
        set_next_cursor(conn, next)?;
    }
    Ok(next)
}

fn next_event_cursor(tx: &Transaction<'_>) -> Result<u64, MobStoreError> {
    let cursor = get_next_cursor(tx)?;
    if cursor >= i64::MAX as u64 {
        return Err(MobStoreError::Internal(
            "mob event cursor is exhausted".to_string(),
        ));
    }
    Ok(cursor)
}

fn checked_event_cursor_successor(cursor: u64) -> Result<u64, MobStoreError> {
    cursor
        .checked_add(1)
        .filter(|next| i64::try_from(*next).is_ok())
        .ok_or_else(|| MobStoreError::Internal("mob event cursor is exhausted".to_string()))
}

fn set_next_cursor(conn: &Connection, value: u64) -> Result<(), MobStoreError> {
    conn.execute(
        "INSERT OR REPLACE INTO mob_event_meta (key, value) VALUES (?1, ?2)",
        params![EVENT_CURSOR_KEY, cursor_to_i64(value)?],
    )
    .map_err(engine_error)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// SqliteMobRunStore
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct SqliteMobRunStore {
    path: PathBuf,
    /// The bus terminal flow events are published on, kept from the bundle
    /// that made this store: a terminal CAS never attaches or creates an
    /// observer of its own.
    event_bus: Arc<SqliteMobEventBus>,
}

#[derive(Debug, Clone, Copy)]
enum MissingRunCasBehavior {
    ReturnFalse,
    NotFound,
}

impl std::fmt::Debug for SqliteMobRunStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteMobRunStore")
            .field("path", &self.path)
            .finish()
    }
}

impl ObserverOwningStore for SqliteMobRunStore {
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        Some(Arc::clone(&self.event_bus))
    }
}

impl SqliteMobRunStore {
    async fn update_run_with_authority_if<F>(
        &self,
        run_id: &RunId,
        missing_behavior: MissingRunCasBehavior,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
        update: F,
    ) -> Result<bool, MobStoreError>
    where
        F: FnOnce(&mut MobRun) -> Result<bool, MobStoreError> + Send + 'static,
    {
        let path = self.path.clone();
        let key = run_id.to_string();
        let run_id = run_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes = load_run_bytes(&tx, &key)?;
            let Some(bytes) = bytes else {
                return match missing_behavior {
                    MissingRunCasBehavior::ReturnFalse => Ok(false),
                    MissingRunCasBehavior::NotFound => {
                        Err(MobStoreError::NotFound(format!("run not found: {run_id}")))
                    }
                };
            };
            let mut run: MobRun = decode_json(&bytes)?;
            if !update(&mut run)? {
                return Ok(false);
            }
            run.append_flow_authority_inputs(authority_inputs)
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            run.validate_flow_authority_projection()
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            write_run_json(&tx, &key, &run)?;
            tx.commit().map_err(se)?;
            Ok(true)
        })
        .await
    }
}

#[async_trait]
impl MobRunStore for SqliteMobRunStore {
    async fn create_run(&self, run: MobRun) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let key = run.run_id.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;

            let exists: bool = tx
                .query_row(
                    "SELECT 1 FROM mob_runs WHERE run_id = ?1",
                    params![key],
                    |_| Ok(true),
                )
                .optional()
                .map_err(se)?
                .unwrap_or(false);
            if exists {
                return Err(MobStoreError::Internal(format!(
                    "run already exists: {}",
                    run.run_id
                )));
            }
            run.validate_flow_authority_projection()
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;

            let encoded = encode_json(&run)?;
            tx.execute(
                "INSERT INTO mob_runs (run_id, run_json) VALUES (?1, ?2)",
                params![key, encoded],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn get_run(&self, run_id: &RunId) -> Result<Option<MobRun>, MobStoreError> {
        let path = self.path.clone();
        let key = run_id.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_read_connection(&path)?;
            let bytes: Option<Vec<u8>> = conn
                .query_row(
                    "SELECT run_json FROM mob_runs WHERE run_id = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(engine_error)?;
            match bytes {
                Some(b) => Ok(Some(decode_json(&b)?)),
                None => Ok(None),
            }
        })
        .await
    }

    async fn list_runs(
        &self,
        mob_id: &MobId,
        flow_id: Option<&FlowId>,
    ) -> Result<Vec<MobRun>, MobStoreError> {
        let path = self.path.clone();
        let mob_id = mob_id.clone();
        let flow_id = flow_id.cloned();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_read_connection(&path)?;
            // The run table has no mob column, so the list reads every row.
            // It decodes only the records of the mob that asks: another
            // mob's record, readable or not, is not this list's to read.
            let mut stmt = conn
                .prepare("SELECT run_id, run_json FROM mob_runs")
                .map_err(engine_error)?;
            let rows = stmt
                .query_map([], |row| {
                    let run_key = match row.get_ref(0)? {
                        rusqlite::types::ValueRef::Text(text) => {
                            String::from_utf8_lossy(text).into_owned()
                        }
                        // The store writes a text key. Any other value is
                        // named as SQLite holds it, so that reading the key
                        // fails no list.
                        other => format!("{other:?}"),
                    };
                    Ok((run_key, row.get::<_, Vec<u8>>(1)?))
                })
                .map_err(engine_error)?;
            let mut runs = Vec::new();
            for row in rows {
                let (run_key, bytes) = row.map_err(engine_error)?;
                if stored_run_owner(&run_key, &bytes)? != mob_id {
                    continue;
                }
                let run: MobRun = serde_json::from_slice(&bytes).map_err(|error| {
                    MobStoreError::Serialization(format!(
                        "run record '{run_key}' of mob '{mob_id}' cannot be read: {error}"
                    ))
                })?;
                if flow_id.as_ref().is_none_or(|fid| run.flow_id == *fid) {
                    runs.push(run);
                }
            }
            Ok(runs)
        })
        .await
    }

    async fn put_remote_turn_intent(
        &self,
        run_id: &RunId,
        intent: &MobRunRemoteTurnIntent,
    ) -> Result<bool, MobStoreError> {
        if &intent.obligation.run_id != run_id || intent.obligation.dispatch_sequence == 0 {
            return Err(MobStoreError::Internal(format!(
                "remote-turn intent does not match run '{run_id}' or has sequence zero"
            )));
        }
        let path = self.path.clone();
        let run_key = run_id.to_string();
        let sequence = u64_to_sql_key(intent.obligation.dispatch_sequence);
        let intent = intent.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let run_json: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT run_json FROM mob_runs WHERE run_id = ?1",
                    params![run_key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let Some(run_json) = run_json else {
                return Err(MobStoreError::NotFound(format!(
                    "run not found: {}",
                    intent.obligation.run_id
                )));
            };
            let run: MobRun = decode_json(&run_json)?;
            intent
                .validate_for(&run.run_id, &run.mob_id)
                .map_err(MobStoreError::Internal)?;
            let existing: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT intent_json FROM mob_run_remote_turn_intents \
                     WHERE run_id = ?1 AND dispatch_sequence = ?2",
                    params![run_key, sequence],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            if let Some(bytes) = existing {
                let existing: MobRunRemoteTurnIntent = decode_json(&bytes)?;
                if existing != intent {
                    return Err(MobStoreError::Internal(format!(
                        "remote-turn intent sequence {} conflicts for run '{}'",
                        intent.obligation.dispatch_sequence, intent.obligation.run_id
                    )));
                }
                return Ok(false);
            }
            tx.execute(
                "INSERT INTO mob_run_remote_turn_intents \
                 (run_id, dispatch_sequence, intent_json) VALUES (?1, ?2, ?3)",
                params![run_key, sequence, encode_json(&intent)?],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(true)
        })
        .await
    }

    async fn delete_remote_turn_intent(
        &self,
        run_id: &RunId,
        dispatch_sequence: u64,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let run_key = run_id.to_string();
        let sequence = u64_to_sql_key(dispatch_sequence);
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            Ok(conn
                .execute(
                    "DELETE FROM mob_run_remote_turn_intents \
                     WHERE run_id = ?1 AND dispatch_sequence = ?2",
                    params![run_key, sequence],
                )
                .map_err(se)?
                > 0)
        })
        .await
    }

    async fn list_remote_turn_intents(
        &self,
        run_id: &RunId,
    ) -> Result<Vec<MobRunRemoteTurnIntent>, MobStoreError> {
        let path = self.path.clone();
        let run_key = run_id.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_read_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT intent_json FROM mob_run_remote_turn_intents \
                     WHERE run_id = ?1 ORDER BY dispatch_sequence ASC",
                )
                .map_err(engine_error)?;
            let rows = stmt
                .query_map(params![run_key], |row| row.get::<_, Vec<u8>>(0))
                .map_err(engine_error)?;
            let mut intents = Vec::new();
            for row in rows {
                intents.push(decode_json(&row.map_err(engine_error)?)?);
            }
            Ok(intents)
        })
        .await
    }

    async fn put_remote_turn_receipt(
        &self,
        run_id: &RunId,
        receipt: &MobRunRemoteTurnReceipt,
    ) -> Result<bool, MobStoreError> {
        if &receipt.obligation.run_id != run_id || receipt.obligation.dispatch_sequence == 0 {
            return Err(MobStoreError::Internal(format!(
                "remote-turn receipt does not match run '{run_id}' or has sequence zero"
            )));
        }
        let path = self.path.clone();
        let run_key = run_id.to_string();
        let sequence = u64_to_sql_key(receipt.obligation.dispatch_sequence);
        let receipt = receipt.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let run_json: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT run_json FROM mob_runs WHERE run_id = ?1",
                    params![run_key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let Some(run_json) = run_json else {
                return Err(MobStoreError::NotFound(format!(
                    "run not found: {}",
                    receipt.obligation.run_id
                )));
            };
            let run: MobRun = decode_json(&run_json)?;
            let intent_json: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT intent_json FROM mob_run_remote_turn_intents \
                     WHERE run_id = ?1 AND dispatch_sequence = ?2",
                    params![run_key, sequence],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let intent: MobRunRemoteTurnIntent = intent_json
                .map(|bytes| decode_json(&bytes))
                .transpose()?
                .ok_or_else(|| {
                    MobStoreError::Internal(
                        "remote-turn receipt has no exact durable intent".to_string(),
                    )
                })?;
            receipt
                .validate_for(&run.run_id, &run.mob_id, &intent)
                .map_err(MobStoreError::Internal)?;
            let existing: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT receipt_json FROM mob_run_remote_turn_receipts \
                     WHERE run_id = ?1 AND dispatch_sequence = ?2",
                    params![run_key, sequence],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            if let Some(bytes) = existing {
                let existing: MobRunRemoteTurnReceipt = decode_json(&bytes)?;
                if existing != receipt {
                    return Err(MobStoreError::Internal(format!(
                        "remote-turn receipt sequence {} conflicts for run '{}'",
                        receipt.obligation.dispatch_sequence, receipt.obligation.run_id
                    )));
                }
                return Ok(false);
            }
            let bytes = encode_json(&receipt)?;
            tx.execute(
                "INSERT INTO mob_run_remote_turn_receipts \
                 (run_id, dispatch_sequence, receipt_json) VALUES (?1, ?2, ?3)",
                params![run_key, sequence, bytes],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(true)
        })
        .await
    }

    async fn list_remote_turn_receipts(
        &self,
        run_id: &RunId,
    ) -> Result<Vec<MobRunRemoteTurnReceipt>, MobStoreError> {
        let path = self.path.clone();
        let run_key = run_id.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_read_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT receipt_json FROM mob_run_remote_turn_receipts \
                     WHERE run_id = ?1 ORDER BY dispatch_sequence ASC",
                )
                .map_err(engine_error)?;
            let rows = stmt
                .query_map(params![run_key], |row| row.get::<_, Vec<u8>>(0))
                .map_err(engine_error)?;
            let mut receipts = Vec::new();
            for row in rows {
                receipts.push(decode_json(&row.map_err(engine_error)?)?);
            }
            Ok(receipts)
        })
        .await
    }

    async fn delete_remote_turn_receipt(
        &self,
        run_id: &RunId,
        dispatch_sequence: u64,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let run_key = run_id.to_string();
        let sequence = u64_to_sql_key(dispatch_sequence);
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            Ok(conn
                .execute(
                    "DELETE FROM mob_run_remote_turn_receipts \
                     WHERE run_id = ?1 AND dispatch_sequence = ?2",
                    params![run_key, sequence],
                )
                .map_err(se)?
                > 0)
        })
        .await
    }

    async fn cas_flow_state_with_authority(
        &self,
        run_id: &RunId,
        expected: &flow_run::State,
        next: &flow_run::State,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let expected = expected.clone();
        let next = next.clone();
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::ReturnFalse,
            authority_inputs,
            move |run| {
                if run.flow_state != expected {
                    return Ok(false);
                }
                run.flow_state = next;
                Ok(true)
            },
        )
        .await
    }

    async fn cas_run_snapshot_with_authority(
        &self,
        run_id: &RunId,
        expected_status: MobRunStatus,
        expected_flow_state: &flow_run::State,
        next_status: MobRunStatus,
        next_flow_state: &flow_run::State,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let expected_flow_state = expected_flow_state.clone();
        let next_flow_state = next_flow_state.clone();
        let terminality_run_id = run_id.clone();
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::ReturnFalse,
            authority_inputs,
            move |run| {
                let current_terminal =
                    mob_machine_run_status_is_terminal(&terminality_run_id, &run.status)
                        .map_err(|error| MobStoreError::Internal(error.to_string()))?;
                if run.status != expected_status
                    || current_terminal
                    || run.flow_state != expected_flow_state
                {
                    return Ok(false);
                }
                let terminal =
                    mob_machine_run_status_is_terminal(&terminality_run_id, &next_status)
                        .map_err(|error| MobStoreError::Internal(error.to_string()))?;
                run.status = next_status;
                run.flow_state = next_flow_state;
                if terminal && run.completed_at.is_none() {
                    run.completed_at = Some(Utc::now());
                }
                Ok(true)
            },
        )
        .await
    }

    async fn cas_run_snapshot_and_append_terminal_event_with_authority(
        &self,
        run_id: &RunId,
        expected_status: MobRunStatus,
        expected_flow_state: &flow_run::State,
        next_status: MobRunStatus,
        next_flow_state: &flow_run::State,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
        _events: &dyn MobEventStore,
        terminal_event: NewMobEvent,
    ) -> Result<Option<MobEvent>, MobStoreError> {
        // The mob run table and the mob event log live in the same SQLite
        // database file, so the terminal snapshot and the terminal event are
        // committed in ONE transaction — no divergence window between terminal
        // run-status truth and terminal-event truth. The `_events` handle is
        // unused: any event store for this storage bundle shares this database
        // path, and the committed event is broadcast on the per-path bus.
        validate_mob_event_write_authority(&terminal_event.kind)?;
        if terminal_event_identity(&terminal_event.kind).is_none() {
            return Err(MobStoreError::Internal(
                "cas_run_snapshot_and_append_terminal_event_with_authority requires a terminal flow event".to_string(),
            ));
        }
        let path = self.path.clone();
        let key = run_id.to_string();
        let terminality_run_id = run_id.clone();
        let expected_flow_state = expected_flow_state.clone();
        let next_flow_state = next_flow_state.clone();
        let event_bus = Arc::clone(&self.event_bus);
        let stored = run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes = load_run_bytes(&tx, &key)?;
            let Some(bytes) = bytes else {
                return Ok(None);
            };
            let mut run: MobRun = decode_json(&bytes)?;
            let current_terminal =
                mob_machine_run_status_is_terminal(&terminality_run_id, &run.status)
                    .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            if run.status != expected_status
                || current_terminal
                || run.flow_state != expected_flow_state
            {
                return Ok(None);
            }
            let terminal = mob_machine_run_status_is_terminal(&terminality_run_id, &next_status)
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            run.status = next_status;
            run.flow_state = next_flow_state;
            if terminal && run.completed_at.is_none() {
                run.completed_at = Some(Utc::now());
            }
            run.append_flow_authority_inputs(authority_inputs)
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            run.validate_flow_authority_projection()
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            write_run_json(&tx, &key, &run)?;

            let cursor = next_event_cursor(&tx)?;
            let stored = MobEvent {
                cursor,
                timestamp: terminal_event.timestamp.unwrap_or_else(Utc::now),
                mob_id: terminal_event.mob_id,
                kind: terminal_event.kind,
            };
            let encoded = encode_stored_mob_event(&stored)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?;
            tx.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor_to_i64(cursor)?, stored.mob_id.as_str(), encoded],
            )
            .map_err(se)?;
            set_next_cursor(&tx, checked_event_cursor_successor(cursor)?)?;
            tx.commit().map_err(se)?;
            Ok(Some(stored))
        })
        .await?;
        if let Some(stored) = stored.as_ref() {
            event_bus.publish_committed(stored.clone());
        }
        Ok(stored)
    }

    async fn append_step_entry_with_authority(
        &self,
        run_id: &RunId,
        entry: StepLedgerEntry,
        authority: MobRunProvenanceAuthority,
    ) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let key = run_id.to_string();
        let run_id = run_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT run_json FROM mob_runs WHERE run_id = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let Some(bytes) = bytes else {
                return Err(MobStoreError::NotFound(format!("run not found: {run_id}")));
            };
            let mut run: MobRun = decode_json(&bytes)?;
            authority
                .validate_step_entry(&run, &entry)
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            run.step_ledger.push(entry);
            run.validate_flow_authority_projection()
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            let encoded = encode_json(&run)?;
            tx.execute(
                "UPDATE mob_runs SET run_json = ?1 WHERE run_id = ?2",
                params![encoded, key],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn append_step_entry_if_absent_with_authority(
        &self,
        run_id: &RunId,
        entry: StepLedgerEntry,
        authority: MobRunProvenanceAuthority,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let key = run_id.to_string();
        let run_id = run_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT run_json FROM mob_runs WHERE run_id = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let Some(bytes) = bytes else {
                return Err(MobStoreError::NotFound(format!("run not found: {run_id}")));
            };
            let mut run: MobRun = decode_json(&bytes)?;
            authority
                .validate_step_entry(&run, &entry)
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            let is_duplicate = run.step_ledger.iter().any(|existing| {
                existing.step_id == entry.step_id
                    && existing.agent_identity == entry.agent_identity
                    && existing.status == entry.status
            });
            if is_duplicate {
                return Ok(false);
            }
            run.step_ledger.push(entry);
            run.validate_flow_authority_projection()
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            let encoded = encode_json(&run)?;
            tx.execute(
                "UPDATE mob_runs SET run_json = ?1 WHERE run_id = ?2",
                params![encoded, key],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(true)
        })
        .await
    }

    async fn append_failure_entry_with_authority(
        &self,
        run_id: &RunId,
        entry: FailureLedgerEntry,
        authority: MobRunProvenanceAuthority,
    ) -> Result<(), MobStoreError> {
        let path = self.path.clone();
        let key = run_id.to_string();
        let run_id = run_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT run_json FROM mob_runs WHERE run_id = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let Some(bytes) = bytes else {
                return Err(MobStoreError::NotFound(format!("run not found: {run_id}")));
            };
            let mut run: MobRun = decode_json(&bytes)?;
            authority
                .validate_failure_entry(&run, &entry)
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            run.failure_ledger.push(entry);
            run.validate_flow_authority_projection()
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            let encoded = encode_json(&run)?;
            tx.execute(
                "UPDATE mob_runs SET run_json = ?1 WHERE run_id = ?2",
                params![encoded, key],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
    }

    async fn append_failure_entry_if_absent_with_authority(
        &self,
        run_id: &RunId,
        entry: FailureLedgerEntry,
        authority: MobRunProvenanceAuthority,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let key = run_id.to_string();
        let run_id = run_id.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let bytes: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT run_json FROM mob_runs WHERE run_id = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let Some(bytes) = bytes else {
                return Err(MobStoreError::NotFound(format!("run not found: {run_id}")));
            };
            let mut run: MobRun = decode_json(&bytes)?;
            authority
                .validate_failure_entry(&run, &entry)
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            if let Some(existing) = run
                .failure_ledger
                .iter()
                .find(|existing| existing.step_id == entry.step_id)
            {
                if existing.reason == entry.reason
                    && existing.error_report == entry.error_report
                    && existing.error == entry.error
                {
                    return Ok(false);
                }
                return Err(MobStoreError::Internal(format!(
                    "failure ledger conflict for run '{run_id}' step '{}'",
                    entry.step_id
                )));
            }
            run.failure_ledger.push(entry);
            run.validate_flow_authority_projection()
                .map_err(|error| MobStoreError::Internal(error.to_string()))?;
            let encoded = encode_json(&run)?;
            tx.execute(
                "UPDATE mob_runs SET run_json = ?1 WHERE run_id = ?2",
                params![encoded, key],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(true)
        })
        .await
    }

    async fn cas_frame_state_with_authority(
        &self,
        run_id: &RunId,
        frame_id: &FrameId,
        expected: Option<&FrameSnapshot>,
        next: FrameSnapshot,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let frame_id = frame_id.clone();
        let expected = expected.cloned();
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::NotFound,
            authority_inputs,
            move |run| {
                let current = run.frames.get(&frame_id);
                let matches = match (expected.as_ref(), current) {
                    (None, None) => true,
                    (Some(exp), Some(cur)) => exp == cur,
                    _ => false,
                };
                if !matches {
                    return Ok(false);
                }
                run.frames.insert(frame_id, next);
                Ok(true)
            },
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn cas_grant_node_slot_with_authority(
        &self,
        run_id: &RunId,
        expected_run_state: &flow_run::State,
        next_run_state: flow_run::State,
        frame_id: &FrameId,
        expected_frame: &FrameSnapshot,
        next_frame: FrameSnapshot,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let expected_run_state = expected_run_state.clone();
        let frame_id = frame_id.clone();
        let expected_frame = expected_frame.clone();
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::NotFound,
            authority_inputs,
            move |run| {
                if run.flow_state != expected_run_state {
                    return Ok(false);
                }
                if run.frames.get(&frame_id) != Some(&expected_frame) {
                    return Ok(false);
                }
                run.flow_state = next_run_state;
                run.frames.insert(frame_id, next_frame);
                Ok(true)
            },
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn cas_complete_step_and_record_output_with_authority(
        &self,
        run_id: &RunId,
        frame_id: &FrameId,
        expected_frame: &FrameSnapshot,
        next_frame: FrameSnapshot,
        step_output_key: String,
        step_output: serde_json::Value,
        loop_context: Option<(&LoopId, u64)>,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let frame_id = frame_id.clone();
        let expected_frame = expected_frame.clone();
        let loop_context = loop_context.map(|(loop_id, iteration)| (loop_id.clone(), iteration));
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::NotFound,
            authority_inputs,
            move |run| {
                if run.frames.get(&frame_id) != Some(&expected_frame) {
                    return Ok(false);
                }
                run.frames.insert(frame_id, next_frame);
                match loop_context {
                    None => {
                        run.root_step_outputs
                            .insert(StepId::from(step_output_key.as_str()), step_output);
                    }
                    Some((loop_id, iteration)) => {
                        let iteration_index = usize::try_from(iteration).map_err(|_| {
                            MobStoreError::Internal(format!(
                                "loop iteration index {iteration} exceeds usize::MAX on this target"
                            ))
                        })?;
                        let outputs = run.loop_iteration_outputs.entry(loop_id).or_default();
                        while outputs.len() <= iteration_index {
                            outputs.push(indexmap::IndexMap::new());
                        }
                        outputs[iteration_index]
                            .insert(StepId::from(step_output_key.as_str()), step_output);
                    }
                }
                Ok(true)
            },
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn cas_start_loop_with_authority(
        &self,
        run_id: &RunId,
        loop_instance_id: &LoopInstanceId,
        expected_run_state: &flow_run::State,
        next_run_state: flow_run::State,
        frame_id: &FrameId,
        expected_frame: &FrameSnapshot,
        next_frame: FrameSnapshot,
        initial_loop: LoopSnapshot,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let loop_instance_id = loop_instance_id.clone();
        let expected_run_state = expected_run_state.clone();
        let frame_id = frame_id.clone();
        let expected_frame = expected_frame.clone();
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::NotFound,
            authority_inputs,
            move |run| {
                if run.flow_state != expected_run_state {
                    return Ok(false);
                }
                if run.frames.get(&frame_id) != Some(&expected_frame) {
                    return Ok(false);
                }
                if run.loops.contains_key(&loop_instance_id) {
                    return Ok(false);
                }
                run.flow_state = next_run_state;
                run.frames.insert(frame_id, next_frame);
                run.loops.insert(loop_instance_id, initial_loop);
                Ok(true)
            },
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn cas_loop_request_body_frame_with_authority(
        &self,
        run_id: &RunId,
        loop_instance_id: &LoopInstanceId,
        expected_loop: &LoopSnapshot,
        next_loop: LoopSnapshot,
        expected_run_state: &flow_run::State,
        next_run_state: flow_run::State,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let loop_instance_id = loop_instance_id.clone();
        let expected_loop = expected_loop.clone();
        let expected_run_state = expected_run_state.clone();
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::NotFound,
            authority_inputs,
            move |run| {
                if run.flow_state != expected_run_state {
                    return Ok(false);
                }
                if run.loops.get(&loop_instance_id) != Some(&expected_loop) {
                    return Ok(false);
                }
                run.flow_state = next_run_state;
                run.loops.insert(loop_instance_id, next_loop);
                Ok(true)
            },
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn cas_grant_body_frame_start_with_authority(
        &self,
        run_id: &RunId,
        loop_instance_id: &LoopInstanceId,
        expected_loop: &LoopSnapshot,
        next_loop: LoopSnapshot,
        frame_id: &FrameId,
        initial_frame: FrameSnapshot,
        ledger_entry: LoopIterationLedgerEntry,
        expected_run_state: &flow_run::State,
        next_run_state: flow_run::State,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let loop_instance_id = loop_instance_id.clone();
        let expected_loop = expected_loop.clone();
        let frame_id = frame_id.clone();
        let expected_run_state = expected_run_state.clone();
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::NotFound,
            authority_inputs,
            move |run| {
                if run.flow_state != expected_run_state {
                    return Ok(false);
                }
                if run.loops.get(&loop_instance_id) != Some(&expected_loop) {
                    return Ok(false);
                }
                if run.frames.contains_key(&frame_id) {
                    return Ok(false);
                }
                run.flow_state = next_run_state;
                run.loops.insert(loop_instance_id, next_loop);
                run.frames.insert(frame_id, initial_frame);
                append_loop_iteration_ledger_if_absent(run, ledger_entry);
                Ok(true)
            },
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn cas_complete_body_frame_with_authority(
        &self,
        run_id: &RunId,
        loop_instance_id: &LoopInstanceId,
        expected_loop: &LoopSnapshot,
        next_loop: LoopSnapshot,
        frame_id: &FrameId,
        expected_frame: &FrameSnapshot,
        next_frame: FrameSnapshot,
        expected_run_state: &flow_run::State,
        next_run_state: flow_run::State,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let loop_instance_id = loop_instance_id.clone();
        let expected_loop = expected_loop.clone();
        let frame_id = frame_id.clone();
        let expected_frame = expected_frame.clone();
        let expected_run_state = expected_run_state.clone();
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::NotFound,
            authority_inputs,
            move |run| {
                if run.flow_state != expected_run_state {
                    return Ok(false);
                }
                if run.loops.get(&loop_instance_id) != Some(&expected_loop) {
                    return Ok(false);
                }
                if run.frames.get(&frame_id) != Some(&expected_frame) {
                    return Ok(false);
                }
                run.flow_state = next_run_state;
                run.loops.insert(loop_instance_id, next_loop);
                run.frames.insert(frame_id, next_frame);
                Ok(true)
            },
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn cas_complete_loop_with_authority(
        &self,
        run_id: &RunId,
        loop_instance_id: &LoopInstanceId,
        expected_loop: &LoopSnapshot,
        next_loop: LoopSnapshot,
        frame_id: &FrameId,
        expected_frame: &FrameSnapshot,
        next_frame: FrameSnapshot,
        expected_run_state: &flow_run::State,
        next_run_state: flow_run::State,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let loop_instance_id = loop_instance_id.clone();
        let expected_loop = expected_loop.clone();
        let frame_id = frame_id.clone();
        let expected_frame = expected_frame.clone();
        let expected_run_state = expected_run_state.clone();
        self.update_run_with_authority_if(
            run_id,
            MissingRunCasBehavior::NotFound,
            authority_inputs,
            move |run| {
                if run.flow_state != expected_run_state {
                    return Ok(false);
                }
                if run.loops.get(&loop_instance_id) != Some(&expected_loop) {
                    return Ok(false);
                }
                if run.frames.get(&frame_id) != Some(&expected_frame) {
                    return Ok(false);
                }
                run.flow_state = next_run_state;
                run.loops.insert(loop_instance_id, next_loop);
                run.frames.insert(frame_id, next_frame);
                Ok(true)
            },
        )
        .await
    }
}

// ---------------------------------------------------------------------------
// SqliteMobSpecStore
// ---------------------------------------------------------------------------

#[derive(Clone)]
pub struct SqliteMobSpecStore {
    path: PathBuf,
    /// Owns the database's observer while this handle lives, so an observer
    /// drain counts this public reader.
    owner: Arc<SqliteMobEventBus>,
}

impl std::fmt::Debug for SqliteMobSpecStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteMobSpecStore")
            .field("path", &self.path)
            .finish()
    }
}

impl ObserverOwningStore for SqliteMobSpecStore {
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        Some(Arc::clone(&self.owner))
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct StoredSpec {
    definition: MobDefinition,
    revision: u64,
}

#[async_trait]
impl MobSpecStore for SqliteMobSpecStore {
    async fn put_spec(
        &self,
        mob_id: &MobId,
        definition: &MobDefinition,
        revision: Option<u64>,
    ) -> Result<u64, MobStoreError> {
        let path = self.path.clone();
        let key = mob_id.to_string();
        let mob_id = mob_id.clone();
        let definition = definition.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;

            let current: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT spec_json FROM mob_specs WHERE mob_id = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let current_revision = match current {
                Some(bytes) => decode_json::<StoredSpec>(&bytes)?.revision,
                None => 0,
            };

            if let Some(expected) = revision
                && expected != current_revision
            {
                return Err(MobStoreError::SpecRevisionConflict {
                    mob_id,
                    expected: revision,
                    actual: current_revision,
                });
            }

            let next_revision = current_revision + 1;
            let payload = StoredSpec {
                definition,
                revision: next_revision,
            };
            let encoded = encode_json(&payload)?;
            tx.execute(
                "INSERT OR REPLACE INTO mob_specs (mob_id, spec_json) VALUES (?1, ?2)",
                params![key, encoded],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(next_revision)
        })
        .await
    }

    async fn get_spec(
        &self,
        mob_id: &MobId,
    ) -> Result<Option<(MobDefinition, u64)>, MobStoreError> {
        let path = self.path.clone();
        let key = mob_id.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let bytes: Option<Vec<u8>> = conn
                .query_row(
                    "SELECT spec_json FROM mob_specs WHERE mob_id = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            match bytes {
                Some(b) => {
                    let stored: StoredSpec = decode_json(&b)?;
                    Ok(Some((stored.definition, stored.revision)))
                }
                None => Ok(None),
            }
        })
        .await
    }

    async fn list_specs(&self) -> Result<Vec<MobId>, MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn.prepare("SELECT mob_id FROM mob_specs").map_err(se)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(se)?;
            let mut result = Vec::new();
            for row in rows {
                let id = row.map_err(se)?;
                result.push(MobId::from(id));
            }
            Ok(result)
        })
        .await
    }

    async fn delete_spec(
        &self,
        mob_id: &MobId,
        revision: Option<u64>,
    ) -> Result<bool, MobStoreError> {
        let path = self.path.clone();
        let key = mob_id.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;

            let bytes: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT spec_json FROM mob_specs WHERE mob_id = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let Some(bytes) = bytes else {
                return Ok(false);
            };
            let stored: StoredSpec = decode_json(&bytes)?;
            if let Some(expected) = revision
                && expected != stored.revision
            {
                return Ok(false);
            }

            tx.execute("DELETE FROM mob_specs WHERE mob_id = ?1", params![key])
                .map_err(se)?;
            tx.commit().map_err(se)?;
            Ok(true)
        })
        .await
    }
}

// ---------------------------------------------------------------------------
// SqliteRealmProfileStore
// ---------------------------------------------------------------------------

#[derive(Clone)]
/// SQLite-backed forked-participant capability store.
///
/// Follows the bundle conventions exactly: the handle stores only the path,
/// every operation opens one guarded connection through the shared opener
/// (schema preflight + ledger migrations already applied there), and writes run
/// inside one immediate transaction. No DDL runs at operation time and no
/// connection is retained.
///
/// An operation never creates the database: the store's `open`, or the
/// bundle that handed the store out, did. One that reaches a store whose
/// file or directory was removed since answers an error and makes neither
/// again.
pub struct SqliteForkedParticipantStore {
    path: PathBuf,
    /// Owns the database's observer while this handle lives, so an observer
    /// drain counts this public reader.
    /// None for a standalone capability database, which has no observer.
    owner: Option<Arc<SqliteMobEventBus>>,
}

impl std::fmt::Debug for SqliteForkedParticipantStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteForkedParticipantStore")
            .field("path", &self.path)
            .finish()
    }
}

impl ObserverOwningStore for SqliteForkedParticipantStore {
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        self.owner.clone()
    }
}

impl SqliteForkedParticipantStore {
    /// Open a durable capability-only store rooted at an explicit path.
    ///
    /// This follows [`SqliteMobStores::open`] for schema ledger validation and
    /// migrations, without constructing a mob event-bus watcher for a database
    /// that is not itself a mob event log.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MobError> {
        let path = path.as_ref().to_path_buf();
        let _conn = open_connection(&path)?;
        Ok(Self {
            path: std::fs::canonicalize(&path).map_err(se)?,
            owner: None,
        })
    }
}

fn decode_forked_participant_row(
    bytes: &[u8],
    revision: i64,
) -> Result<ForkedParticipantRecord, MobStoreError> {
    let mut record: ForkedParticipantRecord = decode_json(bytes)?;
    // The row's revision column is the CAS authority; the embedded copy is a
    // projection of it and never the other way round.
    record.revision = u64::try_from(revision)
        .map_err(|_| MobStoreError::Serialization("negative capability revision".to_string()))?;
    Ok(record)
}

#[async_trait]
impl ForkedParticipantStore for SqliteForkedParticipantStore {
    async fn insert_reserved(
        &self,
        record: &ForkedParticipantRecord,
    ) -> Result<ForkedParticipantRecord, MobStoreError> {
        let path = self.path.clone();
        let mut stored = record.clone();
        stored.revision = 1;
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let capability_id = stored.capability_id.expose_bearer_token().to_string();
            let request_id = stored.request_id.as_str().to_string();
            let created_at = stored.created_at.to_rfc3339();
            let updated_at = stored.updated_at.to_rfc3339();
            let record_json = encode_json(&stored)?;
            let inserted = tx
                .execute(
                    "INSERT OR IGNORE INTO mob_forked_participants \
                     (capability_id, request_id, record_json, revision, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, 1, ?4, ?5)",
                    params![
                        capability_id,
                        request_id,
                        record_json,
                        created_at,
                        updated_at
                    ],
                )
                .map_err(se)?;
            if inserted == 0 {
                return Err(MobStoreError::CasConflict(format!(
                    "forked participant request {request_id} already reserved a capability"
                )));
            }
            tx.commit().map_err(se)?;
            Ok(stored)
        })
        .await
    }

    async fn load_by_capability_id(
        &self,
        capability_id: &ForkedParticipantCapabilityId,
    ) -> Result<Option<ForkedParticipantRecord>, MobStoreError> {
        let path = self.path.clone();
        let key = capability_id.expose_bearer_token().to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_connection(&path)?;
            let row: Option<(Vec<u8>, i64)> = conn
                .query_row(
                    "SELECT record_json, revision FROM mob_forked_participants \
                     WHERE capability_id = ?1",
                    params![key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(se)?;
            row.map(|(bytes, revision)| decode_forked_participant_row(&bytes, revision))
                .transpose()
        })
        .await
    }

    async fn load_by_request_id(
        &self,
        request_id: &ForkedParticipantRequestId,
    ) -> Result<Option<ForkedParticipantRecord>, MobStoreError> {
        let path = self.path.clone();
        let key = request_id.as_str().to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_connection(&path)?;
            let row: Option<(Vec<u8>, i64)> = conn
                .query_row(
                    "SELECT record_json, revision FROM mob_forked_participants \
                     WHERE request_id = ?1",
                    params![key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(se)?;
            row.map(|(bytes, revision)| decode_forked_participant_row(&bytes, revision))
                .transpose()
        })
        .await
    }

    async fn load_by_fork_session_id(
        &self,
        fork_session_id: &SessionId,
    ) -> Result<Option<ForkedParticipantRecord>, MobStoreError> {
        let path = self.path.clone();
        let key = fork_session_id.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_connection(&path)?;
            let row: Option<(Vec<u8>, i64)> = conn
                .query_row(
                    // Match the PLANNED child id: it is present from insert and
                    // is the same id the activated `capability_ref` carries, so
                    // one predicate resolves both an activated fork and a
                    // durable-but-not-yet-activated planned child. Matching
                    // `capability_ref` alone would leave the crash window
                    // between "child saved" and "activation recorded" invisible
                    // to containment, and that field is omitted entirely before
                    // activation.
                    "SELECT record_json, revision FROM mob_forked_participants \
                     WHERE json_extract(record_json, '$.planned_child_session_id') = ?1",
                    params![key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(se)?;
            row.map(|(bytes, revision)| decode_forked_participant_row(&bytes, revision))
                .transpose()
        })
        .await
    }

    async fn load_exact(
        &self,
        capability: &ForkedParticipantRef,
    ) -> Result<ForkedParticipantRecord, MobStoreError> {
        let presented = capability.clone();
        let record = self
            .load_by_capability_id(presented.capability_id())
            .await?
            .ok_or_else(|| {
                MobStoreError::NotFound(format!(
                    "forked participant capability {} not found",
                    presented.capability_id().correlation_hint()
                ))
            })?;
        forked_participant_exact_reference(record, &presented)
    }

    async fn commit(
        &self,
        record: &ForkedParticipantRecord,
    ) -> Result<ForkedParticipantRecord, MobStoreError> {
        let path = self.path.clone();
        let expected_revision = record.revision;
        let Some(next_revision) = expected_revision.checked_add(1) else {
            return Err(MobStoreError::WriteFailed(format!(
                "forked participant capability {} revision counter is exhausted",
                record.capability_id.correlation_hint()
            )));
        };
        let mut next = record.clone();
        next.revision = next_revision;
        next.updated_at = Utc::now();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let capability_id = next.capability_id.expose_bearer_token().to_string();
            let current: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM mob_forked_participants WHERE capability_id = ?1",
                    params![capability_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let current = current.ok_or_else(|| {
                MobStoreError::NotFound(format!(
                    "forked participant capability {} not found",
                    next.capability_id.correlation_hint()
                ))
            })?;
            let current = u64::try_from(current).map_err(|_| {
                MobStoreError::Serialization("negative capability revision".to_string())
            })?;
            if current != expected_revision {
                return Err(MobStoreError::CasConflict(format!(
                    "forked participant capability {} revision conflict: expected {expected_revision}, actual {current}",
                    next.capability_id.correlation_hint()
                )));
            }
            let updated_at = next.updated_at.to_rfc3339();
            let next_revision = i64::try_from(next.revision).map_err(|_| {
                MobStoreError::WriteFailed("capability revision exceeds the column domain".to_string())
            })?;
            let expected_revision_column = i64::try_from(expected_revision).map_err(|_| {
                MobStoreError::WriteFailed(
                    "expected capability revision exceeds the column domain".to_string(),
                )
            })?;
            let record_json = encode_json(&next)?;
            // The revision fence and the write live in the same immediate
            // transaction, and the row count is asserted rather than assumed.
            let updated_rows = tx
                .execute(
                    "UPDATE mob_forked_participants \
                     SET record_json = ?1, revision = ?2, updated_at = ?3 \
                     WHERE capability_id = ?4 AND revision = ?5",
                    params![
                        record_json,
                        next_revision,
                        updated_at,
                        capability_id,
                        expected_revision_column
                    ],
                )
                .map_err(se)?;
            if updated_rows != 1 {
                return Err(MobStoreError::CasConflict(format!(
                    "forked participant capability {} update matched {updated_rows} rows",
                    next.capability_id.correlation_hint()
                )));
            }
            tx.commit().map_err(se)?;
            Ok(next)
        })
        .await
    }

    async fn list_all(&self) -> Result<Vec<ForkedParticipantRecord>, MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT record_json, revision FROM mob_forked_participants \
                     ORDER BY created_at, request_id",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?))
                })
                .map_err(se)?;
            let mut records = Vec::new();
            for row in rows {
                let (bytes, revision) = row.map_err(se)?;
                records.push(decode_forked_participant_row(&bytes, revision)?);
            }
            Ok(records)
        })
        .await
    }
}

/// Durable temporary-council orchestration custody rooted at an explicit path.
///
/// This shares the realm custody database with
/// [`SqliteForkedParticipantStore`]: both are realm-scoped orchestration
/// custody rather than per-mob event logs, and a council record's only
/// capability custody is a REFERENCE to a capability record in that same file.
#[derive(Clone)]
pub struct SqliteTemporaryCouncilStore {
    path: PathBuf,
}

impl std::fmt::Debug for SqliteTemporaryCouncilStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteTemporaryCouncilStore")
            .field("path", &self.path)
            .finish()
    }
}

impl ObserverOwningStore for SqliteTemporaryCouncilStore {
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        // A standalone database, which has no observer.
        None
    }
}

impl SqliteTemporaryCouncilStore {
    /// Open a durable council-only store rooted at an explicit path.
    ///
    /// Follows [`SqliteMobStores::open`] for schema ledger validation and
    /// migrations, without constructing a mob event-bus watcher for a database
    /// that is not itself a mob event log.
    ///
    /// Of this store's own functions only this creates the database. Its
    /// operations open it without creating: one that reaches a store whose
    /// file or directory was removed since answers an error and makes
    /// neither again.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, MobError> {
        let path = path.as_ref().to_path_buf();
        let _conn = open_connection(&path)?;
        Ok(Self {
            path: std::fs::canonicalize(&path).map_err(se)?,
        })
    }
}

fn decode_temporary_council_row(
    bytes: &[u8],
    revision: i64,
) -> Result<TemporaryCouncilRecord, MobStoreError> {
    let mut record: TemporaryCouncilRecord = decode_json(bytes)?;
    // The row's revision column is the CAS authority; the embedded copy is a
    // projection of it and never the other way round.
    record.revision = u64::try_from(revision)
        .map_err(|_| MobStoreError::Serialization("negative council revision".to_string()))?;
    Ok(record)
}

#[async_trait]
impl TemporaryCouncilStore for SqliteTemporaryCouncilStore {
    fn durability(&self) -> crate::temporary_council::TemporaryCouncilStoreDurability {
        crate::temporary_council::TemporaryCouncilStoreDurability::Durable
    }

    async fn insert_new(
        &self,
        record: &TemporaryCouncilRecord,
    ) -> Result<TemporaryCouncilRecord, MobStoreError> {
        let path = self.path.clone();
        let mut stored = record.clone();
        stored.revision = 1;
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let council_id = stored.council_id.as_str().to_string();
            let temporary_mob_id = stored.temporary_mob_id.to_string();
            let created_at = stored.created_at.to_rfc3339();
            let updated_at = stored.updated_at.to_rfc3339();
            let record_json = encode_json(&stored)?;
            let inserted = tx
                .execute(
                    "INSERT OR IGNORE INTO mob_temporary_councils \
                     (council_id, temporary_mob_id, record_json, revision, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, 1, ?4, ?5)",
                    params![
                        council_id,
                        temporary_mob_id,
                        record_json,
                        created_at,
                        updated_at
                    ],
                )
                .map_err(se)?;
            if inserted == 0 {
                return Err(MobStoreError::CasConflict(format!(
                    "temporary council {council_id} already exists"
                )));
            }
            tx.commit().map_err(se)?;
            Ok(stored)
        })
        .await
    }

    async fn load(
        &self,
        council_id: &TemporaryCouncilId,
    ) -> Result<Option<TemporaryCouncilRecord>, MobStoreError> {
        let path = self.path.clone();
        let key = council_id.as_str().to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_connection(&path)?;
            let row: Option<(Vec<u8>, i64)> = conn
                .query_row(
                    "SELECT record_json, revision FROM mob_temporary_councils \
                     WHERE council_id = ?1",
                    params![key],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(se)?;
            row.map(|(bytes, revision)| decode_temporary_council_row(&bytes, revision))
                .transpose()
        })
        .await
    }

    async fn commit(
        &self,
        record: &TemporaryCouncilRecord,
    ) -> Result<TemporaryCouncilRecord, MobStoreError> {
        let path = self.path.clone();
        let expected_revision = record.revision;
        let Some(next_revision) = expected_revision.checked_add(1) else {
            return Err(MobStoreError::WriteFailed(format!(
                "temporary council {} revision counter is exhausted",
                record.council_id
            )));
        };
        let mut next = record.clone();
        next.revision = next_revision;
        next.updated_at = Utc::now();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_existing_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;
            let council_id = next.council_id.as_str().to_string();
            let current: Option<i64> = tx
                .query_row(
                    "SELECT revision FROM mob_temporary_councils WHERE council_id = ?1",
                    params![council_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(se)?;
            let current = current.ok_or_else(|| {
                MobStoreError::NotFound(format!("temporary council {council_id} not found"))
            })?;
            let current = u64::try_from(current).map_err(|_| {
                MobStoreError::Serialization("negative council revision".to_string())
            })?;
            if current != expected_revision {
                return Err(MobStoreError::CasConflict(format!(
                    "temporary council {council_id} revision conflict: expected {expected_revision}, actual {current}"
                )));
            }
            let updated_at = next.updated_at.to_rfc3339();
            let next_revision_column = i64::try_from(next.revision).map_err(|_| {
                MobStoreError::WriteFailed("council revision exceeds the column domain".to_string())
            })?;
            let expected_revision_column = i64::try_from(expected_revision).map_err(|_| {
                MobStoreError::WriteFailed(
                    "expected council revision exceeds the column domain".to_string(),
                )
            })?;
            let record_json = encode_json(&next)?;
            let updated_rows = tx
                .execute(
                    "UPDATE mob_temporary_councils \
                     SET record_json = ?1, revision = ?2, updated_at = ?3 \
                     WHERE council_id = ?4 AND revision = ?5",
                    params![
                        record_json,
                        next_revision_column,
                        updated_at,
                        council_id,
                        expected_revision_column
                    ],
                )
                .map_err(se)?;
            if updated_rows != 1 {
                return Err(MobStoreError::CasConflict(format!(
                    "temporary council {council_id} update matched {updated_rows} rows"
                )));
            }
            tx.commit().map_err(se)?;
            Ok(next)
        })
        .await
    }

    async fn list_all(&self) -> Result<Vec<TemporaryCouncilRecord>, MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_existing_connection(&path)?;
            let mut stmt = conn
                .prepare(
                    "SELECT record_json, revision FROM mob_temporary_councils \
                     ORDER BY created_at, council_id",
                )
                .map_err(se)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?))
                })
                .map_err(se)?;
            let mut records = Vec::new();
            for row in rows {
                let (bytes, revision) = row.map_err(se)?;
                records.push(decode_temporary_council_row(&bytes, revision)?);
            }
            Ok(records)
        })
        .await
    }
}

pub struct SqliteRealmProfileStore {
    path: PathBuf,
    /// Owns the database's observer while this handle lives, so an observer
    /// drain counts this public reader.
    /// None for a standalone realm profile database, which has no observer.
    owner: Option<Arc<SqliteMobEventBus>>,
}

impl SqliteRealmProfileStore {
    /// Open a standalone realm profile store at the given database path.
    ///
    /// Creates the parent directory and initializes the schema if needed.
    pub fn open(db_path: &std::path::Path) -> Result<Self, MobStoreError> {
        // Same opener as every operation on this store (which shares the
        // bundle opener): one connection policy, one schema domain.
        let conn = open_connection(db_path)?;
        drop(conn);
        Ok(Self {
            path: db_path.to_path_buf(),
            owner: None,
        })
    }
}

impl std::fmt::Debug for SqliteRealmProfileStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteRealmProfileStore")
            .field("path", &self.path)
            .finish()
    }
}

impl ObserverOwningStore for SqliteRealmProfileStore {
    fn observer_owner(&self) -> Option<Arc<SqliteMobEventBus>> {
        self.owner.clone()
    }
}

#[async_trait]
impl RealmProfileStore for SqliteRealmProfileStore {
    async fn create(
        &self,
        name: &str,
        profile: &Profile,
    ) -> Result<StoredRealmProfile, MobStoreError> {
        let path = self.path.clone();
        let name = name.to_string();
        let profile = profile.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;

            let exists: bool = tx
                .query_row(
                    "SELECT 1 FROM realm_profiles WHERE name = ?1",
                    params![name],
                    |_| Ok(true),
                )
                .optional()
                .map_err(se)?
                .unwrap_or(false);

            if exists {
                return Err(MobStoreError::CasConflict(format!(
                    "realm profile already exists: {name}"
                )));
            }

            let now = Utc::now();
            let now_str = now.to_rfc3339();
            let profile_json = encode_json(&profile)?;

            tx.execute(
                "INSERT INTO realm_profiles (name, profile_json, revision, created_at, updated_at) VALUES (?1, ?2, 1, ?3, ?4)",
                params![name, profile_json, now_str, now_str],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;

            Ok(StoredRealmProfile {
                name,
                profile,
                revision: 1,
                created_at: now,
                updated_at: now,
            })
        })
        .await
    }

    async fn get(&self, name: &str) -> Result<Option<StoredRealmProfile>, MobStoreError> {
        let path = self.path.clone();
        let name = name.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let row: Option<(Vec<u8>, i64, String, String)> = conn
                .query_row(
                    "SELECT profile_json, revision, created_at, updated_at FROM realm_profiles WHERE name = ?1",
                    params![name],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()
                .map_err(se)?;

            match row {
                Some((bytes, revision, created_at_str, updated_at_str)) => {
                    let profile: Profile = decode_json(&bytes)?;
                    let created_at = chrono::DateTime::parse_from_rfc3339(&created_at_str)
                        .map_err(|e| MobStoreError::Serialization(e.to_string()))?
                        .with_timezone(&Utc);
                    let updated_at = chrono::DateTime::parse_from_rfc3339(&updated_at_str)
                        .map_err(|e| MobStoreError::Serialization(e.to_string()))?
                        .with_timezone(&Utc);
                    Ok(Some(StoredRealmProfile {
                        name,
                        profile,
                        revision: revision as u64,
                        created_at,
                        updated_at,
                    }))
                }
                None => Ok(None),
            }
        })
        .await
    }

    async fn list(&self) -> Result<Vec<StoredRealmProfile>, MobStoreError> {
        let path = self.path.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let conn = open_connection(&path)?;
            let mut stmt = conn
                .prepare("SELECT name, profile_json, revision, created_at, updated_at FROM realm_profiles ORDER BY name")
                .map_err(se)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })
                .map_err(se)?;

            let mut result = Vec::new();
            for row in rows {
                let (name, bytes, revision, created_at_str, updated_at_str) = row.map_err(se)?;
                let profile: Profile = decode_json(&bytes)?;
                let created_at = chrono::DateTime::parse_from_rfc3339(&created_at_str)
                    .map_err(|e| MobStoreError::Serialization(e.to_string()))?
                    .with_timezone(&Utc);
                let updated_at = chrono::DateTime::parse_from_rfc3339(&updated_at_str)
                    .map_err(|e| MobStoreError::Serialization(e.to_string()))?
                    .with_timezone(&Utc);
                result.push(StoredRealmProfile {
                    name,
                    profile,
                    revision: revision as u64,
                    created_at,
                    updated_at,
                });
            }
            Ok(result)
        })
        .await
    }

    async fn update(
        &self,
        name: &str,
        profile: &Profile,
        expected_revision: u64,
    ) -> Result<StoredRealmProfile, MobStoreError> {
        let path = self.path.clone();
        let name = name.to_string();
        let profile = profile.clone();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;

            let row: Option<(i64, String)> = tx
                .query_row(
                    "SELECT revision, created_at FROM realm_profiles WHERE name = ?1",
                    params![name],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(se)?;

            let (current_revision, created_at_str) = row.ok_or_else(|| {
                MobStoreError::NotFound(format!("realm profile not found: {name}"))
            })?;

            if current_revision as u64 != expected_revision {
                return Err(MobStoreError::CasConflict(format!(
                    "realm profile '{name}' revision conflict: expected {expected_revision}, actual {current_revision}"
                )));
            }

            let next_revision = expected_revision + 1;
            let now = Utc::now();
            let now_str = now.to_rfc3339();
            let profile_json = encode_json(&profile)?;

            tx.execute(
                "UPDATE realm_profiles SET profile_json = ?1, revision = ?2, updated_at = ?3 WHERE name = ?4",
                params![profile_json, next_revision as i64, now_str, name],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;

            let created_at = chrono::DateTime::parse_from_rfc3339(&created_at_str)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?
                .with_timezone(&Utc);

            Ok(StoredRealmProfile {
                name,
                profile,
                revision: next_revision,
                created_at,
                updated_at: now,
            })
        })
        .await
    }

    async fn delete(
        &self,
        name: &str,
        expected_revision: u64,
    ) -> Result<StoredRealmProfile, MobStoreError> {
        let path = self.path.clone();
        let name = name.to_string();
        run_sqlite_task(self.observer_owner(), move || {
            let mut conn = open_connection(&path)?;
            let tx = begin_immediate(&mut conn)?;

            let row: Option<(Vec<u8>, i64, String, String)> = tx
                .query_row(
                    "SELECT profile_json, revision, created_at, updated_at FROM realm_profiles WHERE name = ?1",
                    params![name],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
                )
                .optional()
                .map_err(se)?;

            let (bytes, current_revision, created_at_str, updated_at_str) = row.ok_or_else(|| {
                MobStoreError::NotFound(format!("realm profile not found: {name}"))
            })?;

            if current_revision as u64 != expected_revision {
                return Err(MobStoreError::CasConflict(format!(
                    "realm profile '{name}' revision conflict: expected {expected_revision}, actual {current_revision}"
                )));
            }

            let profile: Profile = decode_json(&bytes)?;
            tx.execute(
                "DELETE FROM realm_profiles WHERE name = ?1",
                params![name],
            )
            .map_err(se)?;
            tx.commit().map_err(se)?;

            let created_at = chrono::DateTime::parse_from_rfc3339(&created_at_str)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?
                .with_timezone(&Utc);
            let updated_at = chrono::DateTime::parse_from_rfc3339(&updated_at_str)
                .map_err(|e| MobStoreError::Serialization(e.to_string()))?
                .with_timezone(&Utc);

            Ok(StoredRealmProfile {
                name,
                profile,
                revision: expected_revision,
                created_at,
                updated_at,
            })
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::definition::{BackendConfig, FlowSpec, WiringRules};
    use crate::event::{MemberRef, MobEventKind};
    use crate::ids::{AgentIdentity, Generation, ProfileName};
    use crate::profile::{Profile, ProfileBinding, ToolConfig};
    use crate::run::StepRunStatus;
    use crate::store::{
        ExternalBindingOverlayStatus, MobExternalDeliveryIdentity, MobExternalDeliveryTargetKind,
    };
    use futures::future::join_all;
    use indexmap::IndexMap;
    use meerkat_contracts::wire::{
        PortableDefinitionExtract, PortableProfile, PortableSystemPrompt,
    };
    use meerkat_core::ops::OperationId;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;

    #[derive(Debug)]
    struct TestIdentityClock {
        now_ms: AtomicU64,
    }

    impl TestIdentityClock {
        fn new(now_ms: u64) -> Self {
            Self {
                now_ms: AtomicU64::new(now_ms),
            }
        }

        fn set(&self, now_ms: u64) {
            self.now_ms.store(now_ms, Ordering::SeqCst);
        }
    }

    impl MobIdentityStoreClock for TestIdentityClock {
        fn now_ms(&self) -> Result<u64, MobStoreError> {
            Ok(self.now_ms.load(Ordering::SeqCst))
        }
    }

    #[tokio::test]
    async fn sqlite_identity_adoption_and_receipt_survive_reopen() {
        let (_dir, path) = temp_db_path();
        let mob_id = MobId::from("sqlite-adoption-mob");
        let identity = AgentIdentity::from("worker-1");
        let session_id = meerkat_core::SessionId::new();
        let (request, compiled) = crate::identity::identity_adoption_fixture(
            mob_id.clone(),
            identity.clone(),
            "sqlite-adopt-1",
            session_id.clone(),
        );

        {
            let stores = SqliteMobStores::open(&path).expect("open identity store");
            assert_eq!(
                stores
                    .identity_store()
                    .adopt_member_identity_declaration(&request, &compiled)
                    .await
                    .expect("initial sqlite adoption"),
                IdentityAdoptionOutcome::Adopted {
                    desired_revision: 1
                }
            );
        }

        {
            let stores = SqliteMobStores::open(&path).expect("reopen identity store");
            let store = stores.identity_store();
            assert_eq!(
                store
                    .adopt_member_identity_declaration(&request, &compiled)
                    .await
                    .expect("replay durable adoption receipt"),
                IdentityAdoptionOutcome::Adopted {
                    desired_revision: 1
                }
            );
            assert_eq!(
                store
                    .observe_identity_intent(&mob_id, &identity)
                    .await
                    .expect("observe durable adopted intent"),
                IdentityStoredObservation::Valid(compiled.clone())
            );

            let (second_request, second_compiled) = crate::identity::identity_adoption_fixture(
                mob_id,
                identity,
                "sqlite-adopt-2",
                session_id,
            );
            assert_eq!(
                store
                    .adopt_member_identity_declaration(&second_request, &second_compiled)
                    .await
                    .expect("expected-absent sqlite conflict"),
                IdentityAdoptionOutcome::PreconditionConflict { actual_revision: 1 }
            );
        }
    }

    fn sqlite_external_delivery_intent(key: &str, action: &str) -> MobExternalDeliveryIntent {
        MobExternalDeliveryIntent::new(
            MobId::from("mob"),
            MobExternalDeliveryIdentity::new(
                key,
                uuid::Uuid::from_u128(0xD311_0000_0000_0000_0000_0000_0000_0002).to_string(),
            )
            .expect("valid external delivery identity"),
            MobExternalDeliveryTargetKind::Flow,
            action.as_bytes(),
        )
        .expect("valid external delivery intent")
    }

    #[tokio::test]
    async fn sqlite_external_delivery_ledger_survives_reopen_and_rejects_action_conflict() {
        let (_dir, path) = temp_db_path();
        let intent = sqlite_external_delivery_intent("schedule:sqlite", "action-a");
        let terminal = MobExternalDeliveryTerminal::Completed;
        {
            let stores = SqliteMobStores::open(&path).unwrap();
            let events = stores.event_store();
            assert_eq!(
                events.begin_external_delivery(&intent).await.unwrap(),
                MobExternalDeliveryBeginOutcome::Begun
            );
            assert!(matches!(
                events
                    .schedule_external_delivery_repair(&intent)
                    .await
                    .unwrap(),
                MobExternalDeliveryRepairOutcome::Scheduled(MobExternalDeliveryRepairState {
                    attempt: 1,
                    ..
                })
            ));
        }

        {
            let stores = SqliteMobStores::open(&path).unwrap();
            let events = stores.event_store();
            assert!(matches!(
                events.begin_external_delivery(&intent).await.unwrap(),
                MobExternalDeliveryBeginOutcome::ExistingBegun {
                    repair: MobExternalDeliveryRepairState { attempt: 1, .. }
                }
            ));
            assert_eq!(
                events
                    .complete_external_delivery(&intent, &terminal)
                    .await
                    .unwrap(),
                MobExternalDeliveryCompleteOutcome::Completed
            );
        }

        let stores = SqliteMobStores::open(&path).unwrap();
        let events = stores.event_store();
        assert_eq!(
            events.begin_external_delivery(&intent).await.unwrap(),
            MobExternalDeliveryBeginOutcome::ExistingTerminal(terminal)
        );
        let conflict = sqlite_external_delivery_intent("schedule:sqlite", "action-b");
        assert!(matches!(
            events.begin_external_delivery(&conflict).await,
            Err(MobStoreError::ExternalDeliveryConflict { .. })
        ));
    }

    #[tokio::test]
    async fn sqlite_external_delivery_realization_and_owner_resolution_survive_reopen() {
        let (_dir, path) = temp_db_path();
        let intent = sqlite_external_delivery_intent("schedule:sqlite-realizing", "flow-a");
        let realization =
            MobExternalDeliveryRealizationCommit::new(intent.clone(), crate::RunId::new()).unwrap();
        {
            let stores = SqliteMobStores::open(&path).unwrap();
            let events = stores.event_store();
            events.begin_external_delivery(&intent).await.unwrap();
            assert_eq!(
                events
                    .claim_external_delivery_realization(&realization)
                    .await
                    .unwrap(),
                MobExternalDeliveryClaimOutcome::Claimed
            );
        }

        let terminal = MobExternalDeliveryTerminal::failed(&crate::MobError::Internal(
            "owner fenced stale realizer".to_string(),
        ));
        let commit = MobExternalDeliveryFencedResolutionCommit::new(
            intent.clone(),
            realization.run_id().clone(),
            terminal.clone(),
        )
        .unwrap();
        {
            let stores = SqliteMobStores::open(&path).unwrap();
            let events = stores.event_store();
            assert!(matches!(
                events.begin_external_delivery(&intent).await.unwrap(),
                MobExternalDeliveryBeginOutcome::ExistingRealizing { .. }
            ));
            assert!(matches!(
                events
                    .abandon_external_delivery(&intent, &terminal)
                    .await
                    .unwrap(),
                MobExternalDeliveryAbandonOutcome::ExistingRealizing { .. }
            ));
            assert_eq!(
                events
                    .resolve_external_delivery_after_realizer_fenced(&commit)
                    .await
                    .unwrap(),
                MobExternalDeliveryAbandonOutcome::Abandoned
            );
        }

        let stores = SqliteMobStores::open(&path).unwrap();
        assert_eq!(
            stores
                .event_store()
                .begin_external_delivery(&intent)
                .await
                .unwrap(),
            MobExternalDeliveryBeginOutcome::ExistingTerminal(terminal)
        );
    }

    fn default_bridge_protocol_version()
    -> meerkat_contracts::wire::supervisor_bridge::BridgeProtocolVersion {
        meerkat_contracts::wire::supervisor_bridge::supervisor_bridge_default_protocol_version()
    }

    fn temp_db_path() -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mob.db");
        (dir, path)
    }

    #[test]
    fn released_v3_migrates_directly_to_canonical_current_schema() {
        let (_dir, path) = temp_db_path();
        {
            let mut conn = Connection::open(&path).unwrap();
            let tx = conn.transaction().unwrap();
            build_released_0_8_10_mob_schema(&tx).unwrap();
            tx.execute_batch(
                "CREATE TABLE meerkat_schema (
                     domain TEXT PRIMARY KEY,
                     version INTEGER NOT NULL
                 );
                 INSERT INTO meerkat_schema VALUES ('mob', 3);
                 INSERT INTO mob_identity_operation_receipts (
                     mob_id, subject_kind, subject_id, slot_kind,
                     slot_key_version, slot_digest, subject_json, slot_json,
                     subject_identity, effect_kind, receipt_json,
                     subject_scope_id
                 ) VALUES (
                     'mob', 'identity', 'member-a', 'ensure', 1, 'digest',
                     X'7b7d', X'7b7d', 'member-a', 'completed', X'7b7d',
                     'obsolete-scope'
                 );
                 INSERT INTO mob_identity_operation_receipts (
                     mob_id, subject_kind, subject_id, slot_kind,
                     slot_key_version, slot_digest, subject_json, slot_json,
                     subject_identity, effect_kind, receipt_json,
                     subject_scope_id
                 ) VALUES (
                     'mob', 'declaration_scope', 'obsolete-scope',
                     'apply_declaration_manifest', 1, 'obsolete-digest',
                     X'7b7d', X'7b7d', NULL, 'apply_declaration_manifest',
                     X'7b7d', 'obsolete-scope'
                 );",
            )
            .unwrap();
            tx.commit().unwrap();
        }

        drop(SqliteMobStores::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT version FROM meerkat_schema WHERE domain = 'mob'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            12
        );
        for retired in [
            "mob_identity_declaration_scopes",
            "mob_identity_receipts_scope",
            "mob_identity_intents_scope",
        ] {
            assert_eq!(
                conn.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = ?1",
                    [retired],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
                0,
                "{retired} must not survive the released-v3 migration"
            );
        }
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table' AND name = 'mob_external_deliveries'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            1
        );
        assert!(
            !conn
                .prepare("PRAGMA table_info(mob_identity_operation_receipts)")
                .unwrap()
                .query_map([], |row| row.get::<_, String>(1))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
                .iter()
                .any(|column| column == "subject_scope_id")
        );
        assert_eq!(
            conn.query_row(
                "SELECT subject_identity, receipt_json
                 FROM mob_identity_operation_receipts
                 WHERE mob_id = 'mob'",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )
            .unwrap(),
            ("member-a".to_string(), b"{}".to_vec())
        );
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*)
                 FROM mob_identity_operation_receipts
                 WHERE subject_kind = 'declaration_scope'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            0,
            "retired declaration-facade receipts must not become undecodable poison rows"
        );
    }

    #[test]
    fn released_v4_migrates_to_canonical_current_schema() {
        let (_dir, path) = temp_db_path();
        {
            let mut conn = Connection::open(&path).unwrap();
            let tx = conn.transaction().unwrap();
            build_released_0_8_25_mob_schema(&tx).unwrap();
            tx.execute_batch(
                "CREATE TABLE meerkat_schema (
                     domain TEXT PRIMARY KEY,
                     version INTEGER NOT NULL
                 );
                 INSERT INTO meerkat_schema VALUES ('mob', 4);",
            )
            .unwrap();
            tx.commit().unwrap();
        }

        drop(SqliteMobStores::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT version FROM meerkat_schema WHERE domain = 'mob'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
            12
        );
        for table in [
            "mob_identity_intent_mutation_receipts",
            "mob_identity_convergence_resolution_receipts",
            "mob_identity_adoption_receipts",
        ] {
            assert_eq!(
                conn.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
                1,
                "{table} must exist after the released-v4 migration"
            );
        }
    }

    /// Build a database that is byte-shaped like the given frozen predecessor
    /// and stamp its ledger row, so opening it exercises the real predecessor
    /// verifier rather than a hand-rolled approximation of it.
    fn seed_released_predecessor(
        path: &std::path::Path,
        version: i64,
        build: fn(&Transaction<'_>) -> Result<(), rusqlite::Error>,
    ) {
        let mut conn = Connection::open(path).unwrap();
        let tx = conn.transaction().unwrap();
        build(&tx).unwrap();
        tx.execute_batch(
            "CREATE TABLE meerkat_schema (
                 domain TEXT PRIMARY KEY,
                 version INTEGER NOT NULL
             );",
        )
        .unwrap();
        tx.execute(
            "INSERT INTO meerkat_schema VALUES ('mob', ?1)",
            params![version],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    fn ledger_version(path: &std::path::Path) -> i64 {
        Connection::open(path)
            .unwrap()
            .query_row(
                "SELECT version FROM meerkat_schema WHERE domain = 'mob'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    }

    fn table_exists(path: &std::path::Path, table: &str) -> bool {
        Connection::open(path)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                [table],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
            == 1
    }

    #[test]
    fn released_v7_migrates_to_canonical_current_schema() {
        // v7 is a frozen predecessor: its verifier must accept a v7-shaped file
        // and the remaining migrations must carry it to the ledger head.
        let (_dir, path) = temp_db_path();
        seed_released_predecessor(&path, 7, build_released_0_8_30_mob_schema);

        drop(SqliteMobStores::open(&path).unwrap());

        assert_eq!(ledger_version(&path), 12);
        for table in [
            "mob_forked_participants",
            "mob_forked_participant_member_associations",
            "mob_temporary_councils",
        ] {
            assert!(
                table_exists(&path, table),
                "{table} must exist after upgrading a released-v7 file"
            );
        }
        assert_eq!(
            Connection::open(&path)
                .unwrap()
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = \
                     'mob_forked_participants_fork_session'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            1,
            "the fork-session index must exist after upgrading a released-v7 file"
        );
    }

    #[test]
    fn released_v8_migrates_to_canonical_current_schema() {
        // v8 became a frozen predecessor when migration 9 landed. This proves
        // the v8 verifier matches what migration 8 actually produces, which is
        // the only thing that keeps 9 legal as ledger head without a v9
        // verifier of its own.
        let (_dir, path) = temp_db_path();
        seed_released_predecessor(&path, 8, build_released_0_8_31_mob_schema);

        drop(SqliteMobStores::open(&path).unwrap());

        assert_eq!(ledger_version(&path), 12);
        assert!(
            table_exists(&path, "mob_forked_participant_member_associations"),
            "migration 9 must run when a released-v8 file is opened"
        );
    }

    #[test]
    fn released_v9_migrates_to_canonical_current_schema() {
        // v9 became a frozen predecessor when migration 10 landed. This proves
        // the v9 verifier matches what migration 9 actually produces, which is
        // the only thing that keeps 10 legal as ledger head without a v10
        // verifier of its own.
        let (_dir, path) = temp_db_path();
        seed_released_predecessor(&path, 9, build_released_0_8_32_mob_schema);

        drop(SqliteMobStores::open(&path).unwrap());

        assert_eq!(ledger_version(&path), 12);
        assert!(
            table_exists(&path, "mob_temporary_councils"),
            "migration 10 must run when a released-v9 file is opened"
        );
    }

    #[test]
    fn released_v10_migrates_to_canonical_current_schema() {
        // v10 (the 0.9.2 head) became a frozen predecessor when migration 11
        // landed. This proves the v10 verifier matches what migration 10
        // actually produces, which is the only thing that keeps 11 legal as
        // ledger head without a v11 verifier of its own.
        let (_dir, path) = temp_db_path();
        seed_released_predecessor(&path, 10, build_released_0_9_2_mob_schema);

        drop(SqliteMobStores::open(&path).unwrap());

        assert_eq!(ledger_version(&path), 12);
        assert!(
            table_exists(&path, "mob_runtime_callback_claim_verifiers"),
            "migration 11 must run when a released-v10 file is opened"
        );
    }

    /// The member binding history reader reads a released 0.9.2 store, a
    /// predecessor that opening the store would migrate, as it is: it
    /// neither migrates nor otherwise writes the file.
    #[tokio::test]
    async fn the_member_binding_reader_reads_a_released_v10_store_without_migrating_it() {
        let (_dir, path) = temp_db_path();
        seed_released_predecessor(&path, 10, build_released_0_9_2_mob_schema);
        let before = std::fs::read(&path).unwrap();

        let read = read_member_binding_store_at(path.clone())
            .await
            .expect("read a released v10 store");

        assert!(read.events.is_empty());
        assert!(read.intent_rows.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(ledger_version(&path), 10);
        assert!(!table_exists(&path, "mob_runtime_callback_claim_verifiers"));
    }

    /// An identity intent row this build cannot read (malformed bytes, or a
    /// record from another schema version) reads as unreadable: neither as
    /// a host-adopted identity nor as a command-driven one.
    #[tokio::test]
    async fn the_member_binding_reader_reads_unreadable_intent_rows_as_unreadable() {
        let (_dir, path) = temp_db_path();
        drop(SqliteMobStores::open(&path).unwrap());
        {
            let conn = Connection::open(&path).unwrap();
            for (identity, record) in [
                ("malformed", b"not a json record".to_vec()),
                ("future", br#"{"schema_version": 9999}"#.to_vec()),
            ] {
                conn.execute(
                    "INSERT INTO mob_identity_intents (mob_id, agent_identity, record_json)
                     VALUES (?1, ?2, ?3)",
                    params!["history-mob", identity, record],
                )
                .unwrap();
            }
        }

        let read = read_member_binding_store_at(path.clone())
            .await
            .expect("read the store");

        let unreadable = crate::runtime::MemberIdentityManagement::IntentUnreadable;
        assert_eq!(
            read.intent_rows.get(&MobId::from("history-mob")),
            Some(&BTreeMap::from([
                (AgentIdentity::from("future"), unreadable),
                (AgentIdentity::from("malformed"), unreadable),
            ]))
        );
    }

    /// No store method rewrites a creation record: the create's transaction
    /// and the legacy assignment insert it, the destroy's event clear sets
    /// its `finalized_at_ms` and nothing else, and a create in a kept store
    /// deletes only a finalized one. Every SQL statement that names the table
    /// is one of those (plus its reads and its schema), and the in-memory
    /// stores write it only through the shared helpers.
    #[test]
    fn no_store_method_rewrites_a_creation_record() {
        // The code before each file's `mod tests`, which this test is in.
        fn shipped(source: &str) -> &str {
            source
                .split("\nmod tests {")
                .next()
                .expect("the source has code before its tests")
        }
        let sqlite = shipped(include_str!("sqlite.rs"));
        let mut writes = Vec::new();
        for (at, _) in sqlite.match_indices("mob_runtime_incarnations") {
            // A Rust identifier that contains the name (the migration
            // function) is not SQL.
            if sqlite[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue;
            }
            let start = sqlite[..at].rfind('"').map_or(0, |quote| quote + 1);
            let end = sqlite[at..]
                .find('"')
                .map_or(sqlite.len(), |quote| at + quote);
            let literal = &sqlite[start..end];
            let statement = literal
                .split(';')
                .find(|statement| statement.contains("mob_runtime_incarnations"))
                .expect("the literal names the table");
            let statement = statement.split_whitespace().collect::<Vec<_>>().join(" ");
            let read_or_schema = statement == "mob_runtime_incarnations"
                || statement.starts_with("CREATE TABLE")
                || statement.starts_with("SELECT ");
            if !read_or_schema {
                writes.push(statement);
            }
        }
        writes.sort();
        assert_eq!(
            writes,
            [
                "DELETE FROM mob_runtime_incarnations WHERE finalized_at_ms IS NOT NULL",
                "INSERT INTO mob_runtime_incarnations (mob_id, incarnation, origin, provenance, \
                 finalized_at_ms) VALUES (?1, ?2, ?3, ?4, NULL)",
                "UPDATE mob_runtime_incarnations SET finalized_at_ms = ?1 WHERE \
                 finalized_at_ms IS NULL",
            ],
            "the only SQL writes of a creation record"
        );

        let in_memory = shipped(include_str!("in_memory.rs"));
        assert_eq!(
            in_memory.matches("&mut aggregate.creation").count(),
            3,
            "the in-memory store hands its record to the three shared writers only"
        );
        let helpers = shipped(include_str!("mod.rs"));
        assert_eq!(helpers.matches("*creation = Some(").count(), 2);
        assert_eq!(helpers.matches(".finalized_at_ms = Some(").count(), 1);
    }

    #[test]
    fn released_v11_migrates_to_canonical_current_schema() {
        // v11 (the 0.9.3 head) became a frozen predecessor when migration 12
        // landed. This proves the v11 verifier matches what migration 11
        // actually produces, which is the only thing that keeps 12 legal as
        // ledger head without a v12 verifier of its own.
        let (_dir, path) = temp_db_path();
        seed_released_predecessor(&path, 11, build_released_0_9_3_mob_schema);

        drop(SqliteMobStores::open(&path).unwrap());

        assert_eq!(ledger_version(&path), 12);
        assert!(
            table_exists(&path, "mob_runtime_incarnations"),
            "migration 12 must run when a released-v11 file is opened"
        );
    }

    /// A binary whose mob domain ends at v10 (0.9.2) refuses a store this
    /// one migrated, with the ledger's typed future-schema error and without
    /// touching the file: downgrading after the migration is not supported,
    /// and is never a misread.
    #[test]
    fn a_v10_binary_refuses_a_current_store_typed_and_unmutated() {
        const RELEASED_0_9_2_MOB_DOMAIN: meerkat_sqlite::SchemaDomain =
            meerkat_sqlite::SchemaDomain {
                migrations: MOB_DOMAIN.migrations.split_at(10).0,
                allowed_existing_versions: &[3, 4, 7, 8, 9, 10],
                released_predecessors: MOB_DOMAIN.released_predecessors.split_at(5).0,
                ..MOB_DOMAIN
            };
        let (_dir, path) = temp_db_path();
        drop(SqliteMobStores::open(&path).unwrap());
        assert_eq!(ledger_version(&path), 12);

        let mut conn = Connection::open(&path).unwrap();
        let err = meerkat_sqlite::apply_domain_migrations(&mut conn, &RELEASED_0_9_2_MOB_DOMAIN)
            .expect_err("a v10 binary must refuse a v12 store");
        assert!(
            matches!(
                err,
                meerkat_sqlite::SqliteStoreError::SchemaFromTheFuture { .. }
            ),
            "{err}"
        );
        assert_eq!(ledger_version(&path), 12);
        assert!(table_exists(&path, "mob_runtime_callback_claim_verifiers"));
    }

    /// The mob creation records take ledger head 12, and a binary whose mob
    /// domain ends at v11 (0.9.3) refuses a store at it, typed and without
    /// touching the file: after a 0.9.4 binary opened a store, 0.9.3 cannot.
    #[test]
    fn a_v11_binary_refuses_a_v12_store_typed_and_unmutated() {
        const RELEASED_0_9_3_MOB_DOMAIN: meerkat_sqlite::SchemaDomain =
            meerkat_sqlite::SchemaDomain {
                migrations: MOB_DOMAIN.migrations.split_at(11).0,
                allowed_existing_versions: &[3, 4, 7, 8, 9, 10, 11],
                released_predecessors: MOB_DOMAIN.released_predecessors.split_at(6).0,
                ..MOB_DOMAIN
            };
        assert!(
            !RELEASED_0_9_3_MOB_DOMAIN
                .allowed_existing_versions
                .contains(&12)
        );
        let (_dir, path) = temp_db_path();
        drop(SqliteMobStores::open(&path).unwrap());
        assert_eq!(ledger_version(&path), 12);
        assert!(table_exists(&path, "mob_runtime_incarnations"));

        let mut conn = Connection::open(&path).unwrap();
        let err = meerkat_sqlite::apply_domain_migrations(&mut conn, &RELEASED_0_9_3_MOB_DOMAIN)
            .expect_err("a v11 binary must refuse a v12 store");
        assert!(
            matches!(
                err,
                meerkat_sqlite::SqliteStoreError::SchemaFromTheFuture { .. }
            ),
            "{err}"
        );
        assert_eq!(ledger_version(&path), 12);
        assert!(table_exists(&path, "mob_runtime_incarnations"));
    }

    #[test]
    fn ledger_head_needs_no_frozen_verifier_of_its_own() {
        // Reconciliation guard: a frozen verifier is required for every allowed
        // version strictly below the head, and is *rejected* for the head
        // itself. Adding a v9 verifier while 9 is head, or dropping 9 from the
        // allowed set, would both make this domain invalid.
        let head = MOB_DOMAIN
            .migrations
            .iter()
            .map(|migration| migration.version)
            .max()
            .expect("mob domain has migrations");
        assert!(
            MOB_DOMAIN.allowed_existing_versions.contains(&head),
            "the head version must stay in allowed_existing_versions"
        );
        assert!(
            MOB_DOMAIN
                .released_predecessors
                .iter()
                .all(|predecessor| predecessor.version < head),
            "no frozen verifier may name the head version"
        );
        for &version in MOB_DOMAIN
            .allowed_existing_versions
            .iter()
            .filter(|&&version| version < head)
        {
            assert_eq!(
                MOB_DOMAIN
                    .released_predecessors
                    .iter()
                    .filter(|predecessor| predecessor.version == version)
                    .count(),
                1,
                "allowed predecessor {version} needs exactly one frozen verifier"
            );
        }
        // The version the head just displaced must stay openable, otherwise a
        // new migration silently strands every file written by the previous
        // head instead of freezing it.
        assert!(
            MOB_DOMAIN.allowed_existing_versions.contains(&(head - 1)),
            "version {} was displaced by head {head} and must remain openable \
             with a frozen verifier",
            head - 1
        );
    }

    /// Executable falsification of the recurring "the head needs a frozen
    /// verifier" claim: both proposed reconciliations are rejected by the
    /// ledger itself.
    /// Validation runs inside `apply_domain_migrations`, so this drives the
    /// real gate rather than restating its source.
    #[test]
    fn ledger_rejects_both_a_head_verifier_and_a_missing_head_floor() {
        const WITH_HEAD_VERIFIER: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
            released_predecessors: &[
                meerkat_sqlite::SchemaPredecessor {
                    version: 3,
                    verify: verify_released_0_8_10_mob_schema,
                },
                meerkat_sqlite::SchemaPredecessor {
                    version: 4,
                    verify: verify_released_0_8_25_mob_schema,
                },
                meerkat_sqlite::SchemaPredecessor {
                    version: 7,
                    verify: verify_released_0_8_30_mob_schema,
                },
                meerkat_sqlite::SchemaPredecessor {
                    version: 8,
                    verify: verify_released_0_8_31_mob_schema,
                },
                meerkat_sqlite::SchemaPredecessor {
                    version: 9,
                    verify: verify_released_0_8_32_mob_schema,
                },
                meerkat_sqlite::SchemaPredecessor {
                    version: 10,
                    verify: verify_released_0_9_2_mob_schema,
                },
                meerkat_sqlite::SchemaPredecessor {
                    version: 11,
                    verify: verify_released_0_9_3_mob_schema,
                },
                // The requested "exact frozen predecessor verifier" for the
                // head version itself.
                meerkat_sqlite::SchemaPredecessor {
                    version: 12,
                    verify: verify_released_0_9_3_mob_schema,
                },
            ],
            ..MOB_DOMAIN
        };
        const WITHOUT_HEAD_FLOOR: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
            allowed_existing_versions: &[3, 4, 7, 8, 9, 10, 11],
            ..MOB_DOMAIN
        };

        let (_dir, path) = temp_db_path();
        let mut conn = Connection::open(&path).unwrap();

        let err = meerkat_sqlite::apply_domain_migrations(&mut conn, &WITH_HEAD_VERIFIER)
            .expect_err("a verifier naming the head version must be refused");
        assert!(
            err.to_string().contains("is not an allowed predecessor"),
            "unexpected error for a head verifier: {err}"
        );

        let err = meerkat_sqlite::apply_domain_migrations(&mut conn, &WITHOUT_HEAD_FLOOR)
            .expect_err("dropping the head from the allowed set must be refused");
        assert!(
            err.to_string()
                .contains("must explicitly include current version"),
            "unexpected error for a missing head floor: {err}"
        );

        // The shipped domain, by contrast, validates and applies cleanly.
        meerkat_sqlite::apply_domain_migrations(&mut conn, &MOB_DOMAIN)
            .expect("the shipped mob domain must validate as-is");
    }

    fn operator_request(
        identity: &str,
        generation: u64,
        sequence: usize,
    ) -> MobMemberOperatorRequestRecord {
        MobMemberOperatorRequestRecord::pending(
            MobMemberOperatorRequestKey::new(
                identity,
                generation,
                1,
                "host-a",
                1,
                "member-session-a",
                format!("request-{sequence}"),
            ),
            "0".repeat(64),
        )
    }

    fn seed_operator_requests(
        path: &Path,
        mob_id: &MobId,
        records: &[MobMemberOperatorRequestRecord],
    ) {
        let mut conn = open_connection(path).expect("open quota seed connection");
        let tx = begin_immediate(&mut conn).expect("begin quota seed transaction");
        {
            let mut insert = tx
                .prepare(
                    "INSERT INTO mob_runtime_member_operator_requests
                     (mob_id, agent_identity, generation, fence_token, host_id, binding_generation, member_session_id, request_id, record_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )
                .expect("prepare quota seed insert");
            for record in records {
                record.validate_pending().expect("valid quota seed row");
                insert
                    .execute(params![
                        mob_id.as_str(),
                        &record.agent_identity,
                        u64_to_sql_key(record.generation),
                        u64_to_sql_key(record.fence_token),
                        &record.host_id,
                        u64_to_sql_key(record.host_binding_generation),
                        &record.member_session_id,
                        &record.request_id,
                        encode_json(record).expect("encode quota seed row"),
                    ])
                    .expect("insert quota seed row");
            }
        }
        tx.commit().expect("commit quota seed transaction");
    }

    fn operator_request_count(path: &Path, mob_id: &MobId) -> usize {
        let conn = open_connection(path).expect("open quota count connection");
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM mob_runtime_member_operator_requests WHERE mob_id = ?1",
                params![mob_id.as_str()],
                |row| row.get(0),
            )
            .expect("count operator request rows");
        usize::try_from(count).expect("non-negative operator request count")
    }

    fn sample_definition() -> MobDefinition {
        let mut profiles = std::collections::BTreeMap::new();
        profiles.insert(
            ProfileName::from("worker"),
            ProfileBinding::Inline(Box::new(Profile {
                model_fallback: None,
                model: "model".to_string(),
                provider: None,
                self_hosted_server_id: None,
                auth_binding: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: Vec::new(),
                tools: ToolConfig::default(),
                peer_description: "worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: crate::MobRuntimeMode::AutonomousHost,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        let mut definition = MobDefinition::explicit("mob");
        definition.profiles = profiles;
        definition.flows = {
            let mut flows = std::collections::BTreeMap::new();
            flows.insert(
                FlowId::from("flow-a"),
                FlowSpec::new(None, IndexMap::new(), None),
            );
            flows
        };
        definition
    }

    fn sample_run(status: MobRunStatus) -> MobRun {
        MobRun::authority_backed_for_steps(
            RunId::new(),
            MobId::from("mob"),
            FlowId::from("flow-a"),
            [crate::ids::StepId::from("step-1")],
            status,
            serde_json::json!({"a":1}),
        )
        .expect("authority-backed sample run")
    }

    #[tokio::test]
    async fn sqlite_identity_live_handle_never_recreates_a_deleted_database() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let store = stores.identity_store();
        drop(stores);
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(
            store
                .observe_identity_intent(
                    &MobId::from("deleted-db"),
                    &AgentIdentity::from("member-a"),
                )
                .await,
            Err(MobStoreError::ReadFailed(_))
        ));
        assert!(
            !path.exists(),
            "identity read must not recreate the database"
        );
    }

    #[tokio::test]
    async fn sqlite_identity_future_schema_is_unsupported_before_typed_decode() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let mob_id = MobId::from("sqlite-identity-future-schema");
        let bytes = br#"{"schema_version":2,"future_shape":true}"#.to_vec();
        {
            let conn = open_connection(&stores.path).unwrap();
            conn.execute(
                "INSERT INTO mob_identity_intents
                     (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json)
                 VALUES (?1, ?2, NULL, NULL, NULL, ?3)",
                params![mob_id.as_str(), "future-member", bytes],
            )
            .unwrap();
        }
        match stores
            .identity_store()
            .observe_identity_intent(&mob_id, &AgentIdentity::from("future-member"))
            .await
            .unwrap()
        {
            IdentityStoredObservation::Unsupported {
                evidence_digest, ..
            } => assert_eq!(
                evidence_digest,
                identity_raw_evidence_digest(br#"{"schema_version":2,"future_shape":true}"#)
            ),
            other => panic!("expected unsupported future schema, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn sqlite_identity_intent_scan_is_keyset_paged_and_strictly_bounded() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let mob_id = MobId::from("sqlite-identity-page");
        {
            let conn = open_connection(&stores.path).unwrap();
            for identity in ["member-c", "member-a", "member-e", "member-b", "member-d"] {
                conn.execute(
                    "INSERT INTO mob_identity_intents
                         (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json)
                     VALUES (?1, ?2, NULL, NULL, NULL, ?3)",
                    params![
                        mob_id.as_str(),
                        identity,
                        br#"{"schema_version":1,"future_shape":true}"#.as_slice()
                    ],
                )
                .unwrap();
            }
        }

        let store = stores.identity_store();
        let first = store
            .scan_identity_intents_page(&mob_id, None, 2)
            .await
            .unwrap();
        assert_eq!(
            first
                .observations
                .keys()
                .map(AgentIdentity::as_str)
                .collect::<Vec<_>>(),
            ["member-a", "member-b"]
        );
        let second = store
            .scan_identity_intents_page(&mob_id, first.next.as_ref(), 2)
            .await
            .unwrap();
        assert_eq!(
            second
                .observations
                .keys()
                .map(AgentIdentity::as_str)
                .collect::<Vec<_>>(),
            ["member-c", "member-d"]
        );
        let third = store
            .scan_identity_intents_page(&mob_id, second.next.as_ref(), 2)
            .await
            .unwrap();
        assert_eq!(
            third
                .observations
                .keys()
                .map(AgentIdentity::as_str)
                .collect::<Vec<_>>(),
            ["member-e"]
        );
        assert!(third.next.is_none());
    }

    #[tokio::test]
    async fn sqlite_identity_intent_scan_advances_past_malformed_physical_keys() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let mob_id = MobId::from("sqlite-identity-malformed-key-page");
        {
            let conn = open_connection(&stores.path).unwrap();
            for identity in [
                rusqlite::types::Value::Blob(b"member-blob".to_vec()),
                rusqlite::types::Value::Text("member-text".to_string()),
            ] {
                conn.execute(
                    "INSERT INTO mob_identity_intents
                         (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json)
                     VALUES (?1, ?2, NULL, NULL, NULL, ?3)",
                    params![
                        mob_id.as_str(),
                        identity,
                        br#"{"schema_version":1,"future_shape":true}"#.as_slice()
                    ],
                )
                .unwrap();
            }
        }

        let store = stores.identity_store();
        let malformed = store
            .scan_identity_intents_page(&mob_id, None, 1)
            .await
            .unwrap();
        assert_eq!(malformed.observations.len(), 1);
        assert!(
            malformed
                .observations
                .keys()
                .next()
                .is_some_and(|identity| identity
                    .as_str()
                    .starts_with("malformed-physical-identity:blob:"))
        );
        let valid = store
            .scan_identity_intents_page(&mob_id, malformed.next.as_ref(), 1)
            .await
            .unwrap();
        assert_eq!(
            valid.observations.keys().next().map(AgentIdentity::as_str),
            Some("member-text")
        );
        assert!(valid.next.is_none());
    }

    /// The bytes, length and modification time of the file at `path`: what a
    /// read-only reader leaves as it found them. SQLite's own `-wal`/`-shm`
    /// sidecars are other files, which a read-only open of a WAL database may
    /// touch.
    fn file_facts(path: &Path) -> (Vec<u8>, u64, std::time::SystemTime) {
        let metadata = std::fs::metadata(path).unwrap();
        (
            std::fs::read(path).unwrap(),
            metadata.len(),
            metadata.modified().unwrap(),
        )
    }

    fn record_rows(
        created_rows: usize,
        archived: usize,
        tombstones: usize,
        unreadable: usize,
    ) -> crate::runtime::IdentityRecordRows {
        crate::runtime::IdentityRecordRows {
            created_rows,
            archived,
            tombstones,
            unreadable,
            label_restamps_owed: 0,
        }
    }

    #[tokio::test]
    async fn the_identity_row_reader_counts_the_rows_that_hold_a_tool_choice() {
        use IdentityToolChoiceTestRow as Row;
        let (_dir, path) = temp_db_path();
        seed_identity_tool_choice_rows_for_test(
            &path,
            &[
                Row::NoChoice,
                Row::Choice,
                Row::IndividualChoice,
                Row::ArchivedChoice,
                Row::Tombstone,
                Row::Unreadable,
            ],
        )
        .unwrap();
        let before = file_facts(&path);
        let by_mob = crate::MobStorage::read_identity_store_row_census(&path)
            .await
            .unwrap();
        let mob = MobId::from(IDENTITY_TOOL_CHOICE_TEST_MOB);
        assert_eq!(by_mob.len(), 1);
        let census = by_mob[&mob];
        assert_eq!(census.rows, record_rows(6, 1, 1, 1));
        assert_eq!(census.tool_choices, 3);
        assert_eq!(
            crate::MobStorage::read_identity_record_rows(&path)
                .await
                .unwrap()[&mob],
            census.rows
        );
        assert_eq!(file_facts(&path), before);
    }

    /// Row: the identity census's sample, counted with no running mob. The
    /// path reader counts each mob's rows of schema version 2 and later in
    /// one read snapshot: 9 rows of the first mob (1 archived, 2 tombstones,
    /// 4 unreadable: a later schema version, a row stored as text, a broken
    /// seal and a row under another identity's key), 1 of the second, so 10,
    /// 1, 2 and 4 in all; the host-adopted row and the row that is not JSON
    /// are not counted. The store's own created identity scan, which a
    /// running mob's census reads, counts the same, and the reader writes
    /// nothing.
    ///
    /// RED on the old tree: no reader counts the rows without a running mob.
    #[tokio::test]
    async fn the_identity_row_reader_counts_the_census_sample_per_mob_and_writes_nothing() {
        let (_dir, path) = temp_db_path();
        seed_identity_census_rows_for_test(&path).unwrap();
        let before = file_facts(&path);

        let counted = crate::MobStorage::read_identity_record_rows(&path)
            .await
            .unwrap();

        assert_eq!(
            file_facts(&path),
            before,
            "the reader leaves the store as it found it"
        );
        assert_eq!(
            counted,
            BTreeMap::from([
                (
                    MobId::from(IDENTITY_CENSUS_TEST_MOB),
                    record_rows(9, 1, 2, 4)
                ),
                (
                    MobId::from(IDENTITY_CENSUS_TEST_OTHER_MOB),
                    record_rows(1, 0, 0, 0)
                ),
            ])
        );
        assert_eq!(
            counted
                .values()
                .copied()
                .sum::<crate::runtime::IdentityRecordRows>(),
            record_rows(10, 1, 2, 4)
        );
        let store = SqliteMobStores::open(&path).unwrap().identity_store();
        for (mob_id, expected) in &counted {
            let scanned = crate::runtime::IdentityRecordRows::scan(&store, mob_id, |_, _| {})
                .await
                .unwrap();
            assert_eq!(&scanned, expected, "the store's scan of {mob_id}");
        }
    }

    /// Row: the path reader refuses a missing store and creates none, and
    /// refuses a file that is not a mob store this build reads (not SQLite,
    /// no mob schema, a mob schema from a newer build) and leaves it as it
    /// was, each typed; a mob store with no row of schema version 2 or later
    /// answers an empty map.
    #[tokio::test]
    async fn the_identity_row_reader_refuses_missing_and_foreign_stores_and_answers_empty() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.db");
        let refused = crate::MobStorage::read_identity_record_rows(&missing).await;
        assert!(
            matches!(
                &refused,
                Err(crate::runtime::IdentityRecordRowsReadError::StoreMissing { path })
                    if path == &missing
            ),
            "a missing store is refused typed: {refused:?}"
        );
        assert!(!missing.exists(), "the reader never creates a store");

        let not_sqlite = dir.path().join("not-sqlite.db");
        std::fs::write(&not_sqlite, b"this file is not a SQLite database").unwrap();
        let no_mob_schema = dir.path().join("no-mob-schema.db");
        Connection::open(&no_mob_schema)
            .unwrap()
            .execute_batch("CREATE TABLE unrelated (value INTEGER);")
            .unwrap();
        let future_schema = dir.path().join("future-schema.db");
        Connection::open(&future_schema)
            .unwrap()
            .execute_batch(
                "CREATE TABLE meerkat_schema (
                     domain TEXT PRIMARY KEY,
                     version INTEGER NOT NULL
                 );
                 INSERT INTO meerkat_schema VALUES ('mob', 9999);",
            )
            .unwrap();
        for path in [&not_sqlite, &no_mob_schema, &future_schema] {
            let before = file_facts(path);
            let refused = crate::MobStorage::read_identity_record_rows(path).await;
            assert!(
                matches!(
                    &refused,
                    Err(crate::runtime::IdentityRecordRowsReadError::ForeignSchema {
                        path: refused_path,
                        ..
                    }) if refused_path == path
                ),
                "{} is refused as a foreign schema: {refused:?}",
                path.display()
            );
            assert_eq!(
                file_facts(path),
                before,
                "{} is left as it was",
                path.display()
            );
        }

        let empty = dir.path().join("empty.db");
        drop(open_connection(&empty).unwrap());
        assert!(
            crate::MobStorage::read_identity_record_rows(&empty)
                .await
                .unwrap()
                .is_empty(),
            "a store without such rows answers an empty map"
        );
    }

    /// Row: the definition snapshot reader refuses a missing store and
    /// creates none, and refuses a file that is not a mob store this build
    /// reads (not SQLite, no mob schema, a mob schema from a newer build, an
    /// older mob schema this build does not accept) and leaves it as it was,
    /// each typed; a mob store that holds no mob answers `None`.
    #[tokio::test]
    async fn the_definition_snapshot_reader_refuses_missing_and_foreign_stores_and_creates_nothing()
    {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.db");
        let refused = crate::MobStorage::read_definition_snapshot(&missing).await;
        assert!(
            matches!(
                &refused,
                Err(crate::MobDefinitionSnapshotReadError::StoreMissing { path })
                    if path == &missing
            ),
            "a missing store is refused typed: {refused:?}"
        );
        assert!(!missing.exists(), "the reader never creates a store");

        let not_sqlite = dir.path().join("not-sqlite.db");
        std::fs::write(&not_sqlite, b"this file is not a SQLite database").unwrap();
        let no_mob_schema = dir.path().join("no-mob-schema.db");
        Connection::open(&no_mob_schema)
            .unwrap()
            .execute_batch("CREATE TABLE unrelated (value INTEGER);")
            .unwrap();
        let ledger_only = |path: &Path, version: i64| {
            let conn = Connection::open(path).unwrap();
            conn.execute_batch(
                "CREATE TABLE meerkat_schema (
                     domain TEXT PRIMARY KEY,
                     version INTEGER NOT NULL
                 );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO meerkat_schema VALUES ('mob', ?1)",
                params![version],
            )
            .unwrap();
        };
        let future_schema = dir.path().join("future-schema.db");
        ledger_only(&future_schema, 9999);
        // Version 2 is an older mob schema no build accepts as it is.
        assert!(!MOB_DOMAIN.allowed_existing_versions.contains(&2));
        let older_schema = dir.path().join("older-schema.db");
        ledger_only(&older_schema, 2);
        for path in [&not_sqlite, &no_mob_schema, &future_schema, &older_schema] {
            let before = file_facts(path);
            let refused = crate::MobStorage::read_definition_snapshot(path).await;
            assert!(
                matches!(
                    &refused,
                    Err(crate::MobDefinitionSnapshotReadError::ForeignSchema {
                        path: refused_path,
                        ..
                    }) if refused_path == path
                ),
                "{} is refused as a foreign schema: {refused:?}",
                path.display()
            );
            assert_eq!(
                file_facts(path),
                before,
                "{} is left as it was",
                path.display()
            );
        }

        let empty = dir.path().join("empty.db");
        drop(open_connection(&empty).unwrap());
        assert_eq!(
            crate::MobStorage::read_definition_snapshot(&empty)
                .await
                .unwrap(),
            None,
            "a store that holds no mob answers no definition"
        );
    }

    /// The definition snapshot reader reads a released 0.9.2 store, a
    /// predecessor that opening the store would migrate, as it is: it
    /// neither migrates nor otherwise writes the file.
    #[tokio::test]
    async fn the_definition_snapshot_reader_reads_a_released_v10_store_without_migrating_it() {
        let (_dir, path) = temp_db_path();
        seed_released_predecessor(&path, 10, build_released_0_9_2_mob_schema);
        let before = std::fs::read(&path).unwrap();

        let read = crate::MobStorage::read_definition_snapshot(&path)
            .await
            .expect("read a released v10 store");

        assert_eq!(read, None, "the seeded store holds no mob");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(ledger_version(&path), 10);
        assert!(!table_exists(&path, "mob_runtime_callback_claim_verifiers"));
    }

    /// The definition snapshot reader answers the definition a released
    /// 0.9.2 store holds, read from that release's journal table, and
    /// leaves the store unmigrated. The creation row is one this build
    /// writes: no migration since that release rewrites a journal row.
    #[tokio::test]
    async fn the_definition_snapshot_reader_answers_the_definition_of_a_released_v10_store() {
        let (_dir, path) = temp_db_path();
        seed_released_predecessor(&path, 10, build_released_0_9_2_mob_schema);
        let (_written_dir, written) = temp_db_path();
        let definition = sample_definition();
        let storage = crate::MobStorage::persistent(&written).unwrap();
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
        let (cursor, mob_id, event_json) = Connection::open(&written)
            .unwrap()
            .query_row(
                "SELECT cursor, mob_id, event_json FROM mob_events",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                    ))
                },
            )
            .unwrap();
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor, mob_id, event_json],
            )
            .unwrap();
        let before = std::fs::read(&path).unwrap();

        let read = crate::MobStorage::read_definition_snapshot(&path)
            .await
            .expect("read a released v10 store")
            .expect("the store holds a definition");

        assert_eq!((read.definition(), read.epoch()), (&definition, 1));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(ledger_version(&path), 10);
        assert!(!table_exists(&path, "mob_runtime_callback_claim_verifiers"));
    }

    /// A mob store at `path` whose journal holds `count` events: the mob's
    /// creation, then completions. The storage is answered open.
    async fn storage_with_journal(path: &Path, count: usize) -> crate::MobStorage {
        let definition = sample_definition();
        let storage = crate::MobStorage::persistent(path).unwrap();
        for at in 0..count {
            storage
                .events
                .append(NewMobEvent {
                    mob_id: definition.id.clone(),
                    timestamp: None,
                    kind: if at == 0 {
                        MobEventKind::MobCreated {
                            definition: Box::new(definition.clone()),
                        }
                    } else {
                        MobEventKind::MobCompleted
                    },
                })
                .await
                .unwrap();
        }
        storage
    }

    #[test]
    fn file_binding_history_keeps_anchors_and_last_event_but_checks_every_row() {
        use crate::event::{
            MobJournalRecord, MobJournalRecordKind, encode_stored_mob_event,
            encode_stored_mob_journal_record,
        };
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE mob_events (cursor INTEGER PRIMARY KEY, event_json BLOB NOT NULL);",
        )
        .unwrap();
        let insert = |key: u64, bytes: Vec<u8>| {
            conn.execute(
                "INSERT INTO mob_events VALUES (?1, ?2)",
                params![key, bytes],
            )
            .unwrap();
        };
        let event = |cursor, mob: &str, kind| {
            encode_stored_mob_event(&MobEvent {
                cursor,
                mob_id: MobId::from(mob),
                timestamp: chrono::Utc::now(),
                kind,
            })
            .unwrap()
        };
        insert(
            1,
            event(
                1,
                "mob",
                MobEventKind::MobCreated {
                    definition: Box::new(sample_definition()),
                },
            ),
        );
        insert(2, event(2, "mob", MobEventKind::MobCompleted));
        insert(3, event(3, "mob", MobEventKind::MobReset));
        insert(4, event(4, "mob", MobEventKind::MobStopped));
        // The payload cursor, even on a different mob, is the watermark.
        insert(5, event(47, "other", MobEventKind::MobCompleted));
        insert(
            6,
            encode_stored_mob_journal_record(&MobJournalRecord {
                cursor: 48,
                mob_id: MobId::from("other"),
                timestamp: chrono::Utc::now(),
                kind: MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
            })
            .unwrap(),
        );

        let events = query_file_binding_history_events(&conn).unwrap();
        assert_eq!(cursors_of(&events), [1, 3, 47]);
        let history = crate::runtime::MemberBindingHistory::from_journal(
            &events,
            BTreeMap::new(),
            Some(&MobId::from("mob")),
        );
        assert_eq!(history.journal_cursor(), 47);
        assert_eq!(
            cursors_of(&query_member_binding_events(&conn).unwrap()),
            [1, 2, 3, 4, 47]
        );

        // A malformed non-anchor still fails before another bad row.
        let mut malformed: serde_json::Value =
            serde_json::from_slice(&event(2, "mob", MobEventKind::MobCompleted)).unwrap();
        malformed["event"]["kind"] = serde_json::json!({"type":"flow_started"});
        conn.execute(
            "UPDATE mob_events SET event_json = ?1 WHERE cursor = 2",
            params![serde_json::to_vec(&malformed).unwrap()],
        )
        .unwrap();
        insert(7, Vec::new());
        let expected = query_member_binding_events(&conn).unwrap_err().to_string();
        assert!(expected.contains("journal row at cursor 2"));
        assert_eq!(
            query_file_binding_history_events(&conn)
                .unwrap_err()
                .to_string(),
            expected
        );
    }

    #[test]
    fn bulk_journal_reads_distinguish_non_blob_columns_from_bad_json() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE mob_events (cursor INTEGER PRIMARY KEY, event_json BLOB NOT NULL);
             INSERT INTO mob_events VALUES (3, '{}'), (8, X'');",
        )
        .unwrap();
        // A TEXT payload fails at the column read even if its bytes are JSON.
        let expected = conn
            .query_row(
                "SELECT cursor, event_json FROM mob_events WHERE cursor = 3",
                [],
                |row| row.get::<_, Vec<u8>>(1),
            )
            .unwrap_err()
            .to_string();
        for error in [
            query_journal(&conn).unwrap_err(),
            query_journal_with(&conn, engine_error).unwrap_err(),
            query_member_binding_events(&conn).unwrap_err(),
        ] {
            assert!(matches!(error, MobStoreError::Internal(message) if message == expected));
        }
        // An empty BLOB reaches the decoder with its original cursor.
        assert!(matches!(
            query_member_binding_events_from(&conn, 4),
            Err(MobStoreError::Serialization(message)) if message.ends_with("(journal row at cursor 8)")
        ));
    }

    /// Every read of the journal's table in this store that decodes its
    /// rows, run over a journal that holds a host's record between events.
    /// None fails, and each answers the events it answers without the
    /// record. The compiler names none of these reads: each decodes a row
    /// and says what it does with a record, and this row runs each. Every
    /// answer is printed before any is judged. (The definition epoch append
    /// has a row of its own beside the storage that drives it.)
    #[tokio::test]
    async fn every_scan_of_the_journal_reads_a_journal_that_holds_a_host_record() {
        let (_dir, path) = temp_db_path();
        let mob_id = MobId::from("journal-with-a-host-record");
        let old = Utc::now() - chrono::Duration::hours(1);
        let events = SqliteMobStores::open(&path)
            .expect("open the mob store")
            .event_store();
        let event_of = |kind: MobEventKind, timestamp: Option<DateTime<Utc>>| NewMobEvent {
            mob_id: mob_id.clone(),
            timestamp,
            kind,
        };
        events
            .append(event_of(MobEventKind::MobCompleted, Some(old)))
            .await
            .expect("append the first event");
        let record = events
            .append_record(NewMobJournalRecord {
                mob_id: mob_id.clone(),
                timestamp: Some(old),
                kind: crate::event::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
            })
            .await
            .expect("append the record");
        events
            .append(event_of(MobEventKind::MobStopped, Some(old)))
            .await
            .expect("append the second event");
        assert_eq!(record.cursor, 2, "the record sits between the two events");

        // A second journal whose first row is a record.
        let (_other_dir, record_first) = temp_db_path();
        SqliteMobStores::open(&record_first)
            .expect("open the second store")
            .event_store()
            .append_record(NewMobJournalRecord {
                mob_id: mob_id.clone(),
                timestamp: None,
                kind: crate::event::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
            })
            .await
            .expect("append the record");

        let shown = |error: &dyn std::fmt::Display| {
            error
                .to_string()
                .split(", expected one of")
                .next()
                .unwrap_or_default()
                .to_string()
        };
        let mut answers: Vec<(&'static str, Result<String, String>)> = Vec::new();

        answers.push((
            "poll",
            events
                .poll(0, 10)
                .await
                .map(|page| format!("events at cursors {:?}", cursors_of(&page)))
                .map_err(|error| shown(&error)),
        ));
        answers.push((
            "replay_all",
            events
                .replay_all()
                .await
                .map(|all| format!("events at cursors {:?}", cursors_of(&all)))
                .map_err(|error| shown(&error)),
        ));
        answers.push((
            "replay_journal",
            events
                .replay_journal()
                .await
                .map(|journal| {
                    format!(
                        "events at cursors {:?}, records at cursors {:?}",
                        cursors_of(&journal.events),
                        journal
                            .records
                            .iter()
                            .map(|record| record.cursor)
                            .collect::<Vec<_>>()
                    )
                })
                .map_err(|error| shown(&error)),
        ));
        answers.push((
            "stored events page (the journal's mob from its first row, an event)",
            read_stored_events_at(path.clone(), 0, 10)
                .await
                .map(|(mob, page, latest)| {
                    format!(
                        "mob {:?}, events at cursors {:?}, latest cursor {latest}",
                        mob.map(|mob| mob.to_string()),
                        cursors_of(&page)
                    )
                })
                .map_err(|error| shown(&error)),
        ));
        answers.push((
            "stored events page (the journal's mob from its first row, a record)",
            read_stored_events_at(record_first.clone(), 0, 10)
                .await
                .map(|(mob, page, latest)| {
                    format!(
                        "mob {:?}, events at cursors {:?}, latest cursor {latest}",
                        mob.map(|mob| mob.to_string()),
                        cursors_of(&page)
                    )
                })
                .map_err(|error| shown(&error)),
        ));
        answers.push((
            "member binding journal",
            open_existing_read_connection(&path)
                .and_then(|conn| query_member_binding_events(&conn))
                .map(|binding| format!("events at cursors {:?}", cursors_of(&binding)))
                .map_err(|error| shown(&error)),
        ));
        answers.push((
            "identity structural log",
            open_existing_read_connection(&path)
                .and_then(|conn| query_identity_structural_event_log(&conn, &mob_id))
                .map_err(|error| shown(&error))
                .and_then(|log| match log {
                    IdentityStructuralEventLog::Valid(log) => {
                        Ok(format!("valid, events at cursors {:?}", cursors_of(&log)))
                    }
                    IdentityStructuralEventLog::Malformed { detail, .. } => {
                        Err(format!("malformed: {}", shown(&detail)))
                    }
                }),
        ));

        // The three appends that first scan the journal for an event of
        // their own kind: each appends once and finds its event the second
        // time.
        let run_id = RunId::new();
        let twice = |first: Result<Option<MobEvent>, MobStoreError>,
                     second: Result<Option<MobEvent>, MobStoreError>| {
            match (first, second) {
                (Ok(Some(appended)), Ok(None)) => Ok(format!(
                    "appended at cursor {}, then found present",
                    appended.cursor
                )),
                (first, second) => Err(format!(
                    "first: {}; second: {}",
                    first
                        .map(|event| format!("{:?}", event.map(|event| event.cursor)))
                        .unwrap_or_else(|error| shown(&error)),
                    second
                        .map(|event| format!("{:?}", event.map(|event| event.cursor)))
                        .unwrap_or_else(|error| shown(&error)),
                )),
            }
        };
        let terminal = || {
            event_of(
                MobEventKind::FlowCompleted {
                    run_id: run_id.clone(),
                    flow_id: FlowId::from("flow-a"),
                    structured_output: None,
                },
                None,
            )
        };
        answers.push((
            "terminal event if absent",
            twice(
                events.append_terminal_event_if_absent(terminal()).await,
                events.append_terminal_event_if_absent(terminal()).await,
            ),
        ));
        let step_failed = || {
            event_of(
                MobEventKind::StepFailed {
                    run_id: run_id.clone(),
                    step_id: StepId::from("step-1"),
                    reason: "failed".to_string(),
                },
                None,
            )
        };
        answers.push((
            "step failed event if absent",
            twice(
                events
                    .append_step_failed_event_if_absent(step_failed())
                    .await,
                events
                    .append_step_failed_event_if_absent(step_failed())
                    .await,
            ),
        ));
        let outcome = serde_json::json!({ "done": true });
        let owner_session_id = meerkat_core::SessionId::new();
        let fork_terminal = || {
            event_of(
                MobEventKind::ForkJobTerminal(crate::event::ForkJobTerminalEvent {
                    job_id: "job-1".to_string(),
                    child: AgentIdentity::from("fork-child"),
                    owner_session_id: owner_session_id.clone(),
                    retained_work: None,
                    status: meerkat_core::event::BackgroundJobTerminalStatus::Completed,
                    outcome: outcome.clone(),
                    result_digest: crate::event::detached_outcome_digest(&outcome),
                }),
                None,
            )
        };
        answers.push((
            "fork job terminal if absent",
            twice(
                events
                    .append_fork_job_terminal_if_absent(fork_terminal())
                    .await,
                events
                    .append_fork_job_terminal_if_absent(fork_terminal())
                    .await,
            ),
        ));

        // The prune removes the two old events and keeps the record, which
        // is as old.
        let pruned = events
            .prune(Utc::now() - chrono::Duration::minutes(1))
            .await;
        let after_prune = events.replay_journal().await;
        answers.push((
            "prune",
            match (pruned, after_prune) {
                (Ok(removed), Ok(journal)) => Ok(format!(
                    "removed {removed} events; left events at cursors {:?}, records at cursors {:?}",
                    cursors_of(&journal.events),
                    journal
                        .records
                        .iter()
                        .map(|record| record.cursor)
                        .collect::<Vec<_>>()
                )),
                (pruned, journal) => Err(format!(
                    "prune: {}; journal after it: {}",
                    pruned
                        .map(|removed| removed.to_string())
                        .unwrap_or_else(|error| shown(&error)),
                    journal
                        .map(|_| "read".to_string())
                        .unwrap_or_else(|error| shown(&error)),
                )),
            },
        ));

        for (scan, answer) in &answers {
            match answer {
                Ok(answer) => println!("scan over a journal with a record: {scan}: {answer}"),
                Err(error) => {
                    println!("scan over a journal with a record: {scan}: FAILED: {error}");
                }
            }
        }
        let expected = [
            ("poll", "events at cursors [1, 3]"),
            ("replay_all", "events at cursors [1, 3]"),
            (
                "replay_journal",
                "events at cursors [1, 3], records at cursors [2]",
            ),
            (
                "stored events page (the journal's mob from its first row, an event)",
                "mob Some(\"journal-with-a-host-record\"), events at cursors [1, 3], latest cursor 3",
            ),
            (
                "stored events page (the journal's mob from its first row, a record)",
                "mob Some(\"journal-with-a-host-record\"), events at cursors [], latest cursor 1",
            ),
            ("member binding journal", "events at cursors [1, 3]"),
            ("identity structural log", "valid, events at cursors [1, 3]"),
            (
                "terminal event if absent",
                "appended at cursor 4, then found present",
            ),
            (
                "step failed event if absent",
                "appended at cursor 5, then found present",
            ),
            (
                "fork job terminal if absent",
                "appended at cursor 6, then found present",
            ),
            (
                "prune",
                "removed 2 events; left events at cursors [4, 5, 6], records at cursors [2]",
            ),
        ];
        assert_eq!(
            answers
                .iter()
                .map(|(scan, answer)| (*scan, answer.clone()))
                .collect::<Vec<_>>(),
            expected
                .iter()
                .map(|(scan, answer)| (*scan, Ok((*answer).to_string())))
                .collect::<Vec<_>>(),
            "every scan reads the journal and answers its events"
        );
    }

    fn cursors_of(events: &[MobEvent]) -> Vec<u64> {
        events.iter().map(|event| event.cursor).collect()
    }

    /// Row: the stored events read pages a journal in cursor order. A page
    /// holds the events after the cursor asked, at most the limit, as the
    /// store's own poll answers them, and every page carries the journal's
    /// latest cursor. A cursor at the end or past it, and a limit of zero,
    /// answer an empty page.
    #[tokio::test]
    async fn the_stored_events_read_pages_a_journal_in_cursor_order() {
        let (_dir, path) = temp_db_path();
        let storage = storage_with_journal(&path, 5).await;
        let all = storage.events.replay_all().await.unwrap();
        assert_eq!(all.len(), 5);
        let latest = all[4].cursor;
        drop(storage);
        let as_json = |events: &[MobEvent]| serde_json::to_value(events).unwrap();

        let first = crate::MobStorage::read_stored_events(&path, 0, 2)
            .await
            .expect("read the first page");
        assert_eq!(
            cursors_of(first.events()),
            cursors_of(&all[..2]),
            "the first page holds the first two events, in cursor order"
        );
        assert_eq!(
            as_json(first.events()),
            as_json(&all[..2]),
            "a page holds the stored events themselves"
        );
        assert_eq!(
            first.latest_cursor(),
            latest,
            "a page that is not the last one carries the journal's latest cursor"
        );

        let rest = crate::MobStorage::read_stored_events(&path, all[1].cursor, 10)
            .await
            .expect("read the rest");
        assert_eq!(
            as_json(rest.events()),
            as_json(&all[2..]),
            "the next page starts after the cursor asked"
        );
        assert_eq!(rest.latest_cursor(), latest);

        for (after_cursor, limit, what) in [
            (latest, 10, "a cursor at the end"),
            (latest + 100, 10, "a cursor past the end"),
            (0, 0, "a limit of zero"),
        ] {
            let page = crate::MobStorage::read_stored_events(&path, after_cursor, limit)
                .await
                .expect("read an empty page");
            assert!(
                page.events().is_empty(),
                "{what} answers no event: {:?}",
                cursors_of(page.events())
            );
            assert_eq!(
                page.latest_cursor(),
                latest,
                "{what} still answers the journal's latest cursor"
            );
        }
    }

    /// Row: the stored events read names the mob its journal belongs to on
    /// every page, whatever the page holds: the mob the journal's first
    /// event names. A page past the end and a page of limit zero name it
    /// too; a journal that holds no event names none.
    #[tokio::test]
    async fn the_stored_events_read_names_the_journals_mob() {
        let (_dir, path) = temp_db_path();
        let storage = storage_with_journal(&path, 3).await;
        let latest = storage.events.latest_cursor().await.unwrap();
        drop(storage);
        let mob_id = sample_definition().id;

        for (after_cursor, limit, what) in [
            (0, 10, "the whole journal"),
            (1, 1, "a page in the middle"),
            (latest, 10, "a page past the end"),
            (0, 0, "a page of limit zero"),
        ] {
            let page = crate::MobStorage::read_stored_events(&path, after_cursor, limit)
                .await
                .expect("read a page");
            assert_eq!(
                page.mob_id(),
                Some(&mob_id),
                "{what} names the journal's mob"
            );
        }

        let (_empty_dir, empty) = temp_db_path();
        drop(open_connection(&empty).unwrap());
        let page = crate::MobStorage::read_stored_events(&empty, 0, 10)
            .await
            .expect("read a store that holds no event");
        assert_eq!(
            page.mob_id(),
            None,
            "a journal that holds no event names no mob"
        );
    }

    /// Row: the stored creator read answers who created the mob a store's
    /// unfinalized creation record names, for that mob only. It answers
    /// nothing for another mob id, for a finalized record (a finished
    /// destroy whose files are not removed), for a store with no record and
    /// for a store an earlier release wrote, which it does not migrate; the
    /// mob of such a store reads `Unrecorded` once this build resumed it. A
    /// missing store is refused typed and not created. No read writes the
    /// store file.
    #[tokio::test]
    async fn the_stored_creator_read_answers_the_unfinalized_record_of_the_mob_asked_and_writes_nothing()
     {
        let (dir, path) = temp_db_path();
        let definition = sample_definition();
        let creator = crate::MobProvenance::OperatorSession {
            session_id: meerkat_core::SessionId::new(),
        };
        let storage = crate::MobStorage::persistent(&path).unwrap();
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
                &creator,
            )
            .await
            .unwrap();
        drop(storage);

        let before = file_facts(&path);
        assert_eq!(
            crate::MobStorage::read_stored_creator(&path, &definition.id)
                .await
                .expect("read the record"),
            Some(creator.clone()),
            "the record's mob reads who created it"
        );
        assert_eq!(
            crate::MobStorage::read_stored_creator(&path, &MobId::from("another-mob"))
                .await
                .expect("read the record"),
            None,
            "a record that names another mob proves nothing for the id asked"
        );
        assert_eq!(file_facts(&path), before, "the read wrote nothing");

        // The destroy's event clear finalizes the record; the file stays.
        let storage = crate::MobStorage::persistent(&path).unwrap();
        storage.events.clear().await.unwrap();
        drop(storage);
        let before = file_facts(&path);
        assert_eq!(
            crate::MobStorage::read_stored_creator(&path, &definition.id)
                .await
                .expect("read the finalized record"),
            None,
            "a finalized record proves nothing"
        );
        assert_eq!(file_facts(&path), before, "the read wrote nothing");

        // A store that holds no record.
        let empty = dir.path().join("empty.db");
        drop(crate::MobStorage::persistent(&empty).unwrap());
        assert_eq!(
            crate::MobStorage::read_stored_creator(&empty, &definition.id)
                .await
                .expect("read the empty store"),
            None
        );

        // A store an earlier release wrote: no creation record table yet,
        // and the read does not migrate it.
        let earlier = dir.path().join("earlier-release.db");
        seed_released_predecessor(&earlier, 11, build_released_0_9_3_mob_schema);
        let before = file_facts(&earlier);
        assert_eq!(
            crate::MobStorage::read_stored_creator(&earlier, &definition.id)
                .await
                .expect("read the earlier release's store"),
            None,
            "a store with no creation record table proves nothing"
        );
        assert_eq!(file_facts(&earlier), before, "the store was not migrated");
        assert_eq!(ledger_version(&earlier), 11);

        // That store once this build opened it and resumed its mob: the open
        // migrates it, and resume assigns the mob a record whose creator is
        // not known. The read answers that, and no creator.
        let storage = crate::MobStorage::persistent(&earlier).unwrap();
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
            .assign_legacy_incarnation(
                &definition.id,
                meerkat_core::service::MobIncarnationId::mint(),
            )
            .await
            .unwrap();
        drop(storage);
        assert_eq!(
            crate::MobStorage::read_stored_creator(&earlier, &definition.id)
                .await
                .expect("read the assigned record"),
            Some(crate::MobProvenance::Unrecorded),
            "a mob created before creation records existed has no recorded creator"
        );

        let missing = dir.path().join("missing.db");
        let refused = crate::MobStorage::read_stored_creator(&missing, &definition.id).await;
        assert!(
            matches!(
                &refused,
                Err(crate::MobStoredCreationReadError::StoreMissing { path }) if path == &missing
            ),
            "a missing store is refused typed: {refused:?}"
        );
        assert!(!missing.exists(), "the read never creates a store");
    }

    /// Row: the stored events read refuses a missing store and creates
    /// none, and refuses a file that is not a mob store this build reads
    /// (not SQLite, no mob schema, a mob schema from a newer build, an older
    /// mob schema this build does not accept) and leaves it as it was, each
    /// typed; a mob store that holds no event answers an empty page.
    #[tokio::test]
    async fn the_stored_events_read_refuses_missing_and_foreign_stores_and_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.db");
        let refused = crate::MobStorage::read_stored_events(&missing, 0, 10).await;
        assert!(
            matches!(
                &refused,
                Err(crate::MobStoredEventsReadError::StoreMissing { path })
                    if path == &missing
            ),
            "a missing store is refused typed: {refused:?}"
        );
        assert!(!missing.exists(), "the read never creates a store");

        let not_sqlite = dir.path().join("not-sqlite.db");
        std::fs::write(&not_sqlite, b"this file is not a SQLite database").unwrap();
        let no_mob_schema = dir.path().join("no-mob-schema.db");
        Connection::open(&no_mob_schema)
            .unwrap()
            .execute_batch("CREATE TABLE unrelated (value INTEGER);")
            .unwrap();
        let ledger_only = |path: &Path, version: i64| {
            let conn = Connection::open(path).unwrap();
            conn.execute_batch(
                "CREATE TABLE meerkat_schema (
                     domain TEXT PRIMARY KEY,
                     version INTEGER NOT NULL
                 );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO meerkat_schema VALUES ('mob', ?1)",
                params![version],
            )
            .unwrap();
        };
        let future_schema = dir.path().join("future-schema.db");
        ledger_only(&future_schema, 9999);
        // Version 2 is an older mob schema no build accepts as it is.
        assert!(!MOB_DOMAIN.allowed_existing_versions.contains(&2));
        let older_schema = dir.path().join("older-schema.db");
        ledger_only(&older_schema, 2);
        for path in [&not_sqlite, &no_mob_schema, &future_schema, &older_schema] {
            let before = file_facts(path);
            let refused = crate::MobStorage::read_stored_events(path, 0, 10).await;
            assert!(
                matches!(
                    &refused,
                    Err(crate::MobStoredEventsReadError::ForeignSchema {
                        path: refused_path,
                        ..
                    }) if refused_path == path
                ),
                "{} is refused as a foreign schema: {refused:?}",
                path.display()
            );
            assert_eq!(
                file_facts(path),
                before,
                "{} is left as it was",
                path.display()
            );
        }

        let empty = dir.path().join("empty.db");
        drop(open_connection(&empty).unwrap());
        let page = crate::MobStorage::read_stored_events(&empty, 0, 10)
            .await
            .expect("read a store that holds no event");
        assert!(page.events().is_empty());
        assert_eq!(
            page.latest_cursor(),
            0,
            "a journal that holds no event has the latest cursor 0"
        );
    }

    /// Row: the stored events read answers the journal of a store an
    /// earlier release wrote (mob schema 10), a predecessor that opening the
    /// store would migrate, from that release's journal table, and neither
    /// migrates nor otherwise writes the file. The journal row is one this
    /// build writes: no migration since that release rewrites a journal row.
    #[tokio::test]
    async fn the_stored_events_read_reads_a_released_v10_store_without_migrating_it() {
        let (_dir, path) = temp_db_path();
        seed_released_predecessor(&path, 10, build_released_0_9_2_mob_schema);
        let (_written_dir, written) = temp_db_path();
        let storage = storage_with_journal(&written, 1).await;
        drop(storage);
        let (cursor, mob_id, event_json) = Connection::open(&written)
            .unwrap()
            .query_row(
                "SELECT cursor, mob_id, event_json FROM mob_events",
                [],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                    ))
                },
            )
            .unwrap();
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, ?2, ?3)",
                params![cursor, mob_id, event_json],
            )
            .unwrap();
        let before = std::fs::read(&path).unwrap();

        let page = crate::MobStorage::read_stored_events(&path, 0, 10)
            .await
            .expect("read a released v10 store");

        assert_eq!(
            page.events()
                .iter()
                .map(|event| (
                    i64::try_from(event.cursor).unwrap(),
                    event.mob_id.to_string()
                ))
                .collect::<Vec<_>>(),
            vec![(cursor, mob_id.clone())],
            "the page holds the journal's one event"
        );
        assert!(matches!(
            page.events()[0].kind,
            MobEventKind::MobCreated { .. }
        ));
        assert_eq!(i64::try_from(page.latest_cursor()).unwrap(), cursor);
        assert_eq!(
            page.mob_id().map(ToString::to_string),
            Some(mob_id),
            "the page names the journal's mob, read from that release's journal table"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(ledger_version(&path), 10);
        assert!(!table_exists(&path, "mob_runtime_callback_claim_verifiers"));
    }

    /// Row: the stored events read reads a store its mob writes. With the
    /// store open for writing, a page holds what was committed when it was
    /// read; an event appended after it is on the next page, and the store
    /// goes on appending.
    #[tokio::test]
    async fn the_stored_events_read_reads_a_store_that_is_open_for_writing() {
        let (_dir, path) = temp_db_path();
        let storage = storage_with_journal(&path, 2).await;
        let committed = storage.events.replay_all().await.unwrap();

        let page = crate::MobStorage::read_stored_events(&path, 0, 10)
            .await
            .expect("read beside the open store");
        assert_eq!(
            cursors_of(page.events()),
            cursors_of(&committed),
            "the page holds what was committed"
        );
        assert_eq!(page.latest_cursor(), committed[1].cursor);

        let definition = sample_definition();
        let appended = storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .expect("the store appends after the read");
        let next = crate::MobStorage::read_stored_events(&path, page.latest_cursor(), 10)
            .await
            .expect("read the next page");
        assert_eq!(
            cursors_of(next.events()),
            vec![appended.cursor],
            "an event appended after a page is on the next one"
        );
        assert_eq!(next.latest_cursor(), appended.cursor);
        storage
            .events
            .append(NewMobEvent {
                mob_id: definition.id,
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .expect("the store goes on appending");
    }

    /// A created identity entry's row (schema version 2) and every row of a
    /// later schema are the created identity scan's, never the intent
    /// readers': the intent scan and the intent list read the host-adopted
    /// rows alone; the created scan reads a valid created row as `Created`
    /// and any other as `Unreadable` for its identity alone, a created row
    /// stored under another identity's key included; and the member binding
    /// reader classifies a created row as a created entry and that
    /// mismatched one as unreadable.
    ///
    /// RED: let `list_identity_intents` read the version 2 rows (it answers
    /// them `Unsupported`), or let the member binding reader take a created
    /// row without its physical key check (it answers the mismatched row
    /// `CreatedEntry`).
    #[tokio::test]
    async fn sqlite_created_rows_are_the_created_scans_and_never_an_intents() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let mob_id = MobId::from("sqlite-created-rows");
        let created_for = |identity: &str| {
            crate::identity::CreatedIdentityRecord::sealed(
                mob_id.clone(),
                AgentIdentity::from(identity),
                1,
                crate::identity::CreatedIdentityPresence::Present,
                crate::identity::CreatedIdentityProvenance::new(format!("create-{identity}"), 1),
            )
            .unwrap()
        };
        let created = created_for("created");
        let store = stores.identity_store();
        for (identity, row) in [
            (
                "adopted",
                br#"{"schema_version":1,"future_shape":true}"#.to_vec(),
            ),
            ("created", serde_json::to_vec(&created).unwrap()),
            (
                "later",
                br#"{"schema_version":2,"future_shape":true}"#.to_vec(),
            ),
            // A created row stored under another identity's key.
            (
                "mismatched",
                serde_json::to_vec(&created_for("sealed-elsewhere")).unwrap(),
            ),
            ("much-later", br#"{"schema_version":9999}"#.to_vec()),
        ] {
            store
                .put_identity_row_for_test(&mob_id, &AgentIdentity::from(identity), row)
                .await
                .unwrap();
        }

        let intents = store
            .scan_identity_intents_page(&mob_id, None, 8)
            .await
            .unwrap();
        assert_eq!(
            intents
                .observations
                .keys()
                .map(AgentIdentity::as_str)
                .collect::<Vec<_>>(),
            ["adopted"]
        );
        assert_eq!(
            store
                .list_identity_intents(&mob_id)
                .await
                .unwrap()
                .keys()
                .map(AgentIdentity::as_str)
                .collect::<Vec<_>>(),
            ["adopted"],
            "the intent list leaves the created rows out as the scan does"
        );
        let mut rows = BTreeMap::new();
        let mut after = None;
        loop {
            let page = store
                .scan_created_identities_page(&mob_id, after.as_ref(), 2)
                .await
                .unwrap();
            rows.extend(page.observations);
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        assert_eq!(
            rows.keys().map(AgentIdentity::as_str).collect::<Vec<_>>(),
            ["created", "later", "mismatched", "much-later"]
        );
        assert_eq!(
            rows.get(&AgentIdentity::from("created")),
            Some(&crate::identity::CreatedIdentityObservation::Created(
                created
            ))
        );
        for unreadable in ["later", "mismatched", "much-later"] {
            assert!(
                matches!(
                    rows.get(&AgentIdentity::from(unreadable)),
                    Some(crate::identity::CreatedIdentityObservation::Unreadable { .. })
                ),
                "{unreadable}"
            );
        }
        let read = read_member_binding_store_at(path.clone())
            .await
            .expect("read the store");
        let management = read
            .intent_rows
            .get(&mob_id)
            .expect("the mob's intent rows");
        assert_eq!(
            management.get(&AgentIdentity::from("created")),
            Some(&crate::runtime::MemberIdentityManagement::CreatedEntry)
        );
        for unreadable in ["later", "mismatched"] {
            assert_eq!(
                management.get(&AgentIdentity::from(unreadable)),
                Some(&crate::runtime::MemberIdentityManagement::IntentUnreadable),
                "{unreadable}"
            );
        }
    }

    /// The bytes of `identity`'s row of the intents table, as stored.
    fn stored_intent_row(path: &Path, mob_id: &MobId, identity: &str) -> Vec<u8> {
        Connection::open(path)
            .unwrap()
            .query_row(
                "SELECT CAST(record_json AS BLOB) FROM mob_identity_intents
                 WHERE mob_id = ?1 AND agent_identity = ?2",
                params![mob_id.as_str(), identity],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .unwrap()
    }

    /// An identity-first adoption in a mob whose intents table holds a
    /// created entry's row and a later build's row adopts: the recompute of
    /// the mob's present wiring reads the host-adopted rows alone, as the
    /// intent scan does, and leaves both other rows as they are stored.
    ///
    /// RED: decode every row of the mob as a host-adopted intent in
    /// `recompute_sqlite_present_incident_wiring` (the shape before this
    /// fix): the adoption fails with `MobStoreError::Serialization` and rolls
    /// back.
    #[tokio::test]
    async fn sqlite_an_adoption_beside_created_rows_adopts_and_keeps_them() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let store = stores.identity_store();
        let mob_id = MobId::from("sqlite-adoption-beside-created");
        let created = crate::identity::CreatedIdentityRecord::sealed(
            mob_id.clone(),
            AgentIdentity::from("created"),
            1,
            crate::identity::CreatedIdentityPresence::Present,
            crate::identity::CreatedIdentityProvenance::new("create-1", 1),
        )
        .unwrap();
        let kept = [
            ("created", serde_json::to_vec(&created).unwrap()),
            (
                "later",
                br#"{"schema_version":3,"a_later_field":true}"#.to_vec(),
            ),
        ];
        for (identity, row) in &kept {
            store
                .put_identity_row_for_test(&mob_id, &AgentIdentity::from(*identity), row.clone())
                .await
                .unwrap();
        }
        let adopted = AgentIdentity::from("adopted");
        let (request, compiled) = crate::identity::identity_adoption_fixture(
            mob_id.clone(),
            adopted.clone(),
            "sqlite-adopt-beside-created",
            SessionId::new(),
        );
        assert_eq!(
            store
                .adopt_member_identity_declaration(&request, &compiled)
                .await
                .expect("the adoption beside created rows"),
            IdentityAdoptionOutcome::Adopted {
                desired_revision: 1
            }
        );
        assert_eq!(
            store
                .observe_identity_intent(&mob_id, &adopted)
                .await
                .unwrap(),
            IdentityStoredObservation::Valid(compiled)
        );
        for (identity, row) in kept {
            assert_eq!(
                stored_intent_row(&path, &mob_id, identity),
                row,
                "{identity} is kept as stored"
            );
        }
    }

    /// The created identity scan reads a row stored in another SQLite
    /// storage class than this build writes (blob) as unreadable for the
    /// identity its key names, so MobMachine reserves the name and never
    /// reads it as free; the intent readers report the row malformed.
    ///
    /// RED: skip such a row in the created identity scan (the shape before
    /// this fix): the scan answers nothing for it.
    #[tokio::test]
    async fn sqlite_a_row_of_another_storage_class_reads_unreadable_to_the_created_scan() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let mob_id = MobId::from("sqlite-text-row");
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO mob_identity_intents
                     (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json)
                 VALUES (?1, ?2, NULL, NULL, NULL, ?3)",
                params![mob_id.as_str(), "text-row", r#"{"schema_version":2}"#],
            )
            .unwrap();
        let page = stores
            .identity_store()
            .scan_created_identities_page(&mob_id, None, 8)
            .await
            .unwrap();
        assert!(
            matches!(
                page.observations.get(&AgentIdentity::from("text-row")),
                Some(crate::identity::CreatedIdentityObservation::Unreadable { .. })
            ),
            "{:?}",
            page.observations
        );
    }

    /// The created identity scan leaves the host-adopted intents' rows out
    /// in SQL: a page holds only rows that can be created rows, so the first
    /// page of one row is the first created row although intent rows sort
    /// before it, and a scan of a mob holding intent rows only answers its
    /// last page at once. It still hands the classifier every row that can
    /// count: a row of another storage class whatever it holds, and a row
    /// with any `schema_version` member at the created version or later (a
    /// repeated member, a member name written with an escape, an integer
    /// past `i64::MAX`). A row SQLite does not read as JSON reaches the
    /// classifier too, which skips it as before.
    ///
    /// RED: drop the prefilter (the scan's shape before this fix): the first
    /// page of one row reads the intent row `a-adopted` and answers no
    /// created row, and the scan of the intents-only mob pages over every
    /// intent row.
    #[tokio::test]
    async fn sqlite_the_created_scan_skips_intent_rows_in_sql_and_keeps_every_created_row() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let store = stores.identity_store();
        let mob_id = MobId::from("sqlite-created-prefilter");
        let sealed = |identity: &str| {
            crate::identity::CreatedIdentityRecord::sealed(
                mob_id.clone(),
                AgentIdentity::from(identity),
                1,
                crate::identity::CreatedIdentityPresence::Present,
                crate::identity::CreatedIdentityProvenance::new(format!("create-{identity}"), 1),
            )
            .unwrap()
        };
        let created = sealed("b-created");
        let escaped = sealed("g-escaped-version");
        // The same created row, its version member's name written with an
        // escape: JSON reads the same name.
        let escaped_row = String::from_utf8(serde_json::to_vec(&escaped).unwrap())
            .unwrap()
            .replacen("\"schema_version\"", "\"schema\\u005fversion\"", 1)
            .into_bytes();
        let intent_row = br#"{"schema_version":1,"future_shape":true}"#.to_vec();
        for (identity, row) in [
            ("a-adopted", intent_row.clone()),
            ("b-created", serde_json::to_vec(&created).unwrap()),
            ("c-adopted", intent_row.clone()),
            ("d-no-version", br#"{"future_shape":true}"#.to_vec()),
            (
                "f-repeated-version",
                br#"{"schema_version":1,"schema_version":2}"#.to_vec(),
            ),
            ("g-escaped-version", escaped_row),
            (
                "h-huge-version",
                br#"{"schema_version":18446744073709551615}"#.to_vec(),
            ),
            ("i-not-json", b"not json".to_vec()),
            ("j-adopted", intent_row.clone()),
        ] {
            store
                .put_identity_row_for_test(&mob_id, &AgentIdentity::from(identity), row)
                .await
                .unwrap();
        }
        // A host-adopted intent's row stored as text.
        Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO mob_identity_intents
                     (mob_id, agent_identity, declaration_scope, session_id, lineage_id, record_json)
                 VALUES (?1, ?2, NULL, NULL, NULL, ?3)",
                params![mob_id.as_str(), "e-text-intent", r#"{"schema_version":1}"#],
            )
            .unwrap();

        let mut pages = Vec::new();
        let mut rows = BTreeMap::new();
        let mut after = None;
        loop {
            let page = store
                .scan_created_identities_page(&mob_id, after.as_ref(), 1)
                .await
                .unwrap();
            pages.push(
                page.observations
                    .keys()
                    .map(AgentIdentity::as_str)
                    .collect::<Vec<_>>()
                    .join(","),
            );
            rows.extend(page.observations);
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        assert_eq!(
            pages,
            [
                "b-created",
                "e-text-intent",
                "f-repeated-version",
                "g-escaped-version",
                "h-huge-version",
                "",
            ],
            "each page of one row holds the next row that can be a created row; the last \
             one SQLite does not read as JSON, and the classifier skips it"
        );
        assert_eq!(
            rows.keys().map(AgentIdentity::as_str).collect::<Vec<_>>(),
            [
                "b-created",
                "e-text-intent",
                "f-repeated-version",
                "g-escaped-version",
                "h-huge-version",
            ]
        );
        assert_eq!(
            rows.get(&AgentIdentity::from("b-created")),
            Some(&crate::identity::CreatedIdentityObservation::Created(
                created
            ))
        );
        assert_eq!(
            rows.get(&AgentIdentity::from("g-escaped-version")),
            Some(&crate::identity::CreatedIdentityObservation::Created(
                escaped
            ))
        );
        for unreadable in ["e-text-intent", "f-repeated-version", "h-huge-version"] {
            assert!(
                matches!(
                    rows.get(&AgentIdentity::from(unreadable)),
                    Some(crate::identity::CreatedIdentityObservation::Unreadable { .. })
                ),
                "{unreadable}: {rows:?}"
            );
        }

        let intents_only = MobId::from("sqlite-created-prefilter-intents-only");
        for identity in ["member-a", "member-b", "member-c"] {
            store
                .put_identity_row_for_test(
                    &intents_only,
                    &AgentIdentity::from(identity),
                    intent_row.clone(),
                )
                .await
                .unwrap();
        }
        let page = store
            .scan_created_identities_page(&intents_only, None, 1)
            .await
            .unwrap();
        assert!(page.observations.is_empty(), "{:?}", page.observations);
        assert!(
            page.next.is_none(),
            "a mob holding intent rows only answers its last created page at once"
        );
    }

    #[tokio::test]
    async fn sqlite_identity_lease_takeover_strictly_advances_epoch() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let clock = Arc::new(TestIdentityClock::new(100));
        let store = SqliteMobIdentityStore::with_clock(
            stores.path.clone(),
            stores.identity_store_instance_id.clone(),
            clock.clone(),
        );
        let mob_id = MobId::from("sqlite-identity-lease");
        let identity = AgentIdentity::from("member-a");
        let first = match store
            .claim_or_renew_identity_lease(&mob_id, &identity, "controller", "inc-a", 10)
            .await
            .unwrap()
        {
            IdentityLeaseClaimOutcome::Acquired(claim) => claim,
            other => panic!("expected acquire, got {other:?}"),
        };
        assert!(matches!(
            store
                .claim_or_renew_identity_lease(&mob_id, &identity, "controller", "inc-b", 10)
                .await
                .unwrap(),
            IdentityLeaseClaimOutcome::HeldByOther(_)
        ));
        clock.set(first.expires_at_ms);
        let takeover = match store
            .claim_or_renew_identity_lease(&mob_id, &identity, "controller", "inc-b", 10)
            .await
            .unwrap()
        {
            IdentityLeaseClaimOutcome::Acquired(claim) => claim,
            other => panic!("expected takeover, got {other:?}"),
        };
        assert_eq!(takeover.epoch, first.epoch + 1);
        assert!(
            !store
                .release_identity_lease(&mob_id, &identity, &first)
                .await
                .unwrap()
        );
    }

    /// A lease release is a CAS on the exact claim: once the holder renewed
    /// the lease, the claim it held before is stale and releases nothing.
    #[tokio::test]
    async fn sqlite_identity_lease_release_refuses_a_renewed_claim() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let clock = Arc::new(TestIdentityClock::new(100));
        let store = SqliteMobIdentityStore::with_clock(
            stores.path.clone(),
            stores.identity_store_instance_id.clone(),
            clock.clone(),
        );
        let mob_id = MobId::from("sqlite-identity-lease-release");
        let identity = AgentIdentity::from("member-a");
        let first = match store
            .claim_or_renew_identity_lease(&mob_id, &identity, "controller", "inc-a", 10)
            .await
            .unwrap()
        {
            IdentityLeaseClaimOutcome::Acquired(claim) => claim,
            other => panic!("expected acquire, got {other:?}"),
        };
        clock.set(105);
        let renewed = match store
            .claim_or_renew_identity_lease(&mob_id, &identity, "controller", "inc-a", 10)
            .await
            .unwrap()
        {
            IdentityLeaseClaimOutcome::Renewed(claim) => claim,
            other => panic!("expected renewal, got {other:?}"),
        };
        assert!(
            !store
                .release_identity_lease(&mob_id, &identity, &first)
                .await
                .unwrap()
        );
        assert!(matches!(
            store.observe_identity_lease(&mob_id, &identity).await.unwrap(),
            IdentityStoredObservation::Valid(IdentityLeaseRecord {
                active: Some(active),
                ..
            }) if active == renewed
        ));
        assert!(
            store
                .release_identity_lease(&mob_id, &identity, &renewed)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn sqlite_identity_lease_refuses_to_overwrite_malformed_authority() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let clock = Arc::new(TestIdentityClock::new(100));
        let store = SqliteMobIdentityStore::with_clock(
            stores.path.clone(),
            stores.identity_store_instance_id.clone(),
            clock.clone(),
        );
        let mob_id = MobId::from("sqlite-identity-lease-projection-repair");
        let identity = AgentIdentity::from("member-a");
        let first = match store
            .claim_or_renew_identity_lease(&mob_id, &identity, "controller", "inc-a", 10)
            .await
            .unwrap()
        {
            IdentityLeaseClaimOutcome::Acquired(claim) => claim,
            other => panic!("expected acquire, got {other:?}"),
        };
        {
            let conn = open_connection(&stores.path).unwrap();
            conn.execute(
                "UPDATE mob_identity_leases SET record_json = ?3
                 WHERE mob_id = ?1 AND agent_identity = ?2",
                params![mob_id.as_str(), identity.as_str(), b"{".as_slice()],
            )
            .unwrap();
        }
        assert!(matches!(
            store
                .observe_identity_lease(&mob_id, &identity)
                .await
                .unwrap(),
            IdentityStoredObservation::Malformed { .. }
        ));
        clock.set(first.expires_at_ms);
        assert!(matches!(
            store
                .claim_or_renew_identity_lease(&mob_id, &identity, "controller", "inc-b", 10)
                .await,
            Err(MobStoreError::IdentityAuthorityBlocked { .. })
        ));
        assert!(matches!(
            store
                .observe_identity_lease(&mob_id, &identity)
                .await
                .unwrap(),
            IdentityStoredObservation::Malformed { .. }
        ));
    }

    #[tokio::test]
    async fn sqlite_identity_wiring_is_mob_local_and_reset_heals_target_garbage() {
        let (_dir, path) = temp_db_path();
        let target_mob = MobId::from("sqlite-wiring-target");
        let malformed_mob = MobId::from("sqlite-wiring-malformed");
        let identity = AgentIdentity::from("member-a");
        let stores = SqliteMobStores::open(&path).unwrap();
        let encoded = encode_stored_mob_event(&MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: malformed_mob.clone(),
            kind: MobEventKind::MobCompleted,
        })
        .unwrap();
        let mut malformed_value = serde_json::from_slice::<serde_json::Value>(&encoded).unwrap();
        malformed_value["event"]["kind"]["type"] =
            serde_json::Value::String("future_structural_event".to_string());
        let malformed_bytes = serde_json::to_vec(&malformed_value).unwrap();
        let malformed_digest = identity_raw_evidence_digest(&malformed_bytes);
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "INSERT INTO mob_events (cursor, mob_id, event_json) VALUES (?1, NULL, ?2)",
                params![1i64, &malformed_bytes],
            )
            .unwrap();
        }
        drop(stores);

        let stores = SqliteMobStores::open(&path).unwrap();
        let physical_route: String = Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT mob_id FROM mob_events WHERE cursor = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(physical_route, malformed_mob.as_str());
        assert!(matches!(
            stores
                .identity_store()
                .observe_identity_wiring_target(&target_mob, &identity)
                .await
                .unwrap(),
            IdentityWiringTargetObservation::Absent { .. }
        ));
        match stores
            .identity_store()
            .observe_identity_wiring_target(&malformed_mob, &identity)
            .await
            .unwrap()
        {
            IdentityWiringTargetObservation::Malformed {
                observed_version, ..
            } => assert_eq!(observed_version.as_deref(), Some(malformed_digest.as_str())),
            other => panic!("expected target-local malformed event evidence, got {other:?}"),
        }

        let reset = stores
            .event_store()
            .append(NewMobEvent {
                mob_id: malformed_mob.clone(),
                timestamp: None,
                kind: MobEventKind::MobReset,
            })
            .await
            .unwrap();
        assert_eq!(reset.cursor, 2);
        assert!(matches!(
            stores
                .identity_store()
                .observe_identity_wiring_target(&malformed_mob, &identity)
                .await
                .unwrap(),
            IdentityWiringTargetObservation::Absent { .. }
        ));
    }

    #[tokio::test]
    async fn sqlite_event_cursor_repairs_regressed_meta_in_transaction_and_missing_meta_on_open() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let events = stores.event_store();
        let first = events
            .append(NewMobEvent {
                mob_id: MobId::from("cursor-repair"),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();
        assert_eq!(first.cursor, 1);

        {
            let mut conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE mob_event_meta SET value = 1 WHERE key = ?1",
                params![EVENT_CURSOR_KEY],
            )
            .unwrap();
            let tx = begin_immediate(&mut conn).unwrap();
            assert_eq!(next_event_cursor(&tx).unwrap(), 2);
            tx.commit().unwrap();
            assert_eq!(get_next_cursor(&conn).unwrap(), 2);
        }
        let second = events
            .append(NewMobEvent {
                mob_id: MobId::from("cursor-repair"),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();
        assert_eq!(second.cursor, 2);

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "DELETE FROM mob_event_meta WHERE key = ?1",
                params![EVENT_CURSOR_KEY],
            )
            .unwrap();
        }
        drop(events);
        drop(stores);

        let reopened = SqliteMobStores::open(&path).unwrap();
        let repaired_meta: i64 = Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT value FROM mob_event_meta WHERE key = ?1",
                params![EVENT_CURSOR_KEY],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(repaired_meta, 3);
        let third = reopened
            .event_store()
            .append(NewMobEvent {
                mob_id: MobId::from("cursor-repair"),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();
        assert_eq!(third.cursor, 3);
        assert_eq!(
            reopened
                .event_store()
                .replay_all()
                .await
                .unwrap()
                .into_iter()
                .map(|event| event.cursor)
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
    }

    #[tokio::test]
    async fn test_sqlite_event_store_append_poll_replay_prune() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path).unwrap().event_store();
        let now = Utc::now();

        store
            .append(NewMobEvent {
                mob_id: MobId::from("mob"),
                timestamp: Some(now - chrono::Duration::minutes(10)),
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();
        store
            .append(NewMobEvent {
                mob_id: MobId::from("mob"),
                timestamp: Some(now),
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();

        let polled = store.poll(0, 10).await.unwrap();
        assert_eq!(polled.len(), 2);

        let removed = store
            .prune(now - chrono::Duration::minutes(1))
            .await
            .unwrap();
        assert_eq!(removed, 1);

        let replayed = store.replay_all().await.unwrap();
        assert_eq!(replayed.len(), 1);
    }

    /// A seat row's seat record survives the SQLite store whole across a
    /// reopen, with members of the record this build does not know kept as
    /// stored.
    #[tokio::test]
    async fn test_sqlite_event_store_keeps_a_seat_record_whole() {
        use crate::event::{MemberRef, MemberSpawnedEvent};
        use crate::ids::{AgentIdentity, AgentRuntimeId, FenceToken, Generation, ProfileName};
        let (_dir, path) = temp_db_path();
        let identity = AgentIdentity::from("worker");
        let record: crate::runtime::StoredSeatLineage = serde_json::from_value(serde_json::json!({
            "recorded_by": "shell",
            "kind": "a_later_kind",
            "a_later_member": { "kept": [1, 2] },
        }))
        .expect("a stored record");
        let spawned = MemberSpawnedEvent::new(
            identity.clone(),
            Generation::INITIAL,
            FenceToken::new(1),
            AgentRuntimeId::initial(identity),
            ProfileName::from("worker"),
        )
        .with_bridge_member_ref(Some(MemberRef::from_bridge_session_id(SessionId::new())))
        .with_seat_lineage(Some(record.clone()));
        {
            let store = SqliteMobStores::open(&path).unwrap().event_store();
            store
                .append(NewMobEvent {
                    mob_id: MobId::from("mob"),
                    timestamp: None,
                    kind: MobEventKind::MemberSpawned(spawned),
                })
                .await
                .unwrap();
        }
        let store = SqliteMobStores::open(&path).unwrap().event_store();
        let replayed = store.replay_all().await.unwrap();
        let stored: Vec<_> = replayed
            .iter()
            .filter_map(|event| match &event.kind {
                MobEventKind::MemberSpawned(spawned) => Some(spawned.seat_lineage().cloned()),
                _ => None,
            })
            .collect();
        assert_eq!(stored, vec![Some(record)]);
    }

    #[test]
    fn test_sqlite_event_bus_catch_up_does_not_recreate_deleted_database() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        assert!(
            path.exists(),
            "opening the store should create the database"
        );

        std::fs::remove_file(&path).unwrap();
        assert!(
            !path.exists(),
            "test setup should remove the database before watcher catch-up"
        );

        stores
            .event_bus
            .catch_up
            .publish_available_from_storage()
            .unwrap();
        assert!(
            !path.exists(),
            "watcher catch-up must not recreate intentionally deleted mob storage"
        );
    }

    #[test]
    fn test_sqlite_event_bus_catch_up_open_does_not_recreate_database_deleted_after_precheck() {
        let (_dir, path) = temp_db_path();
        let _stores = SqliteMobStores::open(&path).unwrap();
        assert!(
            path.try_exists().unwrap(),
            "watcher preflight should observe the database before the simulated race"
        );

        std::fs::remove_file(&path).unwrap();
        let error = poll_events_sync(&path, 0, EVENT_WATCH_CATCH_UP_LIMIT)
            .expect_err("open-existing catch-up must reject a concurrently deleted database");

        assert!(
            !path.exists(),
            "passive catch-up must not recreate a database deleted after its preflight check: {error}"
        );
    }

    const OBSERVER_HANG_GUARD: Duration = Duration::from_secs(10);

    fn closed_report(
        catch_up_settled: bool,
        joined_workers: usize,
        unjoined_workers: usize,
        replacement_registered: bool,
    ) -> SqliteMobObserverDrain {
        SqliteMobObserverDrain::Closed(SqliteMobObserverDrainReport {
            catch_up_settled,
            joined_workers,
            panicked_workers: 0,
            unjoined_workers,
            joining_elsewhere: 0,
            replacement_registered,
            retained_registrations: 0,
        })
    }

    /// Wait, within the hang guard, until no watch of the observer at `path`
    /// is still registering its notifications, so a drain retains none.
    fn wait_for_watch_registrations(path: &Path) {
        let catch_up = registered_catch_up(path);
        let deadline = std::time::Instant::now() + OBSERVER_HANG_GUARD;
        while lock_unpoisoned(&catch_up.custody)
            .watches
            .iter()
            .any(|watch| watch.registration() == SqliteWatchRegistration::Pending)
        {
            assert!(
                std::time::Instant::now() < deadline,
                "a watch registration did not end within the hang guard"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// The observer state registered for `path`. Holding it is not ownership,
    /// but it keeps the state (and its workers' join custody) reachable.
    fn registered_catch_up(path: &Path) -> Arc<SqliteMobEventCatchUp> {
        let key = std::fs::canonicalize(path).unwrap();
        lock_unpoisoned(sqlite_event_buses())
            .get(&key)
            .and_then(Weak::upgrade)
            .expect("an observer is registered for the path")
    }

    /// Commit one event through a raw writer connection, as another process
    /// would: only the observer's watch can notice it.
    fn raw_append(path: &Path, cursor: u64) {
        let stored = MobEvent {
            cursor,
            timestamp: Utc::now(),
            mob_id: MobId::from("mob"),
            kind: MobEventKind::MobCompleted,
        };
        let encoded = encode_stored_mob_event(&stored).unwrap();
        let mut conn = open_connection(path).unwrap();
        let tx = begin_immediate(&mut conn).unwrap();
        tx.execute(
            "INSERT INTO mob_events (cursor, event_json) VALUES (?1, ?2)",
            params![cursor_to_i64(cursor).unwrap(), encoded],
        )
        .unwrap();
        set_next_cursor(&tx, cursor.saturating_add(1)).unwrap();
        tx.commit().unwrap();
    }

    /// A catch-up held mid-flight with its read connection open.
    struct HeldCatchUp {
        entered: mpsc::Receiver<()>,
        release: mpsc::Sender<()>,
        /// Set once the held catch-up closed its read connection.
        finished: Arc<AtomicBool>,
    }

    fn hold_next_catch_up(catch_up: &SqliteMobEventCatchUp) -> HeldCatchUp {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let finished = Arc::new(AtomicBool::new(false));
        let hook_finished = Arc::clone(&finished);
        lock_unpoisoned(&catch_up.test_hooks).in_catch_up = Some(Box::new(move |path: &Path| {
            let conn = open_existing_read_connection(path).expect("catch-up read connection");
            let _ = entered_tx.send(());
            let _ = release_rx.recv();
            drop(conn);
            hook_finished.store(true, Ordering::SeqCst);
        }));
        HeldCatchUp {
            entered: entered_rx,
            release: release_tx,
            finished,
        }
    }

    fn signal_drain_closed(catch_up: &SqliteMobEventCatchUp) -> mpsc::Receiver<()> {
        let (closed_tx, closed_rx) = mpsc::channel();
        lock_unpoisoned(&catch_up.test_hooks).drain_closed = Some(closed_tx);
        closed_rx
    }

    #[test]
    fn observer_drain_waits_for_a_held_catch_up_and_joins_its_worker() {
        let (dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        wait_for_watch_registrations(&path);
        let closed = signal_drain_closed(&stores.event_bus.catch_up);
        let held = hold_next_catch_up(&stores.event_bus.catch_up);
        raw_append(&path, 1);
        held.entered
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("the watch catch-up is held with its read connection open");

        // The last logical owner drops while its worker is mid-catch-up: that
        // only requests the stop, on this thread, without waiting.
        drop(stores);
        let drain_path = path.clone();
        let drain = std::thread::spawn(move || SqliteMobStores::drain_observers(&drain_path));
        closed
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("the drain closed the observer");
        held.release.send(()).unwrap();
        let outcome = drain.join().unwrap().expect("no owner remains");

        assert!(
            held.finished.load(Ordering::SeqCst),
            "the drain returned before the held catch-up closed its read connection"
        );
        assert_eq!(outcome, closed_report(true, 1, 0, false));
        // Nothing of the observer runs any more, and this test holds no other
        // handle or operation on the directory: it goes at once, no retry.
        std::fs::remove_dir_all(dir.path()).unwrap();
        assert!(!dir.path().exists());
    }

    #[tokio::test]
    async fn observer_drain_refuses_while_public_reader_handles_own_the_observer() {
        let (_dir, path) = temp_db_path();
        // Public reader handles on one path: a storage bundle, an event store
        // and a run store, which keeps the bus its terminal CAS publishes on.
        let storage = crate::MobStorage::persistent(&path).unwrap();
        let reader = SqliteMobStores::open(&path).unwrap();
        wait_for_watch_registrations(&path);
        let event_reader = reader.event_store();
        let run_store = reader.run_store();
        // A path-only public reader counts as an owner too.
        let spec_reader = reader.spec_store();
        drop(reader);

        let refused = SqliteMobStores::drain_observers(&path)
            .expect_err("live reader handles own the observer");
        assert!(
            matches!(
                refused,
                SqliteMobObserverDrainRefused::OtherOwners { owner_handles } if owner_handles >= 3
            ),
            "{refused:?}"
        );

        // The refusal closed and stopped nothing: a reader still observes a
        // commit made by another writer.
        assert!(!registered_catch_up(&path).is_closed());
        let mut rx = event_reader.subscribe().unwrap();
        raw_append(&path, 1);
        let observed = tokio::time::timeout(
            Duration::from_millis(EVENT_WATCH_SAFETY_SWEEP_MS.saturating_mul(2)),
            rx.recv(),
        )
        .await
        .expect("the reader still observes cross-writer commits")
        .expect("subscription stays open");
        assert_eq!(observed.cursor, 1);

        // The run store and the path-only reader still own the observer.
        drop(storage);
        drop(event_reader);
        assert_eq!(
            SqliteMobStores::drain_observers(&path),
            Err(SqliteMobObserverDrainRefused::OtherOwners { owner_handles: 2 })
        );
        assert!(spec_reader.get_spec(&MobId::from("absent")).await.is_ok());
        drop(spec_reader);
        assert_eq!(
            SqliteMobStores::drain_observers(&path),
            Err(SqliteMobObserverDrainRefused::OtherOwners { owner_handles: 1 })
        );

        let catch_up = registered_catch_up(&path);
        drop(run_store);
        let drain_path = path.clone();
        let outcome = std::thread::spawn(move || SqliteMobStores::drain_observers(&drain_path))
            .join()
            .unwrap();
        assert_eq!(outcome, Ok(closed_report(true, 1, 0, false)));
        drop(catch_up);
    }

    /// The ticks of `catch_up`'s watches from the moment the count is armed,
    /// by kind.
    #[derive(Default)]
    struct WatchTicks {
        /// Ticks a change woke.
        changed: AtomicU64,
        /// Safety sweeps: they tick on their interval whatever the store
        /// does, so one is no sign of a wake.
        sweeps: AtomicU64,
    }

    /// Count the ticks of `catch_up`'s watches from now on, by kind.
    fn count_watch_ticks(catch_up: &Arc<SqliteMobEventCatchUp>) -> Arc<WatchTicks> {
        fn arm(catch_up: &Arc<SqliteMobEventCatchUp>, ticks: &Arc<WatchTicks>) {
            let again = Arc::downgrade(catch_up);
            let count = Arc::clone(ticks);
            lock_unpoisoned(&catch_up.test_hooks).tick = Some(Box::new(move |tick| {
                let kind = match tick {
                    SqliteWatchTick::Changed => &count.changed,
                    SqliteWatchTick::Sweep => &count.sweeps,
                };
                kind.fetch_add(1, Ordering::SeqCst);
                if let Some(again) = again.upgrade() {
                    arm(&again, &count);
                }
            }));
        }
        let ticks = Arc::new(WatchTicks::default());
        arm(catch_up, &ticks);
        ticks
    }

    /// Open the store at `path` with a watch that nothing of the open wakes:
    /// the store's files exist before its observer starts, and the open
    /// commits and checkpoints nothing while that observer watches.
    ///
    /// A plain first open is not quiet. `SqliteMobStores::open` starts the
    /// watch while its own connection is still open; when that connection is
    /// the last to close, its close checkpoints the WAL into the database
    /// file, and a checkpoint is a change the watch reports. That tick can
    /// be pending or in flight when a row arms its count.
    fn open_quiet_store(path: &Path) -> SqliteMobStores {
        // A store that exists before its observer below starts.
        drop(SqliteMobStores::open(path).unwrap());
        let _drained = SqliteMobStores::drain_observers(path).expect("no owner remains");
        // Held across the reopen: the reopen is neither the first nor the
        // last connection, so it creates and removes nothing.
        let held = open_existing_read_connection(path).unwrap();
        let stores = SqliteMobStores::open(path).unwrap();
        wait_for_watch_registrations(path);
        let wal = path.with_file_name("mob.db-wal");
        assert_eq!(
            std::fs::metadata(&wal).map(|wal| wal.len()).unwrap_or(0),
            0,
            "the reopen committed nothing"
        );
        drop(held);
        stores
    }

    /// A quiet observer's own catch-up wakes nothing. A catch-up opens the
    /// database read-only; as its first connection it creates the WAL and
    /// the WAL index and writes the index, and none of that is a change, so
    /// one catch-up on a quiet store is followed by no tick a change woke
    /// (a safety sweep that falls in the window is not one). Before, each
    /// catch-up's open woke the next.
    #[test]
    fn a_quiet_observers_own_catch_up_wakes_nothing() {
        let (_dir, path) = temp_db_path();
        let stores = open_quiet_store(&path);
        let catch_up = Arc::clone(&stores.event_bus.catch_up);
        let ticks = count_watch_ticks(&catch_up);

        catch_up.publish_available_from_storage().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(
            ticks.changed.load(Ordering::SeqCst),
            0,
            "the observer's own catch-up woke its watch"
        );
        drop(stores);
    }

    /// A safety sweep is not a wake. The sweep is armed when the watch
    /// starts and ticks on its interval whatever the store does, so a quiet
    /// window can hold one. Here one is waited for: for a subscriber its
    /// catch-up reads the quiet store, publishes nothing and, like every
    /// catch-up, wakes no tick after it.
    #[test]
    fn a_safety_sweep_on_a_quiet_store_is_not_a_wake() {
        let (_dir, path) = temp_db_path();
        let stores = open_quiet_store(&path);
        let catch_up = Arc::clone(&stores.event_bus.catch_up);
        // With a subscriber the sweep reads the store instead of returning
        // at once, so its catch-up tells that the sweep ran.
        let mut rx = stores.event_store().subscribe().unwrap();
        let ticks = count_watch_ticks(&catch_up);
        let (swept_tx, swept_rx) = mpsc::channel();
        lock_unpoisoned(&catch_up.test_hooks).in_catch_up = Some(Box::new(move |_: &Path| {
            let _ = swept_tx.send(());
        }));
        swept_rx
            .recv_timeout(Duration::from_millis(EVENT_WATCH_SAFETY_SWEEP_MS) + OBSERVER_HANG_GUARD)
            .expect("the safety sweep reads the store for its subscriber");
        assert!(
            ticks.sweeps.load(Ordering::SeqCst) >= 1,
            "the catch-up that read for the subscriber was not a safety sweep's"
        );
        // The quiet window after the sweep's own catch-up.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(
            ticks.changed.load(Ordering::SeqCst),
            0,
            "a safety sweep on a quiet store was counted as a wake"
        );
        assert!(
            matches!(rx.try_recv(), Err(broadcast::error::TryRecvError::Empty)),
            "the sweep published to a subscriber of a quiet store"
        );
        assert_eq!(*lock_unpoisoned(&catch_up.latest_broadcast_cursor), 0);
        drop(stores);
    }

    /// The positive control of the two quiet rows above, on their own quiet
    /// store: a commit by another writer reaches the subscriber, and it wakes
    /// a tick counted as woken by a change. Without it those rows could pass
    /// blind: with a hook that names every tick a sweep, or with a watch
    /// whose notifications never registered (the commit would then arrive
    /// with the next sweep, and no change tick would be counted).
    ///
    /// The two facts are waited for separately. The catch-up that delivers
    /// the commit need not belong to the tick the commit woke: a tick already
    /// in flight (a safety sweep, on this quiet store) reads the commit too,
    /// and then the delivery precedes the count of the commit's own tick.
    #[test]
    fn a_commit_by_another_writer_is_a_counted_tick() {
        let (_dir, path) = temp_db_path();
        // Quiet, so no tick the store's own open woke is pending or in
        // flight when the count is armed, and none is counted in the commit's
        // place.
        let stores = open_quiet_store(&path);
        let catch_up = Arc::clone(&stores.event_bus.catch_up);
        let mut rx = stores.event_store().subscribe().unwrap();
        let ticks = count_watch_ticks(&catch_up);

        raw_append(&path, 1);
        let deadline = std::time::Instant::now()
            + Duration::from_millis(EVENT_WATCH_SAFETY_SWEEP_MS)
            + OBSERVER_HANG_GUARD;
        let observed = loop {
            match rx.try_recv() {
                Ok(event) => break event,
                Err(broadcast::error::TryRecvError::Empty) => {}
                Err(error) => panic!("the subscription ended: {error}"),
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the subscriber never observed the other writer's commit"
            );
            std::thread::sleep(Duration::from_millis(2));
        };
        assert_eq!(observed.cursor, 1);
        // A notification that arrives while a tick runs stays queued for the
        // next one, so the commit's own tick starts, and is counted, within
        // the hang guard.
        let deadline = std::time::Instant::now() + OBSERVER_HANG_GUARD;
        while ticks.changed.load(Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the other writer's commit reached the subscriber, but no tick was counted as woken by a change"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(stores);
    }

    #[test]
    fn observer_drain_on_its_own_watch_worker_stays_unjoined_and_keeps_custody() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        wait_for_watch_registrations(&path);
        let catch_up = Arc::clone(&stores.event_bus.catch_up);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (outcome_tx, outcome_rx) = mpsc::channel();
        let hook_path = path.clone();
        lock_unpoisoned(&catch_up.test_hooks).tick = Some(Box::new(move |_tick| {
            let _ = entered_tx.send(());
            let _ = release_rx.recv();
            let _ = outcome_tx.send(SqliteMobStores::drain_observers(&hook_path));
        }));
        raw_append(&path, 1);
        entered_rx
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("a watch tick is held");
        drop(stores);
        release_tx.send(()).unwrap();

        let on_worker = outcome_rx
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("the drain on the worker thread returns")
            .expect("no owner remains");
        assert_eq!(
            on_worker,
            closed_report(false, 0, 1, false),
            "a drain on the worker can neither wait nor join, and must say so"
        );

        // The worker's join custody survived the self-stop: a drain from this
        // thread joins it instead of finding nothing to join.
        assert_eq!(
            SqliteMobStores::drain_observers(&path),
            Ok(closed_report(true, 1, 0, false))
        );
        drop(catch_up);
    }

    #[tokio::test]
    async fn an_opener_during_an_observer_drain_gets_a_replacement_the_report_names() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        wait_for_watch_registrations(&path);
        let closed = signal_drain_closed(&stores.event_bus.catch_up);
        let held = hold_next_catch_up(&stores.event_bus.catch_up);
        raw_append(&path, 1);
        held.entered
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("the watch catch-up is held");
        drop(stores);
        let drain_path = path.clone();
        let drain = std::thread::spawn(move || SqliteMobStores::drain_observers(&drain_path));
        closed
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("the drain closed the observer");

        // The gap: the old observer is closed and its catch-up still runs. An
        // opener now attaches a replacement observer, never the closed one.
        let opener = SqliteMobStores::open(&path).unwrap();
        assert!(!opener.event_bus.catch_up.is_closed());
        held.release.send(()).unwrap();
        let outcome = drain
            .join()
            .unwrap()
            .expect("no owner of the closed observer remained");
        assert_eq!(outcome, closed_report(true, 1, 0, true));

        // The replacement observes on its own, and it is a live owner the
        // closed observer's drain never touched.
        let mut rx = opener.event_store().subscribe().unwrap();
        raw_append(&path, 2);
        let observed = tokio::time::timeout(
            Duration::from_millis(EVENT_WATCH_SAFETY_SWEEP_MS.saturating_mul(2)),
            rx.recv(),
        )
        .await
        .expect("the replacement observes cross-writer commits")
        .expect("subscription stays open");
        assert_eq!(observed.cursor, 2);
        assert_eq!(
            SqliteMobStores::drain_observers(&path),
            Err(SqliteMobObserverDrainRefused::OtherOwners { owner_handles: 1 })
        );
    }

    /// Drain the observer of `path` on a thread of its own, within the hang
    /// guard.
    fn drain_observers_within_hang_guard(
        path: &Path,
    ) -> Result<SqliteMobObserverDrain, SqliteMobObserverDrainRefused> {
        let (drain_tx, drain_rx) = mpsc::channel();
        let drain_path = path.to_path_buf();
        std::thread::spawn(move || {
            let _ = drain_tx.send(SqliteMobStores::drain_observers(&drain_path));
        });
        drain_rx
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("the drain returns within the hang guard")
    }

    /// A store read whose caller is cancelled while its blocking work holds
    /// the connection open, as an actor's teardown aborts its background
    /// tasks, owns the observer until that work returns: the observer drain
    /// refuses meanwhile, and drains once the connection closed. A drain that
    /// settled with the read still running would let the database be
    /// removed, and a new one created under its path, under that connection.
    #[tokio::test]
    async fn an_aborted_read_keeps_the_observer_drain_refused_until_its_connection_closes() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        wait_for_watch_registrations(&path);
        let catch_up = registered_catch_up(&path);
        let events = stores.event_store();
        // Dropping the park releases the read on every way out of this test:
        // the runtime's shutdown waits for blocking work.
        let mut parked = park_next_store_read_for_test(&path);
        let read = tokio::spawn(async move { events.latest_cursor().await });
        assert!(
            tokio::time::timeout(OBSERVER_HANG_GUARD, parked.opened())
                .await
                .expect("the read reaches the park within the hang guard"),
            "the read parks with its connection open"
        );
        read.abort();
        assert!(read.await.unwrap_err().is_cancelled());
        drop(stores);

        assert_eq!(
            drain_observers_within_hang_guard(&path),
            Err(SqliteMobObserverDrainRefused::OtherOwners { owner_handles: 1 }),
            "the cancelled read's blocking work still owns the observer"
        );
        assert!(!catch_up.is_closed(), "the refusal closed nothing");

        parked.release();
        let deadline = std::time::Instant::now() + OBSERVER_HANG_GUARD;
        while catch_up.live_owner().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the released read returns within the hang guard"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(
            drain_observers_within_hang_guard(&path),
            Ok(closed_report(true, 1, 0, false))
        );
        drop(catch_up);
    }

    #[test]
    fn a_drain_on_a_worker_that_another_drain_is_joining_returns_without_waiting() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        wait_for_watch_registrations(&path);
        let catch_up = Arc::clone(&stores.event_bus.catch_up);
        let (taken_tx, taken_rx) = mpsc::channel();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let (worker_drain_tx, worker_drain_rx) = mpsc::channel();
        let hook_path = path.clone();
        {
            let mut hooks = lock_unpoisoned(&catch_up.test_hooks);
            hooks.custody_taken = Some(taken_tx);
            // The worker W holds the catch-up lock in here; on `go` it drains
            // its own observer.
            hooks.in_catch_up = Some(Box::new(move |_path: &Path| {
                let _ = entered_tx.send(());
                let _ = go_rx.recv();
                let _ = worker_drain_tx.send(SqliteMobStores::drain_observers(&hook_path));
            }));
        }
        raw_append(&path, 1);
        entered_rx
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("the worker holds the catch-up lock");
        drop(stores);

        // Drain A, off the workers, takes W's watch into its join custody,
        // then waits for W's catch-up.
        let drain_path = path.clone();
        let drain_a = std::thread::spawn(move || SqliteMobStores::drain_observers(&drain_path));
        taken_rx
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("drain A took the watch custody");

        // Drain B runs on W itself, inside the catch-up lock: it must return
        // at once, unjoined, naming the drain that is joining W.
        go_tx.send(()).unwrap();
        let on_worker = worker_drain_rx
            .recv_timeout(OBSERVER_HANG_GUARD)
            .expect("a drain on a watch worker returns without waiting");
        assert_eq!(
            on_worker,
            Ok(SqliteMobObserverDrain::Closed(
                SqliteMobObserverDrainReport {
                    catch_up_settled: false,
                    joined_workers: 0,
                    panicked_workers: 0,
                    unjoined_workers: 0,
                    joining_elsewhere: 1,
                    replacement_registered: false,
                    retained_registrations: 0,
                }
            ))
        );

        // W's tick then finishes, and drain A really joins it.
        assert_eq!(
            drain_a.join().unwrap(),
            Ok(closed_report(true, 1, 0, false))
        );
        drop(catch_up);
    }

    #[cfg(unix)]
    #[test]
    fn observer_drain_never_reads_an_unresolvable_alias_as_not_found() {
        let (dir, path) = temp_db_path();
        let alias_dir = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &alias_dir).unwrap();
        let alias = alias_dir.join("mob.db");
        // Opened through the alias, the observer registers its canonical path.
        let stores = SqliteMobStores::open(&alias).unwrap();
        wait_for_watch_registrations(&alias);
        let canonical = std::fs::canonicalize(&path).unwrap();
        let catch_up = registered_catch_up(&canonical);

        // The alias stops resolving while the canonical observer is held.
        std::fs::remove_file(&alias_dir).unwrap();
        let refused = SqliteMobStores::drain_observers(&alias)
            .expect_err("an unresolvable alias never reads as a missing observer");
        assert!(
            !matches!(refused, SqliteMobObserverDrainRefused::OtherOwners { .. }),
            "{refused:?}"
        );
        assert!(
            refused.to_string().contains("resolve"),
            "the refusal names the unresolved path: {refused}"
        );
        // The canonical spelling still names the held observer.
        assert_eq!(
            SqliteMobStores::drain_observers(&canonical),
            Err(SqliteMobObserverDrainRefused::OtherOwners { owner_handles: 1 })
        );

        // An exact registered key stays usable when resolution fails: the
        // database files themselves are gone.
        drop(stores);
        for suffix in ["", "-wal", "-shm"] {
            let mut file = canonical.as_os_str().to_os_string();
            file.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(file));
        }
        assert!(std::fs::canonicalize(&canonical).is_err());
        assert_eq!(
            SqliteMobStores::drain_observers(&canonical),
            Ok(closed_report(true, 1, 0, false))
        );
        drop(catch_up);
    }

    /// A notification registration held in the operating system, as macOS
    /// FSEvents can hold one for tens of seconds, holds neither storage open,
    /// nor the opens of other databases, nor the sweep that catches up
    /// commits from other writers.
    #[tokio::test]
    async fn a_held_watch_registration_holds_neither_storage_open_nor_its_sweep() {
        const OPEN_BOUND: Duration = Duration::from_secs(5);
        let (dir, path) = temp_db_path();
        let held = meerkat_sqlite::watch::test_support::hold_registrations_in(dir.path()).unwrap();
        let open_path = path.clone();
        let (opened_tx, opened_rx) = mpsc::channel();
        let opener = std::thread::spawn(move || {
            let stores = SqliteMobStores::open(&open_path);
            let _ = opened_tx.send(());
            stores
        });
        assert!(
            held.wait_entered(1, OBSERVER_HANG_GUARD),
            "the watch registration reached its platform call"
        );
        let opened = opened_rx.recv_timeout(OPEN_BOUND);
        // Another database, whose registration nothing holds.
        let (_other_dir, other_path) = temp_db_path();
        let (other_tx, other_rx) = mpsc::channel();
        let other = std::thread::spawn(move || {
            let stores = SqliteMobStores::open(&other_path);
            let _ = other_tx.send(());
            stores
        });
        let other_opened = other_rx.recv_timeout(OPEN_BOUND);
        assert!(
            opened.is_ok() && other_opened.is_ok(),
            "storage open waited for the held watch registration \
             (this database: {opened:?}, another database: {other_opened:?})"
        );
        let stores = opener.join().unwrap().expect("storage opens");
        drop(other.join().unwrap().expect("the other database opens"));

        // Only the sweep can see a commit by another writer while the
        // registration is held.
        let mut rx = stores.event_store().subscribe().unwrap();
        raw_append(&path, 1);
        let observed = tokio::time::timeout(OBSERVER_HANG_GUARD, rx.recv())
            .await
            .expect("the sweep catches up another writer's commit while the registration is held")
            .expect("subscription stays open");
        assert_eq!(observed.cursor, 1);
        held.release();
    }

    /// The notification registrations the process retains for watches in
    /// `directory`.
    fn retained_registrations_in(directory: &Path) -> usize {
        meerkat_sqlite::watch::retained_registrations()
            .into_iter()
            .filter(|retained| retained.directory == directory)
            .count()
    }

    /// Wait, within the hang guard, until the process retains `count`
    /// registrations for watches in `directory`.
    fn wait_for_retained_registrations(directory: &Path, count: usize) -> usize {
        let deadline = std::time::Instant::now() + OBSERVER_HANG_GUARD;
        loop {
            let retained = retained_registrations_in(directory);
            if retained == count || std::time::Instant::now() >= deadline {
                return retained;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// A drain never waits for a notification registration the operating
    /// system holds: it reports the registration as retained, and the
    /// process keeps its thread until it returns and discards its result.
    #[test]
    fn observer_drain_reports_and_retains_a_held_watch_registration() {
        let (dir, path) = temp_db_path();
        let held = meerkat_sqlite::watch::test_support::hold_registrations_in(dir.path()).unwrap();
        let directory = dir.path().canonicalize().unwrap();
        let retained_here = || retained_registrations_in(&directory);
        let stores = SqliteMobStores::open(&path).unwrap();
        assert!(
            held.wait_entered(1, OBSERVER_HANG_GUARD),
            "the watch registration reached its platform call"
        );
        // The observer state stays reachable for the drain, as in the other
        // drain tests: its worker returns on the stop, and would otherwise
        // free it.
        let catch_up = registered_catch_up(&path);
        drop(stores);

        let drain_path = path.clone();
        let outcome = std::thread::spawn(move || SqliteMobStores::drain_observers(&drain_path))
            .join()
            .unwrap();
        assert_eq!(
            outcome,
            Ok(SqliteMobObserverDrain::Closed(
                SqliteMobObserverDrainReport {
                    catch_up_settled: true,
                    joined_workers: 1,
                    panicked_workers: 0,
                    unjoined_workers: 0,
                    joining_elsewhere: 0,
                    replacement_registered: false,
                    retained_registrations: 1,
                }
            ))
        );
        assert_eq!(
            retained_here(),
            1,
            "the process keeps the registration's thread"
        );
        assert_eq!(held.live_sources(), 1);

        // Once the platform call returns, the registration discards its
        // source, and the process joins its thread.
        held.release();
        assert_eq!(
            wait_for_retained_registrations(&directory, 0),
            0,
            "the process joins the registration once it returns"
        );
        assert_eq!((held.live_sources(), held.dropped_sources()), (0, 1));
        drop(catch_up);
    }

    /// When the last owner goes, the observer's worker returns and frees the
    /// observer: its watch is dropped with a registration the operating
    /// system still holds. The process retains that registration, and a
    /// later drain finds no observer.
    #[test]
    fn a_freed_observer_leaves_its_held_watch_registration_with_the_process() {
        let (dir, path) = temp_db_path();
        let held = meerkat_sqlite::watch::test_support::hold_registrations_in(dir.path()).unwrap();
        let directory = dir.path().canonicalize().unwrap();
        let stores = SqliteMobStores::open(&path).unwrap();
        assert!(
            held.wait_entered(1, OBSERVER_HANG_GUARD),
            "the watch registration reached its platform call"
        );
        drop(stores);

        assert_eq!(
            wait_for_retained_registrations(&directory, 1),
            1,
            "the freed observer's registration stays with the process"
        );
        assert_eq!(
            SqliteMobStores::drain_observers(&path),
            Ok(SqliteMobObserverDrain::NotFound)
        );
        assert_eq!(held.live_sources(), 1);

        held.release();
        assert_eq!(
            wait_for_retained_registrations(&directory, 0),
            0,
            "the process joins the registration once it returns"
        );
        assert_eq!((held.live_sources(), held.dropped_sources()), (0, 1));
    }

    #[tokio::test]
    async fn test_sqlite_terminal_reads_do_not_recreate_deleted_database() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let event_store = stores.event_store();
        let run_store = stores.run_store();
        let runtime_store = stores.runtime_metadata_store();
        std::fs::remove_file(&path).unwrap();

        assert!(event_store.poll(0, 1).await.is_err());
        assert!(event_store.replay_all().await.is_err());
        assert!(event_store.latest_cursor().await.is_err());
        let run_id = RunId::new();
        assert!(run_store.get_run(&run_id).await.is_err());
        assert!(
            run_store
                .list_runs(&MobId::from("deleted-mob"), None)
                .await
                .is_err()
        );
        assert!(run_store.list_remote_turn_intents(&run_id).await.is_err());
        assert!(run_store.list_remote_turn_receipts(&run_id).await.is_err());
        assert!(
            runtime_store
                .load_placed_spawn(&MobId::from("deleted-mob"), "deleted-agent")
                .await
                .is_err()
        );
        assert!(
            runtime_store
                .list_placed_spawns(&MobId::from("deleted-mob"))
                .await
                .is_err()
        );
        assert!(
            !path.exists(),
            "terminal storage reads must not recreate removed mob storage"
        );
    }

    #[tokio::test]
    async fn test_sqlite_event_store_subscribe_receives_appended_events() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path).unwrap().event_store();
        let mut rx = store.subscribe().expect("subscribe");

        let stored = store
            .append(NewMobEvent {
                mob_id: MobId::from("mob"),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();

        let observed = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("subscription should receive appended event")
            .expect("subscription should stay open");

        assert_eq!(observed.cursor, stored.cursor);
        assert!(matches!(observed.kind, MobEventKind::MobCompleted));
    }

    #[tokio::test]
    async fn test_sqlite_event_store_subscribe_receives_appends_from_separate_open() {
        let (_dir, path) = temp_db_path();
        let subscriber_store = SqliteMobStores::open(&path).unwrap().event_store();
        let writer_store = SqliteMobStores::open(&path).unwrap().event_store();
        let mut rx = subscriber_store.subscribe().expect("subscribe");

        let stored = writer_store
            .append(NewMobEvent {
                mob_id: MobId::from("mob"),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();

        let observed = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .expect("subscription should receive event from separately opened writer")
            .expect("subscription should stay open");

        assert_eq!(observed.cursor, stored.cursor);
        assert!(matches!(observed.kind, MobEventKind::MobCompleted));
    }

    #[tokio::test]
    async fn test_sqlite_event_store_subscribe_receives_raw_sqlite_append() {
        let (_dir, path) = temp_db_path();
        let subscriber_store = SqliteMobStores::open(&path).unwrap().event_store();
        let mut rx = subscriber_store.subscribe().expect("subscribe");
        let stored = MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("mob"),
            kind: MobEventKind::MobCompleted,
        };
        let encoded = encode_stored_mob_event(&stored).unwrap();
        let writer_path = path.clone();

        // A raw writer outside every store, as another process is: it owns
        // no observer.
        run_sqlite_task(None, move || {
            let mut conn = open_connection(&writer_path)?;
            let tx = begin_immediate(&mut conn)?;
            tx.execute(
                "INSERT INTO mob_events (cursor, event_json) VALUES (?1, ?2)",
                params![cursor_to_i64(stored.cursor)?, encoded],
            )
            .map_err(se)?;
            set_next_cursor(&tx, stored.cursor.saturating_add(1))?;
            tx.commit().map_err(se)?;
            Ok(())
        })
        .await
        .unwrap();

        let observed = tokio::time::timeout(
            std::time::Duration::from_millis(EVENT_WATCH_SAFETY_SWEEP_MS.saturating_mul(2)),
            rx.recv(),
        )
        .await
        .expect("subscription should receive raw sqlite append")
        .expect("subscription should stay open");

        assert_eq!(observed.cursor, 1);
        assert!(matches!(observed.kind, MobEventKind::MobCompleted));
    }

    #[tokio::test]
    async fn test_sqlite_event_store_rejects_pre_0_6_unversioned_history() {
        let (_dir, path) = temp_db_path();
        let raw_event = serde_json::to_vec(&MobEvent {
            cursor: 1,
            timestamp: Utc::now(),
            mob_id: MobId::from("mob"),
            kind: MobEventKind::MobCompleted,
        })
        .unwrap();

        {
            let conn = open_connection(&path).unwrap();
            conn.execute(
                "INSERT INTO mob_events (cursor, event_json) VALUES (?1, ?2)",
                params![1i64, raw_event],
            )
            .unwrap();
        }

        let store = SqliteMobStores::open(&path).unwrap().event_store();
        let error = store
            .replay_all()
            .await
            .expect_err("pre-0.6 unversioned history must be rejected");
        match error {
            MobStoreError::Serialization(message) => {
                assert!(message.contains("pre-0.6 mob event history is unsupported"));
            }
            other => panic!("expected serialization error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_sqlite_run_store_cas_and_dedup() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path).unwrap().run_store();
        let run = sample_run(MobRunStatus::Running);
        let run_id = run.run_id.clone();
        let expected_flow_state = run.flow_state.clone();
        let (completed_flow_state, completed_authority_input) = run
            .flow_run_command_projection_for_test(
                crate::run::MobMachineFlowRunCommand::TerminalizeCompleted(
                    crate::run::flow_run::inputs::TerminalizeCompleted {},
                ),
            )
            .expect("project completed run state");
        let (failed_flow_state, failed_authority_input) = run
            .flow_run_command_projection_for_test(
                crate::run::MobMachineFlowRunCommand::TerminalizeFailed(
                    crate::run::flow_run::inputs::TerminalizeFailed {},
                ),
            )
            .expect("project failed run state");

        store.create_run(run).await.unwrap();

        let s1 = store.clone();
        let rid1 = run_id.clone();
        let state1 = expected_flow_state.clone();
        let completed_state = completed_flow_state.clone();
        let completed_input = completed_authority_input.clone();
        let s2 = store.clone();
        let rid2 = run_id.clone();
        let state2 = expected_flow_state.clone();
        let failed_state = failed_flow_state.clone();
        let failed_input = failed_authority_input.clone();
        let outcomes = join_all(vec![
            tokio::spawn(async move {
                s1.cas_run_snapshot_with_authority(
                    &rid1,
                    MobRunStatus::Running,
                    &state1,
                    MobRunStatus::Completed,
                    &completed_state,
                    vec![completed_input],
                )
                .await
                .unwrap()
            }),
            tokio::spawn(async move {
                s2.cas_run_snapshot_with_authority(
                    &rid2,
                    MobRunStatus::Running,
                    &state2,
                    MobRunStatus::Failed,
                    &failed_state,
                    vec![failed_input],
                )
                .await
                .unwrap()
            }),
        ])
        .await;

        let winners = outcomes
            .into_iter()
            .map(|join| join.unwrap())
            .filter(|value| *value)
            .count();
        assert_eq!(winners, 1);

        let ledger_run = sample_run(MobRunStatus::Running);
        let ledger_run_id = ledger_run.run_id.clone();
        let step_id = StepId::from("step-1");
        let ledger_expected_flow_state = ledger_run.flow_state.clone();
        let (dispatched_flow_state, dispatched_authority_input) = ledger_run
            .flow_run_command_projection_for_test(
                crate::run::MobMachineFlowRunCommand::DispatchStep(
                    crate::run::flow_run::inputs::DispatchStep {
                        step_id: step_id.clone(),
                    },
                ),
            )
            .expect("project dispatched step state");
        store.create_run(ledger_run).await.unwrap();
        assert!(
            store
                .cas_flow_state_with_authority(
                    &ledger_run_id,
                    &ledger_expected_flow_state,
                    &dispatched_flow_state,
                    vec![dispatched_authority_input.clone()],
                )
                .await
                .unwrap()
        );
        let dispatched_authority =
            MobRunProvenanceAuthority::from_flow_authority_input(dispatched_authority_input)
                .expect("dispatch input is provenance authority");

        let entry = StepLedgerEntry {
            step_id,
            agent_identity: AgentIdentity::flow_system_provenance(),
            status: StepRunStatus::Dispatched,
            output: None,
            timestamp: Utc::now(),
        };

        assert!(
            store
                .append_step_entry_if_absent_with_authority(
                    &ledger_run_id,
                    entry.clone(),
                    dispatched_authority.clone(),
                )
                .await
                .unwrap()
        );
        assert!(
            !store
                .append_step_entry_if_absent_with_authority(
                    &ledger_run_id,
                    entry,
                    dispatched_authority.clone(),
                )
                .await
                .unwrap()
        );
        store
            .append_step_entry_with_authority(
                &ledger_run_id,
                StepLedgerEntry {
                    step_id: StepId::from("step-1"),
                    agent_identity: AgentIdentity::flow_system_provenance(),
                    status: StepRunStatus::Dispatched,
                    output: None,
                    timestamp: Utc::now(),
                },
                dispatched_authority,
            )
            .await
            .expect_err("one dispatch authority must not authorize duplicate step ledger rows");
    }

    #[tokio::test]
    async fn test_sqlite_run_store_create_rejects_preset_provenance_ledgers_without_authority() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path).unwrap().run_store();
        let mut run = sample_run(MobRunStatus::Running);
        run.step_ledger.push(StepLedgerEntry {
            step_id: StepId::from("step-1"),
            agent_identity: AgentIdentity::from("worker-1"),
            status: StepRunStatus::Dispatched,
            output: None,
            timestamp: Utc::now(),
        });

        let error = store
            .create_run(run)
            .await
            .expect_err("raw step provenance must be rejected");
        assert!(error.to_string().contains("step ledger entry"));

        let mut run = sample_run(MobRunStatus::Running);
        run.failure_ledger.push(FailureLedgerEntry {
            step_id: StepId::from("step-1"),
            reason: "caller-injected failure".to_string(),
            error_report: None,
            error: None,
            timestamp: Utc::now(),
        });

        let error = store
            .create_run(run)
            .await
            .expect_err("raw failure provenance must be rejected");
        assert!(error.to_string().contains("failure ledger entry"));

        let mut run = sample_run(MobRunStatus::Running);
        run.schema_version = crate::run::mob_run_schema_version() - 1;
        let error = store
            .create_run(run)
            .await
            .expect_err("caller-controlled schema version must be rejected");
        assert!(error.to_string().contains("schema_version"));
    }

    #[tokio::test]
    async fn test_sqlite_run_store_snapshot_rejects_missing_authority_without_mutation() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path).unwrap().run_store();
        let run = sample_run(MobRunStatus::Running);
        let run_id = run.run_id.clone();
        let expected_flow_state = run.flow_state.clone();
        let authority_input_count = run.flow_authority_inputs.len();
        store.create_run(run).await.unwrap();

        let error = store
            .cas_run_snapshot_with_authority(
                &run_id,
                MobRunStatus::Running,
                &expected_flow_state,
                MobRunStatus::Completed,
                &expected_flow_state,
                Vec::new(),
            )
            .await
            .expect_err("missing machine authority must reject snapshot CAS");
        assert!(
            error
                .to_string()
                .contains("store mutation missing MobMachine authority input")
        );

        let stored = store.get_run(&run_id).await.unwrap().unwrap();
        assert_eq!(stored.status, MobRunStatus::Running);
        assert!(stored.completed_at.is_none());
        assert_eq!(stored.flow_authority_inputs.len(), authority_input_count);
    }

    /// A clean run of `mob_id`, as the store's own writer takes it.
    fn clean_run_of(mob_id: &MobId) -> MobRun {
        MobRun::authority_backed_for_steps(
            RunId::new(),
            mob_id.clone(),
            FlowId::from("flow-a"),
            [crate::ids::StepId::from("step-1")],
            MobRunStatus::Running,
            serde_json::json!({"a": 1}),
        )
        .expect("authority-backed run")
    }

    /// Put `document` into the run table under `run_id`, past the store's own
    /// writer: the way a record this build cannot read gets there.
    fn plant_run_record(path: &std::path::Path, run_id: &RunId, document: &[u8]) {
        Connection::open(path)
            .unwrap()
            .execute(
                "INSERT INTO mob_runs (run_id, run_json) VALUES (?1, ?2)",
                params![run_id.to_string(), document],
            )
            .unwrap();
    }

    /// The stored form of a run of `mob_id` whose status this build does not
    /// know. The document is whole and says which mob the run belongs to; the
    /// record as a whole cannot be read.
    fn run_record_with_unknown_status(mob_id: &MobId) -> (RunId, Vec<u8>) {
        let run = clean_run_of(mob_id);
        let mut document: serde_json::Value =
            serde_json::from_slice(&encode_json(&run).unwrap()).unwrap();
        document["status"] = serde_json::json!("a-status-this-build-does-not-know");
        (run.run_id, serde_json::to_vec(&document).unwrap())
    }

    /// One run table holds the runs of two mobs, and one record of the first
    /// mob cannot be read. The second mob's list answers its own run. The
    /// first mob's list fails, as it did, and names the record.
    #[tokio::test]
    async fn a_run_record_that_cannot_be_read_fails_only_its_own_mobs_list() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path).unwrap().run_store();
        let orchard = MobId::from("orchard");
        let harbor = MobId::from("harbor");

        store.create_run(clean_run_of(&orchard)).await.unwrap();
        let harbor_run = clean_run_of(&harbor);
        let harbor_run_id = harbor_run.run_id.clone();
        store.create_run(harbor_run).await.unwrap();
        let (unreadable, document) = run_record_with_unknown_status(&orchard);
        plant_run_record(&path, &unreadable, &document);

        for flow in [None, Some(FlowId::from("flow-a"))] {
            let listed = store
                .list_runs(&harbor, flow.as_ref())
                .await
                .expect("a mob's list reads its own run records and no other mob's");
            assert_eq!(
                listed.iter().map(|run| &run.run_id).collect::<Vec<_>>(),
                vec![&harbor_run_id],
                "the other mob's list answers its one run"
            );
        }

        // Every list of the mob the record belongs to fails, whichever flow
        // it asks for: the record may be a run of that flow.
        for flow in [
            None,
            Some(FlowId::from("flow-a")),
            Some(FlowId::from("flow-b")),
        ] {
            let error = store
                .list_runs(&orchard, flow.as_ref())
                .await
                .expect_err("a mob's list fails on a run record of its own that cannot be read");
            assert!(
                matches!(error, MobStoreError::Serialization(_)),
                "{error:?}"
            );
            let text = error.to_string();
            assert!(
                text.contains(&unreadable.to_string()) && text.contains("orchard"),
                "the failure names the run record and its mob: {text}"
            );
        }
    }

    /// A run record that does not say which mob it belongs to may be a run of
    /// the mob that asks, so no list leaves it out: every list fails, as it
    /// did, and names the record.
    #[tokio::test]
    async fn a_run_record_whose_mob_cannot_be_read_fails_every_list_and_is_named() {
        let orchard = MobId::from("orchard");
        let harbor = MobId::from("harbor");
        let whole = encode_json(&clean_run_of(&orchard)).unwrap();
        let cut_off = whole[..whole.len() / 2].to_vec();
        let without_a_mob = serde_json::to_vec(&serde_json::json!({"flow_id": "flow-a"})).unwrap();

        for (case, document) in [("cut off", cut_off), ("without a mob", without_a_mob)] {
            let (_dir, path) = temp_db_path();
            let store = SqliteMobStores::open(&path).unwrap().run_store();
            store.create_run(clean_run_of(&orchard)).await.unwrap();
            store.create_run(clean_run_of(&harbor)).await.unwrap();
            let unattributed = RunId::new();
            plant_run_record(&path, &unattributed, &document);

            for mob in [&orchard, &harbor] {
                let error = store
                    .list_runs(mob, None)
                    .await
                    .expect_err("no list leaves out a run record that names no mob");
                assert!(
                    matches!(error, MobStoreError::Serialization(_)),
                    "{case}: {error:?}"
                );
                assert!(
                    error.to_string().contains(&unattributed.to_string()),
                    "{case}: the failure names the run record: {error}"
                );
            }
        }
    }

    #[tokio::test]
    async fn test_sqlite_terminal_snapshot_and_event_commit_atomically() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        let store = stores.run_store();
        let events = stores.event_store();

        let run = sample_run(MobRunStatus::Running);
        let run_id = run.run_id.clone();
        let expected_flow_state = run.flow_state.clone();
        let (completed_flow_state, completed_authority_input) = run
            .flow_run_command_projection_for_test(
                crate::run::MobMachineFlowRunCommand::TerminalizeCompleted(
                    crate::run::flow_run::inputs::TerminalizeCompleted {},
                ),
            )
            .expect("project completed run state");
        store.create_run(run).await.unwrap();

        let stored = store
            .cas_run_snapshot_and_append_terminal_event_with_authority(
                &run_id,
                MobRunStatus::Running,
                &expected_flow_state,
                MobRunStatus::Completed,
                &completed_flow_state,
                vec![completed_authority_input.clone()],
                &events,
                crate::event::NewMobEvent {
                    mob_id: MobId::from("mob"),
                    timestamp: None,
                    kind: crate::event::MobEventKind::FlowCompleted {
                        run_id: run_id.clone(),
                        flow_id: FlowId::from("flow-a"),
                        structured_output: None,
                    },
                },
            )
            .await
            .expect("atomic terminal commit");
        assert!(stored.is_some(), "winning CAS must commit the event");

        // Both sides committed: run is terminal AND the terminal event exists.
        let run = store.get_run(&run_id).await.unwrap().unwrap();
        assert_eq!(run.status, MobRunStatus::Completed);
        assert!(run.completed_at.is_some());
        let replayed = events.replay_all().await.unwrap();
        assert!(replayed.iter().any(|event| matches!(
            &event.kind,
            crate::event::MobEventKind::FlowCompleted { run_id: event_run, .. } if event_run == &run_id
        )));

        // A second (stale) attempt loses the CAS and appends NOTHING — the
        // terminal event cannot exist twice or without its snapshot.
        let lost = store
            .cas_run_snapshot_and_append_terminal_event_with_authority(
                &run_id,
                MobRunStatus::Running,
                &expected_flow_state,
                MobRunStatus::Completed,
                &completed_flow_state,
                vec![completed_authority_input],
                &events,
                crate::event::NewMobEvent {
                    mob_id: MobId::from("mob"),
                    timestamp: None,
                    kind: crate::event::MobEventKind::FlowCompleted {
                        run_id: run_id.clone(),
                        flow_id: FlowId::from("flow-a"),
                        structured_output: None,
                    },
                },
            )
            .await
            .expect("lost CAS is not an error");
        assert!(lost.is_none());
        assert_eq!(
            events.replay_all().await.unwrap().len(),
            1,
            "a lost CAS must not append a terminal event"
        );
    }

    #[tokio::test]
    async fn test_sqlite_spec_store_revision_conflict() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path).unwrap().spec_store();
        let definition = sample_definition();

        let revision = store
            .put_spec(&MobId::from("mob"), &definition, None)
            .await
            .unwrap();
        assert_eq!(revision, 1);

        let conflict = store
            .put_spec(&MobId::from("mob"), &definition, Some(0))
            .await
            .expect_err("revision conflict expected");
        assert!(matches!(
            conflict,
            MobStoreError::SpecRevisionConflict { .. }
        ));

        let loaded = store.get_spec(&MobId::from("mob")).await.unwrap();
        assert!(loaded.is_some());
    }

    #[tokio::test]
    async fn test_sqlite_member_operator_request_ledger_survives_reopen_and_replays_terminal() {
        use meerkat_contracts::wire::supervisor_bridge::{
            MemberOperatorOp, MemberOperatorOutcome, MemberOperatorReply, WireOpaqueJson,
        };

        let (_dir, path) = temp_db_path();
        let mob_id = MobId::from("mob-upcall-ledger");
        let op = MemberOperatorOp::MobRunFlow {
            flow_id: "release".to_string(),
            params: None,
        };
        let pending = MobMemberOperatorRequestRecord::pending(
            MobMemberOperatorRequestKey::new(
                "worker-1",
                u64::MAX - 1,
                u64::MAX,
                "host-a",
                u64::MAX - 2,
                "member-session-a",
                "req-reopen-1",
            ),
            crate::store::member_operator_op_digest(&op).expect("operation digest"),
        );

        {
            let store = SqliteMobStores::open(&path)
                .expect("open initial store")
                .runtime_metadata_store();
            assert_eq!(
                store
                    .begin_member_operator_request(&mob_id, &pending)
                    .await
                    .expect("persist Pending"),
                MobMemberOperatorRequestBegin::Started
            );
        }

        let terminal_reply = MemberOperatorReply {
            request_id: pending.request_id.clone(),
            outcome: MemberOperatorOutcome::Completed {
                result: WireOpaqueJson::from_value(&serde_json::json!({"ok": true})),
            },
        };
        let terminal = pending
            .terminal(terminal_reply.clone())
            .expect("legal terminal transition");
        {
            let reopened = SqliteMobStores::open(&path)
                .expect("reopen after Pending")
                .runtime_metadata_store();
            assert_eq!(
                reopened
                    .load_member_operator_request(&mob_id, &pending.key())
                    .await
                    .expect("load reopened Pending"),
                Some(pending.clone())
            );
            assert!(
                reopened
                    .compare_and_put_member_operator_request(&mob_id, &pending, &terminal)
                    .await
                    .expect("terminal CAS")
            );
        }

        let reopened = SqliteMobStores::open(&path)
            .expect("reopen after Terminal")
            .runtime_metadata_store();
        let loaded = reopened
            .load_member_operator_request(&mob_id, &pending.key())
            .await
            .expect("load reopened Terminal")
            .expect("terminal row survives");
        assert_eq!(loaded, terminal);
        assert_eq!(loaded.terminal_reply(), Some(&terminal_reply));
        assert_eq!(
            reopened
                .list_member_operator_requests(&mob_id)
                .await
                .expect("list full-domain terminal row"),
            vec![terminal.clone()]
        );
        assert_eq!(
            reopened
                .begin_member_operator_request(&mob_id, &pending)
                .await
                .expect("duplicate begin reads terminal"),
            MobMemberOperatorRequestBegin::Existing(loaded)
        );
    }

    #[tokio::test]
    async fn sqlite_member_operator_request_key_separates_host_generation_and_member_session() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path)
            .expect("open execution-fence key store")
            .runtime_metadata_store();
        let mob_id = MobId::from("sqlite-operator-execution-fence-key");
        let base = MobMemberOperatorRequestRecord::pending(
            MobMemberOperatorRequestKey::new(
                "member-a",
                7,
                11,
                "host-a",
                1,
                "member-session-a",
                "same-request-id",
            ),
            "0".repeat(64),
        );
        let mut host_generation_two = base.clone();
        host_generation_two.host_binding_generation = 2;
        let mut replacement_session = host_generation_two.clone();
        replacement_session.member_session_id = "member-session-b".to_string();

        for record in [&base, &host_generation_two, &replacement_session] {
            assert_eq!(
                store
                    .begin_member_operator_request(&mob_id, record)
                    .await
                    .expect("insert exact SQLite execution-fence key"),
                MobMemberOperatorRequestBegin::Started,
            );
        }
        assert!(matches!(
            store
                .begin_member_operator_request(&mob_id, &base)
                .await
                .expect("exact SQLite duplicate replays"),
            MobMemberOperatorRequestBegin::Existing(existing) if existing == base
        ));

        let reopened = SqliteMobStores::open(&path)
            .expect("reopen execution-fence key store")
            .runtime_metadata_store();
        for record in [&base, &host_generation_two, &replacement_session] {
            assert_eq!(
                reopened
                    .load_member_operator_request(&mob_id, &record.key())
                    .await
                    .expect("load exact SQLite execution-fence key"),
                Some(record.clone()),
            );
        }
        assert_eq!(
            reopened
                .list_member_operator_requests(&mob_id)
                .await
                .expect("list distinct SQLite execution-fence rows")
                .len(),
            3,
        );
    }

    #[tokio::test]
    async fn sqlite_refuses_unledgered_pre_execution_fence_shape_without_mutation() {
        let (_dir, path) = temp_db_path();
        {
            let conn = Connection::open(&path).expect("open legacy member-operator database");
            conn.execute_batch(
                "CREATE TABLE mob_runtime_member_operator_requests (
                     mob_id TEXT NOT NULL,
                     agent_identity TEXT NOT NULL,
                     generation BLOB NOT NULL,
                     fence_token BLOB NOT NULL,
                     request_id TEXT NOT NULL,
                     record_json BLOB NOT NULL,
                     PRIMARY KEY (
                         mob_id, agent_identity, generation, fence_token, request_id
                     )
                 );",
            )
            .expect("create pre-execution-fence ledger");
            conn.execute(
                "INSERT INTO mob_runtime_member_operator_requests
                 (mob_id, agent_identity, generation, fence_token, request_id, record_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    "legacy-mob",
                    "member-a",
                    u64_to_sql_key(7),
                    u64_to_sql_key(11),
                    "ambiguous-request",
                    b"{}".as_slice(),
                ],
            )
            .expect("seed ambiguous pre-fence row");
        }

        let err = match SqliteMobStores::open(&path) {
            Ok(_) => panic!("unledgered owned shape must be refused"),
            Err(error) => error,
        };
        assert!(
            err.to_string().contains("no ledger row"),
            "unexpected refusal: {err}"
        );

        let conn = Connection::open(&path).expect("inspect refused legacy schema");
        let row_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM mob_runtime_member_operator_requests",
                [],
                |row| row.get(0),
            )
            .expect("legacy row remains");
        assert_eq!(row_count, 1, "refusal mutated legacy rows");
        let mut statement = conn
            .prepare("PRAGMA table_info(mob_runtime_member_operator_requests)")
            .expect("prepare table-info inspection");
        let columns = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(1)?, row.get::<_, i64>(5)?))
            })
            .expect("read legacy table info")
            .map(|row| row.expect("read legacy column"))
            .collect::<std::collections::BTreeMap<_, _>>();
        assert!(!columns.contains_key("host_id"));
        assert!(!columns.contains_key("binding_generation"));
        assert!(!columns.contains_key("member_session_id"));
        assert_eq!(columns.get("request_id"), Some(&5));
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, MOB_DOMAIN.name).expect("ledger"),
            None
        );
    }

    #[tokio::test]
    async fn sqlite_refuses_unledgered_malformed_execution_fence_key_without_mutation() {
        let (_dir, path) = temp_db_path();
        {
            let conn = Connection::open(&path).expect("open malformed member-operator database");
            conn.execute_batch(
                "CREATE TABLE mob_runtime_member_operator_requests (
                     mob_id TEXT NOT NULL,
                     agent_identity TEXT NOT NULL,
                     generation BLOB NOT NULL,
                     fence_token BLOB NOT NULL,
                     host_id TEXT NOT NULL,
                     binding_generation BLOB NOT NULL,
                     member_session_id TEXT NOT NULL,
                     request_id TEXT NOT NULL,
                     record_json BLOB NOT NULL,
                     PRIMARY KEY (
                         mob_id, agent_identity, generation, fence_token, request_id
                     )
                 );",
            )
            .expect("create ledger whose fence columns are not key columns");
            conn.execute(
                "INSERT INTO mob_runtime_member_operator_requests
                 (mob_id, agent_identity, generation, fence_token, host_id,
                  binding_generation, member_session_id, request_id, record_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    "malformed-key-mob",
                    "member-a",
                    u64_to_sql_key(7),
                    u64_to_sql_key(11),
                    "host-a",
                    u64_to_sql_key(3),
                    "member-session-a",
                    "ambiguous-request",
                    b"{}".as_slice(),
                ],
            )
            .expect("seed row under malformed execution-fence key");
        }

        let err = match SqliteMobStores::open(&path) {
            Ok(_) => panic!("unledgered malformed key shape must be refused"),
            Err(error) => error,
        };
        assert!(
            err.to_string().contains("no ledger row"),
            "unexpected refusal: {err}"
        );

        let conn = Connection::open(&path).expect("inspect refused malformed schema");
        let row_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM mob_runtime_member_operator_requests",
                [],
                |row| row.get(0),
            )
            .expect("malformed-key row remains");
        assert_eq!(row_count, 1, "refusal mutated malformed-key rows");
        let mut statement = conn
            .prepare("PRAGMA table_info(mob_runtime_member_operator_requests)")
            .expect("prepare malformed table-info inspection");
        let primary_key = statement
            .query_map([], |row| {
                Ok((row.get::<_, i64>(5)?, row.get::<_, String>(1)?))
            })
            .expect("read malformed table info")
            .map(|row| row.expect("read malformed column"))
            .filter(|(position, _)| *position > 0)
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            primary_key.into_values().collect::<Vec<_>>(),
            vec![
                "mob_id",
                "agent_identity",
                "generation",
                "fence_token",
                "request_id",
            ],
        );
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, MOB_DOMAIN.name).expect("ledger"),
            None
        );
    }

    #[test]
    fn sqlite_u64_blob_keys_round_trip_and_sort_the_full_domain() {
        let (_dir, path) = temp_db_path();
        let conn = open_connection(&path).expect("open full-domain key store");
        let expected = [1, i64::MAX as u64, i64::MAX as u64 + 1, u64::MAX];
        for value in expected {
            conn.execute(
                "INSERT INTO mob_run_remote_turn_intents \
                 (run_id, dispatch_sequence, intent_json) VALUES (?1, ?2, ?3)",
                params!["full-domain-run", u64_to_sql_key(value), Vec::<u8>::new()],
            )
            .expect("insert full-domain dispatch key");
        }
        let mut statement = conn
            .prepare(
                "SELECT dispatch_sequence FROM mob_run_remote_turn_intents \
                 WHERE run_id = ?1 ORDER BY dispatch_sequence ASC",
            )
            .expect("prepare ordered full-domain key query");
        let rows = statement
            .query_map(params!["full-domain-run"], |row| row.get::<_, Vec<u8>>(0))
            .expect("query full-domain keys");
        let actual = rows
            .map(|row| {
                let key = row.expect("read full-domain key");
                sql_key_to_u64(&key, "test dispatch sequence").expect("decode full-domain key")
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn test_sqlite_member_operator_incarnation_quota_is_atomic_and_replays_at_ceiling() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).expect("open SQLite quota store");
        let mob_id = MobId::from("operator-incarnation-quota");
        let oversized = MobMemberOperatorRequestRecord::pending(
            MobMemberOperatorRequestKey::new(
                "member-a",
                1,
                1,
                "host-a",
                1,
                "member-session-a",
                "x".repeat(crate::store::MEMBER_OPERATOR_REQUEST_ID_MAX_BYTES + 1),
            ),
            "0".repeat(64),
        );
        assert!(
            stores
                .runtime_metadata_store()
                .begin_member_operator_request(&mob_id, &oversized)
                .await
                .is_err(),
            "SQLite must reject oversized untrusted idempotency keys before persistence"
        );
        assert_eq!(operator_request_count(&path, &mob_id), 0);
        let seed = (0..crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION - 1)
            .map(|sequence| operator_request("member-a", 1, sequence))
            .collect::<Vec<_>>();
        seed_operator_requests(&path, &mob_id, &seed);

        let candidate_a = operator_request(
            "member-a",
            1,
            crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION - 1,
        );
        let candidate_b = operator_request(
            "member-a",
            1,
            crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION,
        );
        let store_a = stores.runtime_metadata_store();
        let store_b = stores.runtime_metadata_store();
        let (result_a, result_b) = tokio::join!(
            store_a.begin_member_operator_request(&mob_id, &candidate_a),
            store_b.begin_member_operator_request(&mob_id, &candidate_b),
        );

        assert_eq!(
            [&result_a, &result_b]
                .into_iter()
                .filter(|result| matches!(result, Ok(MobMemberOperatorRequestBegin::Started)))
                .count(),
            1,
            "BEGIN IMMEDIATE must serialize the count+insert so only one contender owns execution"
        );
        assert_eq!(
            [&result_a, &result_b]
                .into_iter()
                .filter(|result| matches!(result, Err(MobStoreError::WriteFailed(_))))
                .count(),
            1,
            "the serialized loser must observe the committed ceiling and fail closed"
        );
        assert_eq!(
            operator_request_count(&path, &mob_id),
            crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION,
            "concurrent begins must not oversubscribe the incarnation ceiling"
        );

        let winner = if matches!(result_a, Ok(MobMemberOperatorRequestBegin::Started)) {
            &candidate_a
        } else {
            &candidate_b
        };
        assert_eq!(
            stores
                .runtime_metadata_store()
                .begin_member_operator_request(&mob_id, winner)
                .await
                .expect("the winning key must replay at the ceiling"),
            MobMemberOperatorRequestBegin::Existing(winner.clone()),
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn test_sqlite_member_operator_global_quota_is_atomic_and_replays_at_ceiling() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).expect("open SQLite quota store");
        let mob_id = MobId::from("operator-global-quota");
        let seed = (0..crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_MOB - 1)
            .map(|sequence| {
                let incarnation =
                    sequence / crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION;
                let request = sequence % crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION;
                operator_request(&format!("member-{incarnation}"), 1, request)
            })
            .collect::<Vec<_>>();
        seed_operator_requests(&path, &mob_id, &seed);

        let candidate_a = operator_request("member-overflow-a", 1, 0);
        let candidate_b = operator_request("member-overflow-b", 1, 0);
        let store_a = stores.runtime_metadata_store();
        let store_b = stores.runtime_metadata_store();
        let (result_a, result_b) = tokio::join!(
            store_a.begin_member_operator_request(&mob_id, &candidate_a),
            store_b.begin_member_operator_request(&mob_id, &candidate_b),
        );

        assert_eq!(
            [&result_a, &result_b]
                .into_iter()
                .filter(|result| matches!(result, Ok(MobMemberOperatorRequestBegin::Started)))
                .count(),
            1,
            "only one concurrent contender may claim the final per-mob slot"
        );
        assert_eq!(
            [&result_a, &result_b]
                .into_iter()
                .filter(|result| matches!(result, Err(MobStoreError::WriteFailed(_))))
                .count(),
            1,
            "the other contender must observe the committed global ceiling"
        );
        assert_eq!(
            operator_request_count(&path, &mob_id),
            crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_MOB,
            "concurrent begins must not oversubscribe the per-mob ceiling"
        );

        let winner = if matches!(result_a, Ok(MobMemberOperatorRequestBegin::Started)) {
            &candidate_a
        } else {
            &candidate_b
        };
        assert_eq!(
            stores
                .runtime_metadata_store()
                .begin_member_operator_request(&mob_id, winner)
                .await
                .expect("the globally winning key must replay at the ceiling"),
            MobMemberOperatorRequestBegin::Existing(winner.clone()),
        );
    }

    #[tokio::test]
    async fn sqlite_recovery_prune_frees_stale_global_capacity_and_preserves_current_rows() {
        use meerkat_contracts::wire::supervisor_bridge::{
            MemberOperatorOutcome, MemberOperatorReply, WireOpaqueJson,
        };

        let (_dir, path) = temp_db_path();
        let mob_id = MobId::from("sqlite-operator-recovery-prune");
        let current = (0..crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION)
            .map(|sequence| operator_request("member-current", 1, sequence));
        let stale = (0..3).flat_map(|incarnation| {
            (0..crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION).map(move |sequence| {
                operator_request(&format!("member-stale-{incarnation}"), 1, sequence)
            })
        });
        let rows = current.chain(stale).collect::<Vec<_>>();
        seed_operator_requests(&path, &mob_id, &rows);

        let current_pending = operator_request("member-current", 1, 0);
        let current_terminal = current_pending
            .terminal(MemberOperatorReply {
                request_id: current_pending.request_id.clone(),
                outcome: MemberOperatorOutcome::Completed {
                    result: WireOpaqueJson::from_value(&serde_json::json!({"ok": true})),
                },
            })
            .expect("terminalize current SQLite replay row");
        {
            let store = SqliteMobStores::open(&path)
                .expect("open before simulated crash")
                .runtime_metadata_store();
            assert!(
                store
                    .compare_and_put_member_operator_request(
                        &mob_id,
                        &current_pending,
                        &current_terminal,
                    )
                    .await
                    .expect("persist current SQLite terminal")
            );
            assert!(
                store
                    .begin_member_operator_request(&mob_id, &operator_request("member-new", 1, 0),)
                    .await
                    .is_err(),
                "the recovered store starts at the global fail-closed ceiling"
            );
        }

        let recovered = SqliteMobStores::open(&path)
            .expect("reopen after simulated crash")
            .runtime_metadata_store();
        let authority = MobMemberOperatorPruneAuthority::from_actor_current_residencies(
            std::collections::BTreeSet::from([
                crate::store::MobMemberOperatorResidency {
                    agent_identity: "member-current".to_string(),
                    generation: 1,
                    fence_token: 1,
                    host_id: "host-a".to_string(),
                    host_binding_generation: 1,
                    member_session_id: "member-session-a".to_string(),
                },
                crate::store::MobMemberOperatorResidency {
                    agent_identity: "member-new".to_string(),
                    generation: 1,
                    fence_token: 1,
                    host_id: "host-a".to_string(),
                    host_binding_generation: 1,
                    member_session_id: "member-session-a".to_string(),
                },
            ]),
        );
        assert_eq!(
            recovered
                .prune_stale_member_operator_requests(&mob_id, &authority)
                .await
                .expect("recovered actor-authorized SQLite prune"),
            3 * crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION as u64,
        );
        assert_eq!(
            recovered
                .begin_member_operator_request(&mob_id, &current_pending)
                .await
                .expect("current SQLite terminal still replays"),
            MobMemberOperatorRequestBegin::Existing(current_terminal),
        );
        assert!(
            recovered
                .begin_member_operator_request(
                    &mob_id,
                    &operator_request(
                        "member-current",
                        1,
                        crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION,
                    ),
                )
                .await
                .is_err(),
            "recovery pruning must preserve the current incarnation ceiling"
        );
        assert_eq!(
            recovered
                .begin_member_operator_request(&mob_id, &operator_request("member-new", 1, 0))
                .await
                .expect("recovery pruning frees global SQLite capacity"),
            MobMemberOperatorRequestBegin::Started,
        );
    }

    #[tokio::test]
    async fn test_sqlite_runtime_metadata_store_roundtrips_supervisor_and_overlay_records() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path)
            .unwrap()
            .runtime_metadata_store();
        let mob_id = MobId::from("mob");
        let supervisor = SupervisorAuthorityRecord::generate(default_bridge_protocol_version());
        let supervisor_authority =
            crate::store::supervisor_authority_persistence_authority_for_record(&supervisor)
                .unwrap();
        let overlay = ExternalBindingOverlayRecord {
            agent_identity: AgentIdentity::from("worker-1"),
            generation: Generation::new(2),
            fence_token: None,
            direct_member_incarnation: None,
            direct_member_fence: None,
            normalized_member_ref: Some(MemberRef::BackendPeer {
                peer_id: "peer-worker-1".to_string(),
                address: "tcp://worker-1".to_string(),
                bootstrap_token: None,
                session_id: None,
                pubkey: [7u8; 32],
            }),
            bootstrap_token: None,
            status: ExternalBindingOverlayStatus::Normalized,
            updated_at: Utc::now(),
        };

        store
            .put_supervisor_authority(&mob_id, &supervisor, &supervisor_authority)
            .await
            .unwrap();
        let loaded_supervisor = store
            .load_supervisor_authority(&mob_id)
            .await
            .unwrap()
            .expect("supervisor should persist");
        assert_eq!(loaded_supervisor, supervisor);

        assert!(
            store
                .put_external_binding_overlay_if_absent(&mob_id, &overlay)
                .await
                .unwrap(),
            "first overlay insert should win"
        );
        assert!(
            !store
                .put_external_binding_overlay_if_absent(&mob_id, &overlay)
                .await
                .unwrap(),
            "duplicate overlay insert should be ignored"
        );

        let overlays = store.list_external_binding_overlays(&mob_id).await.unwrap();
        assert_eq!(overlays, vec![overlay.clone()]);

        let failed_overlay = ExternalBindingOverlayRecord {
            status: ExternalBindingOverlayStatus::Failed {
                reason: "normalization failed".to_string(),
            },
            normalized_member_ref: None,
            updated_at: Utc::now(),
            ..overlay
        };
        store
            .upsert_external_binding_overlay(&mob_id, &failed_overlay)
            .await
            .unwrap();
        let overlays = store.list_external_binding_overlays(&mob_id).await.unwrap();
        assert_eq!(overlays, vec![failed_overlay]);

        store
            .delete_external_binding_overlays(&mob_id)
            .await
            .unwrap();
        assert!(
            store
                .list_external_binding_overlays(&mob_id)
                .await
                .unwrap()
                .is_empty(),
            "overlay delete should clear all records for the mob"
        );

        let delete_authority =
            crate::store::supervisor_authority_deletion_authority_for_record(&supervisor).unwrap();
        assert!(
            store
                .delete_supervisor_authority(&mob_id, &supervisor, &delete_authority)
                .await
                .unwrap()
        );
        assert!(
            store
                .load_supervisor_authority(&mob_id)
                .await
                .unwrap()
                .is_none(),
            "supervisor delete should remove the stored record"
        );
    }

    #[tokio::test]
    async fn test_sqlite_runtime_metadata_store_put_supervisor_if_absent_preserves_existing_record()
    {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path)
            .unwrap()
            .runtime_metadata_store();
        let mob_id = MobId::from("mob");
        let first = SupervisorAuthorityRecord::generate(default_bridge_protocol_version());
        let second = SupervisorAuthorityRecord::generate(default_bridge_protocol_version());
        let first_authority =
            crate::store::supervisor_authority_persistence_authority_for_record(&first).unwrap();
        let second_authority =
            crate::store::supervisor_authority_persistence_authority_for_record(&second).unwrap();

        assert!(
            store
                .put_supervisor_authority_if_absent(&mob_id, &first, &first_authority)
                .await
                .unwrap()
        );
        assert!(
            !store
                .put_supervisor_authority_if_absent(&mob_id, &second, &second_authority)
                .await
                .unwrap()
        );
        assert_eq!(
            store.load_supervisor_authority(&mob_id).await.unwrap(),
            Some(first)
        );
    }

    #[tokio::test]
    async fn test_sqlite_runtime_metadata_store_compare_and_put_supervisor_authority() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path)
            .unwrap()
            .runtime_metadata_store();
        let mob_id = MobId::from("mob-cas");
        let first = SupervisorAuthorityRecord::generate(default_bridge_protocol_version());
        let second = SupervisorAuthorityRecord::generate(default_bridge_protocol_version());
        let third = SupervisorAuthorityRecord::generate(default_bridge_protocol_version());
        let first_authority =
            crate::store::supervisor_authority_persistence_authority_for_record(&first).unwrap();
        let second_authority =
            crate::store::supervisor_authority_persistence_authority_for_record(&second).unwrap();
        let third_authority =
            crate::store::supervisor_authority_persistence_authority_for_record(&third).unwrap();

        store
            .put_supervisor_authority(&mob_id, &first, &first_authority)
            .await
            .unwrap();
        assert!(
            !store
                .compare_and_put_supervisor_authority(&mob_id, &second, &third, &third_authority)
                .await
                .unwrap(),
            "mismatched expected authority must not update"
        );
        assert_eq!(
            store.load_supervisor_authority(&mob_id).await.unwrap(),
            Some(first.clone())
        );
        assert!(
            store
                .compare_and_put_supervisor_authority(&mob_id, &first, &second, &second_authority)
                .await
                .unwrap(),
            "matching expected authority should update"
        );
        assert_eq!(
            store.load_supervisor_authority(&mob_id).await.unwrap(),
            Some(second)
        );
    }

    #[tokio::test]
    async fn test_sqlite_runtime_metadata_store_roundtrips_mob_host_authority_records() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path)
            .unwrap()
            .runtime_metadata_store();
        let mob_id = MobId::from("mob-hosts");
        let other_mob = MobId::from("mob-other");
        let host_b = crate::store::sample_mob_host_authority_record("host-peer-b", 1);
        let host_c = crate::store::sample_mob_host_authority_record("host-peer-c", 2);
        let host_b_authority =
            crate::store::mob_host_authority_persistence_authority_for_record(&host_b).unwrap();
        let host_c_authority =
            crate::store::mob_host_authority_persistence_authority_for_record(&host_c).unwrap();

        assert!(
            store
                .put_mob_host_authority_if_absent(&mob_id, &host_b, &host_b_authority)
                .await
                .unwrap()
        );
        assert!(
            !store
                .put_mob_host_authority_if_absent(&mob_id, &host_b, &host_b_authority)
                .await
                .unwrap(),
            "duplicate (mob, host) insert must be ignored"
        );
        store
            .put_mob_host_authority(&mob_id, &host_c, &host_c_authority)
            .await
            .unwrap();
        store
            .put_mob_host_authority(&other_mob, &host_b, &host_b_authority)
            .await
            .unwrap();

        assert_eq!(
            store
                .load_mob_host_authority(&mob_id, "host-peer-b")
                .await
                .unwrap(),
            Some(host_b.clone())
        );
        assert_eq!(
            store.list_mob_host_authorities(&mob_id).await.unwrap(),
            vec![host_b.clone(), host_c.clone()],
            "listing is mob-scoped and host-id ordered"
        );

        // Rebind CAS to the next epoch under a rebind-witnessed authority.
        let host_b_rebound = MobHostAuthorityRecord {
            authority_epoch: 2,
            live_endpoint: None,
            ..host_b.clone()
        };
        let rebound_authority =
            crate::store::mob_host_authority_persistence_authority_for_record(&host_b_rebound)
                .unwrap();
        assert!(
            !store
                .compare_and_put_mob_host_authority(
                    &mob_id,
                    &host_b_rebound,
                    &host_b_rebound,
                    &rebound_authority
                )
                .await
                .unwrap(),
            "mismatched expected record must not update"
        );
        assert!(
            store
                .compare_and_put_mob_host_authority(
                    &mob_id,
                    &host_b,
                    &host_b_rebound,
                    &rebound_authority
                )
                .await
                .unwrap()
        );

        // Durable across reopen (the controlling-restart fact FLAG-3 exists
        // for).
        drop(store);
        let reopened = SqliteMobStores::open(&path)
            .unwrap()
            .runtime_metadata_store();
        assert_eq!(
            reopened.list_mob_host_authorities(&mob_id).await.unwrap(),
            vec![host_b_rebound.clone(), host_c],
            "host bindings must survive a store reopen"
        );

        // Revoke: delete requires the exact expected record + revoke
        // witness; the other mob's row survives, as each mob's rows are
        // isolated.
        let deletion =
            crate::store::mob_host_authority_deletion_authority_for_record(&host_b_rebound)
                .unwrap();
        reopened
            .put_mob_host_binding_generation_highwater(&mob_id, &host_b_rebound, &deletion)
            .await
            .unwrap();
        assert!(
            !reopened
                .delete_mob_host_authority(&mob_id, &host_b, &deletion)
                .await
                .unwrap(),
            "stale expected record must not delete"
        );
        assert!(
            reopened
                .delete_mob_host_authority(&mob_id, &host_b_rebound, &deletion)
                .await
                .unwrap()
        );
        assert!(
            reopened
                .load_mob_host_authority(&mob_id, "host-peer-b")
                .await
                .unwrap()
                .is_none()
        );
        drop(reopened);
        let reopened = SqliteMobStores::open(&path)
            .unwrap()
            .runtime_metadata_store();
        assert_eq!(
            reopened
                .list_mob_host_binding_generation_highwaters(&mob_id)
                .await
                .unwrap(),
            vec![("host-peer-b".to_string(), host_b_rebound.binding_generation)],
            "the generation tombstone survives both active-row deletion and reopen",
        );
        assert_eq!(
            reopened
                .list_mob_host_authorities(&other_mob)
                .await
                .unwrap(),
            vec![host_b],
            "another mob's binding for the same host must survive"
        );
    }

    #[tokio::test]
    async fn test_sqlite_stores_share_single_database_path() {
        let (_dir, path) = temp_db_path();
        let shared = SqliteMobStores::open(&path).unwrap();
        let events = shared.event_store();
        let runs = shared.run_store();
        let specs = shared.spec_store();

        events
            .append(NewMobEvent {
                mob_id: MobId::from("mob"),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .unwrap();

        let run = sample_run(MobRunStatus::Pending);
        let run_id = run.run_id.clone();
        runs.create_run(run).await.unwrap();
        let fetched_run = runs.get_run(&run_id).await.unwrap();
        assert!(fetched_run.is_some(), "run store should share same db path");

        let definition = sample_definition();
        let revision = specs
            .put_spec(&MobId::from("mob"), &definition, None)
            .await
            .unwrap();
        assert_eq!(revision, 1);
        assert_eq!(events.replay_all().await.unwrap().len(), 1);
    }

    #[tokio::test]
    #[ignore] // integration_real: large keyset stress test
    async fn integration_real_sqlite_event_store_clear_and_prune_large_keyset() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path).unwrap().event_store();
        let now = Utc::now();

        for i in 0..2_000 {
            store
                .append(NewMobEvent {
                    mob_id: MobId::from("mob"),
                    timestamp: Some(now - chrono::Duration::minutes((i % 10) as i64)),
                    kind: MobEventKind::MobCompleted,
                })
                .await
                .unwrap();
        }

        let removed = store
            .prune(now - chrono::Duration::minutes(5))
            .await
            .unwrap();
        assert!(removed > 0, "expected stale events to be pruned");

        store.clear().await.unwrap();
        let replayed = store.replay_all().await.unwrap();
        assert!(
            replayed.is_empty(),
            "clear should remove all persisted events"
        );
    }

    /// Regression test: durable persistence must allow
    /// reopening the same database path after drop within the same process.
    /// SQLite WAL mode does not have this limitation.
    #[tokio::test]
    async fn test_sqlite_reopen_after_drop_same_path() {
        let (_dir, path) = temp_db_path();

        // First open: write data
        {
            let stores = SqliteMobStores::open(&path).unwrap();
            let events = stores.event_store();
            events
                .append(NewMobEvent {
                    mob_id: MobId::from("mob"),
                    timestamp: None,
                    kind: MobEventKind::MobCompleted,
                })
                .await
                .unwrap();
            // stores + events dropped here
        }

        // Second open: must succeed and see prior data
        {
            let stores = SqliteMobStores::open(&path).unwrap();
            let events = stores.event_store();
            let all = events.replay_all().await.unwrap();
            assert_eq!(all.len(), 1, "data from first open must survive reopen");
        }
    }

    // -----------------------------------------------------------------------
    // RealmProfileStore contract tests (SQLite)
    // -----------------------------------------------------------------------

    use crate::store::realm_profile::contract_tests;

    fn sqlite_realm_profile_store() -> (tempfile::TempDir, SqliteRealmProfileStore) {
        let (dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).unwrap();
        (dir, stores.realm_profile_store())
    }

    use crate::store::forked_participant::contract_tests as forked_participant_contract;
    use crate::store::temporary_council::contract_tests as temporary_council_contract;

    #[tokio::test]
    async fn callback_claim_verifier_is_recorded_once_and_survives_reopen() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path)
            .unwrap()
            .runtime_metadata_store();
        let (mob_id, kept) =
            crate::store::callback_claim_verifier_contract::recorded_once_and_kept(&store).await;
        drop(store);
        let reopened = SqliteMobStores::open(&path)
            .unwrap()
            .runtime_metadata_store();
        assert_eq!(
            reopened
                .load_callback_claim_verifier(&mob_id)
                .await
                .unwrap(),
            Some(kept)
        );
    }

    #[tokio::test]
    async fn callback_claim_verifier_is_deleted_and_recorded_anew() {
        let (_dir, path) = temp_db_path();
        let store = SqliteMobStores::open(&path)
            .unwrap()
            .runtime_metadata_store();
        crate::store::callback_claim_verifier_contract::deleted_and_recorded_anew(&store).await;
    }

    // --- Temporary council orchestration store conformance ---

    fn sqlite_temporary_council_store() -> (tempfile::TempDir, SqliteTemporaryCouncilStore) {
        let (dir, path) = temp_db_path();
        // The realm custody database is shared with capability custody: open
        // it through the same bundle opener so the ledger runs once.
        let _stores = SqliteMobStores::open(&path).expect("open");
        let store = SqliteTemporaryCouncilStore::open(&path).expect("open council store");
        (dir, store)
    }

    #[tokio::test]
    async fn temporary_council_insert_and_load() {
        let (_dir, store) = sqlite_temporary_council_store();
        temporary_council_contract::insert_and_load(&store).await;
    }

    #[tokio::test]
    async fn temporary_council_duplicate_council_id_loses() {
        let (_dir, store) = sqlite_temporary_council_store();
        temporary_council_contract::duplicate_council_id_loses(&store).await;
    }

    #[tokio::test]
    async fn temporary_council_commit_is_compare_and_swap() {
        let (_dir, store) = sqlite_temporary_council_store();
        temporary_council_contract::commit_is_compare_and_swap(&store).await;
    }

    #[tokio::test]
    async fn temporary_council_unfinished_listing_tracks_settlement() {
        let (_dir, store) = sqlite_temporary_council_store();
        temporary_council_contract::unfinished_listing_tracks_settlement(&store).await;
    }

    #[tokio::test]
    async fn temporary_council_convener_survives_insert_load_and_commit() {
        let (_dir, store) = sqlite_temporary_council_store();
        temporary_council_contract::convener_survives_insert_load_and_commit(&store).await;
    }

    /// A council store operation whose blocking work reaches the store's
    /// door after the store's directory was removed answers an error and
    /// creates nothing: no directory, no database. Nothing waits for that
    /// work once its caller was cancelled (a sweep a host's stand-down
    /// aborts), so it can reach the door after the host removed the
    /// directory. Through a creating door it made the directory again, with
    /// an empty council store in it.
    #[tokio::test]
    async fn a_council_store_operation_after_the_stores_removal_creates_nothing() {
        for operation in ["insert_new", "load", "commit", "list_all"] {
            let dir = tempfile::tempdir().expect("tempdir");
            let state_dir = dir.path().join("state");
            let path = state_dir.join("council.sqlite3");
            let store = SqliteTemporaryCouncilStore::open(&path).expect("open council store");
            let record = temporary_council_contract::record("after-removal");
            // Dropping the hold releases the door on every way out of this
            // row: the runtime's shutdown waits for blocking work.
            let mut held = store_open_hold::arm(&path);
            let work = tokio::spawn(async move {
                match operation {
                    "insert_new" => store.insert_new(&record).await.map(|_| ()),
                    "load" => store.load(&record.council_id).await.map(|_| ()),
                    "commit" => store.commit(&record).await.map(|_| ()),
                    _ => store.list_all().await.map(|_| ()),
                }
            });
            assert!(
                tokio::time::timeout(OBSERVER_HANG_GUARD, held.reached())
                    .await
                    .expect("the operation reaches its door within the hang guard"),
                "{operation}: held before its open"
            );
            std::fs::remove_dir_all(&state_dir).expect("remove the store's directory");
            held.release();
            let answer = tokio::time::timeout(OBSERVER_HANG_GUARD, work)
                .await
                .expect("the released operation returns within the hang guard")
                .expect("the operation's task ends");
            assert_eq!(
                (answer.is_err(), state_dir.exists()),
                (true, false),
                "{operation} after the removal answered {answer:?}"
            );
        }
    }

    /// The same with the store's files removed and its directory left
    /// standing: the operation answers an error and the directory stays
    /// empty. A door's operation guard plants the fence lock file beside
    /// the database; the door that never creates must not leave that file
    /// for a database that is gone.
    #[tokio::test]
    async fn a_council_store_operation_after_the_files_removal_leaves_the_directory_empty() {
        for operation in ["insert_new", "load", "commit", "list_all"] {
            let dir = tempfile::tempdir().expect("tempdir");
            let state_dir = dir.path().join("state");
            let path = state_dir.join("council.sqlite3");
            let store = SqliteTemporaryCouncilStore::open(&path).expect("open council store");
            let record = temporary_council_contract::record("after-removal");
            // Dropping the hold releases the door on every way out of this
            // row: the runtime's shutdown waits for blocking work.
            let mut held = store_open_hold::arm(&path);
            let work = tokio::spawn(async move {
                match operation {
                    "insert_new" => store.insert_new(&record).await.map(|_| ()),
                    "load" => store.load(&record.council_id).await.map(|_| ()),
                    "commit" => store.commit(&record).await.map(|_| ()),
                    _ => store.list_all().await.map(|_| ()),
                }
            });
            assert!(
                tokio::time::timeout(OBSERVER_HANG_GUARD, held.reached())
                    .await
                    .expect("the operation reaches its door within the hang guard"),
                "{operation}: held before its open"
            );
            std::fs::remove_dir_all(&state_dir).expect("remove the store's files");
            std::fs::create_dir(&state_dir).expect("the directory stands again, empty");
            held.release();
            let answer = tokio::time::timeout(OBSERVER_HANG_GUARD, work)
                .await
                .expect("the released operation returns within the hang guard")
                .expect("the operation's task ends");
            let left: Vec<_> = std::fs::read_dir(&state_dir)
                .expect("read the directory")
                .flatten()
                .map(|entry| entry.file_name())
                .collect();
            assert_eq!(
                (answer.is_err(), left.is_empty()),
                (true, true),
                "{operation} after the removal answered {answer:?} and left {left:?}"
            );
        }
    }

    /// A forked-participant store operation whose blocking work reaches the
    /// store's door after the store's directory was removed answers an
    /// error and creates nothing, as the council store's operations do: the
    /// two stores can stand on one file, and a host's stand-down aborts the
    /// sweeper that lists this one.
    #[tokio::test]
    async fn a_forked_participant_store_operation_after_the_stores_removal_creates_nothing() {
        for operation in [
            "insert_reserved",
            "load_by_capability_id",
            "load_by_request_id",
            "load_by_fork_session_id",
            "load_exact",
            "commit",
            "list_all",
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let state_dir = dir.path().join("state");
            let path = state_dir.join("custody.sqlite3");
            let store = SqliteForkedParticipantStore::open(&path).expect("open capability store");
            let record = forked_participant_contract::record("after-removal");
            let reference = forked_participant_contract::activated(&record)
                .sidecar
                .capability_ref
                .expect("an activated record carries its reference");
            // Dropping the hold releases the door on every way out of this
            // row: the runtime's shutdown waits for blocking work.
            let mut held = store_open_hold::arm(&path);
            let work = tokio::spawn(async move {
                match operation {
                    "insert_reserved" => store.insert_reserved(&record).await.map(|_| ()),
                    "load_by_capability_id" => store
                        .load_by_capability_id(&record.capability_id)
                        .await
                        .map(|_| ()),
                    "load_by_request_id" => store
                        .load_by_request_id(&record.request_id)
                        .await
                        .map(|_| ()),
                    "load_by_fork_session_id" => store
                        .load_by_fork_session_id(&record.planned_child_session_id)
                        .await
                        .map(|_| ()),
                    "load_exact" => store.load_exact(&reference).await.map(|_| ()),
                    "commit" => store.commit(&record).await.map(|_| ()),
                    _ => store.list_all().await.map(|_| ()),
                }
            });
            assert!(
                tokio::time::timeout(OBSERVER_HANG_GUARD, held.reached())
                    .await
                    .expect("the operation reaches its door within the hang guard"),
                "{operation}: held before its open"
            );
            std::fs::remove_dir_all(&state_dir).expect("remove the store's directory");
            held.release();
            let answer = tokio::time::timeout(OBSERVER_HANG_GUARD, work)
                .await
                .expect("the released operation returns within the hang guard")
                .expect("the operation's task ends");
            assert_eq!(
                (answer.is_err(), state_dir.exists()),
                (true, false),
                "{operation} after the removal answered {answer:?}"
            );
        }
    }

    /// Blocking store work a task started is counted by the task's owner
    /// from the moment it is handed to the blocking pool until it has
    /// returned, also when the task that awaited it was aborted meanwhile:
    /// the owner settles only once the work is done.
    #[tokio::test]
    async fn store_work_of_an_aborted_task_is_counted_by_its_owner_until_it_returns() {
        let (_dir, path) = temp_db_path();
        let _stores = SqliteMobStores::open(&path).expect("open");
        let store = SqliteTemporaryCouncilStore::open(&path).expect("open council store");
        let owner = StoreWorkOwner::new();
        // Dropping the hold releases the door on every way out of this row:
        // the runtime's shutdown waits for blocking work.
        let mut held = hold_next_store_open_for_test(&path);
        let task = tokio::spawn(with_store_work_owner(owner.clone(), async move {
            store.list_all().await.map(|records| records.len())
        }));
        assert!(
            tokio::time::timeout(OBSERVER_HANG_GUARD, held.reached())
                .await
                .expect("the operation reaches its door within the hang guard"),
            "held before its open"
        );
        assert_eq!(owner.in_flight(), 1, "counted while the task waits for it");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(
            (
                owner.in_flight(),
                tokio::time::timeout(Duration::from_millis(50), owner.settled())
                    .await
                    .is_ok()
            ),
            (1, false),
            "still counted after its task was aborted"
        );
        held.release();
        tokio::time::timeout(OBSERVER_HANG_GUARD, owner.settled())
            .await
            .expect("the released work returns within the hang guard");
        assert_eq!(owner.in_flight(), 0);
    }

    /// A claim of the store's maintenance fence that a task was waiting
    /// for when it was aborted is counted by the task's owner until its
    /// blocking wait has returned: both claims start that wait through the
    /// store's runner. Another holder keeps the fence meanwhile, by a lock
    /// on the fence's lock file through a descriptor of its own, as another
    /// process's fence is to this one. Once the owner is settled the fence
    /// is free: the hold the claim's work answered was released before the
    /// count fell.
    #[tokio::test]
    async fn a_fence_claim_of_an_aborted_task_is_counted_by_its_owner_until_it_returns() {
        use private::MobEventStoreSealed as _;
        for claim in ["definition update", "verified resume"] {
            let (_dir, path) = temp_db_path();
            let events = SqliteMobStores::open(&path).expect("open").event_store();
            let foreign = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(meerkat_sqlite::fence_lock_path(&path))
                .expect("the fence's lock file");
            foreign.try_lock().expect("another holder takes the fence");
            let owner = StoreWorkOwner::new();
            let task = tokio::spawn(with_store_work_owner(owner.clone(), async move {
                match claim {
                    "definition update" => {
                        events.acquire_definition_update_claim().await.map(|_| ())
                    }
                    _ => events.acquire_definition_resume_claim().await.map(|_| ()),
                }
            }));
            let counted_by = std::time::Instant::now() + OBSERVER_HANG_GUARD;
            while owner.in_flight() == 0 {
                assert!(
                    std::time::Instant::now() < counted_by,
                    "{claim}: the claim's wait is counted by the task's owner"
                );
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            assert_eq!(
                (
                    owner.in_flight(),
                    tokio::time::timeout(Duration::from_millis(50), owner.settled())
                        .await
                        .is_ok()
                ),
                (1, false),
                "{claim}: still counted after its task was aborted"
            );
            drop(foreign);
            tokio::time::timeout(OBSERVER_HANG_GUARD, owner.settled())
                .await
                .expect("the claim's wait returns once the fence is free");
            assert_eq!(owner.in_flight(), 0, "{claim}");
            let free =
                meerkat_sqlite::ExclusiveFence::try_acquire(&path).expect("the fence's lock files");
            assert!(
                free.is_some(),
                "{claim}: the fence is free once the owner is settled"
            );
        }
    }

    /// A hold that store work answers (a fence, an operation guard) is
    /// released before the work's owner stops counting it, where the task
    /// that awaited the work was aborted: the runtime drops the answer on
    /// the blocking thread, and the count sits behind the hold in it. The
    /// hold here says when its drop begins and waits there for the test.
    #[tokio::test]
    async fn a_hold_answered_to_an_aborted_task_is_released_before_its_owner_stops_counting() {
        struct Hold {
            dropping: std::sync::mpsc::Sender<()>,
            released: std::sync::mpsc::Receiver<()>,
        }
        impl Drop for Hold {
            fn drop(&mut self) {
                let _ = self.dropping.send(());
                let _ = self.released.recv_timeout(OBSERVER_HANG_GUARD);
            }
        }
        let owner = StoreWorkOwner::new();
        let (started, has_started) = std::sync::mpsc::channel::<()>();
        let (answer, may_answer) = std::sync::mpsc::channel::<()>();
        let (dropping, is_dropping) = std::sync::mpsc::channel::<()>();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let task = tokio::spawn(with_store_work_owner(owner.clone(), async move {
            spawn_store_hold(move || {
                let _ = started.send(());
                let _ = may_answer.recv_timeout(OBSERVER_HANG_GUARD);
                Hold { dropping, released }
            })
            .await
            .map(|_| ())
        }));
        tokio::task::spawn_blocking(move || has_started.recv_timeout(OBSERVER_HANG_GUARD))
            .await
            .expect("the wait for the work's start returns")
            .expect("the work started");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        answer.send(()).expect("the work is still there");
        tokio::task::spawn_blocking(move || is_dropping.recv_timeout(OBSERVER_HANG_GUARD))
            .await
            .expect("the wait for the hold's drop returns")
            .expect("the runtime drops the hold nobody awaits");
        assert_eq!(
            (
                owner.in_flight(),
                tokio::time::timeout(Duration::from_millis(50), owner.settled())
                    .await
                    .is_ok()
            ),
            (1, false),
            "still counted while the hold is not released"
        );
        release.send(()).expect("the hold is still being dropped");
        tokio::time::timeout(OBSERVER_HANG_GUARD, owner.settled())
            .await
            .expect("the count falls once the hold is released");
        assert_eq!(owner.in_flight(), 0);
    }

    /// A caller that is still there takes the hold, and the count falls
    /// with the taking: the hold is the caller's from there on.
    #[tokio::test]
    async fn a_hold_taken_by_its_caller_is_counted_no_more() {
        let owner = StoreWorkOwner::new();
        let hold = with_store_work_owner(owner.clone(), async {
            spawn_store_hold(|| String::from("hold"))
                .await
                .map(HeldAnswer::take)
        })
        .await
        .expect("the work returns");
        assert_eq!((hold.as_str(), owner.in_flight()), ("hold", 0));
    }

    /// Store work that panics on its blocking thread answers its caller as
    /// it did before there were owners, by the failed join (a store
    /// operation's typed internal error, an error for file work), and its
    /// owner counts it no more: nothing waits for work that is gone.
    #[tokio::test]
    async fn store_work_that_panics_answers_as_a_failed_join_and_is_counted_no_more() {
        let owner = StoreWorkOwner::new();
        let operation = with_store_work_owner(
            owner.clone(),
            run_sqlite_task(None, || -> Result<(), MobStoreError> {
                std::panic::panic_any("the store operation panicked")
            }),
        )
        .await;
        assert!(
            matches!(&operation, Err(MobStoreError::Internal(detail)) if detail.contains("sqlite task join failed")),
            "a store operation whose work panicked answers the failed join: {operation:?}"
        );
        let file_work = with_store_work_owner(
            owner.clone(),
            run_store_file_work(|| -> std::io::Result<()> {
                std::panic::panic_any("the file work panicked")
            }),
        )
        .await;
        assert!(
            file_work.is_err(),
            "file work that panicked answers an error: {file_work:?}"
        );
        tokio::time::timeout(OBSERVER_HANG_GUARD, owner.settled())
            .await
            .expect("no work is counted after the panics");
        assert_eq!(owner.in_flight(), 0);
    }

    /// File work run through the store's runner is counted like a store
    /// operation's work, and work started under no owner is counted by
    /// nobody.
    #[tokio::test]
    async fn file_work_through_the_stores_runner_is_counted_by_the_tasks_owner() {
        let owner = StoreWorkOwner::new();
        let (entered_tx, entered) = mpsc::channel();
        let (release, parked) = mpsc::channel::<()>();
        let task = tokio::spawn(with_store_work_owner(
            owner.clone(),
            run_store_file_work(move || {
                let _ = entered_tx.send(());
                let _ = parked.recv();
                Ok(())
            }),
        ));
        tokio::task::spawn_blocking(move || entered.recv_timeout(OBSERVER_HANG_GUARD))
            .await
            .expect("the wait for the file work")
            .expect("the file work starts within the hang guard");
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(
            owner.in_flight(),
            1,
            "still counted after its task was aborted"
        );
        release.send(()).expect("the parked work is still there");
        tokio::time::timeout(OBSERVER_HANG_GUARD, owner.settled())
            .await
            .expect("the released work returns within the hang guard");

        run_store_file_work(|| Ok(()))
            .await
            .expect("file work under no owner");
        assert_eq!(owner.in_flight(), 0, "work under no owner is not counted");
    }

    /// The council row is plain JSON with no digest over it: a row as an
    /// earlier release wrote it (no `convener` key, no
    /// `temporary_mob_custody` key) loads as a council with no convener that
    /// names no mob of its own, and a key this release does not know is
    /// ignored. Everything else in the row is read as stored.
    #[tokio::test]
    async fn temporary_council_row_without_the_new_keys_and_with_an_unknown_key_loads() {
        let (_dir, path) = temp_db_path();
        let _stores = SqliteMobStores::open(&path).expect("open");
        let store = SqliteTemporaryCouncilStore::open(&path).expect("open council store");
        let mut record = temporary_council_contract::record("older-row");
        record.convener = Some(crate::temporary_council::TemporaryCouncilConvener::new(
            meerkat_core::SessionId::new(),
        ));
        let stored = store.insert_new(&record).await.expect("insert");
        {
            let conn = open_connection(&path).expect("raw connection");
            let bytes: Vec<u8> = conn
                .query_row(
                    "SELECT record_json FROM mob_temporary_councils WHERE council_id = ?1",
                    params![record.council_id.as_str()],
                    |row| row.get(0),
                )
                .expect("read the stored row");
            let mut row: serde_json::Value = serde_json::from_slice(&bytes).expect("row json");
            let object = row.as_object_mut().expect("the row is an object");
            assert!(
                object.remove("convener").is_some(),
                "the stored row carries the convener key"
            );
            assert!(
                object.remove("temporary_mob_custody").is_some(),
                "the stored row carries the custody key"
            );
            object.insert(
                "a_key_of_a_later_release".to_string(),
                serde_json::json!({ "anything": true }),
            );
            let changed = conn
                .execute(
                    "UPDATE mob_temporary_councils SET record_json = ?1 WHERE council_id = ?2",
                    params![
                        serde_json::to_vec(&row).expect("encode the row"),
                        record.council_id.as_str()
                    ],
                )
                .expect("rewrite the stored row");
            assert_eq!(changed, 1);
        }
        let loaded = store
            .load(&record.council_id)
            .await
            .expect("load")
            .expect("present");
        let mut expected = stored;
        expected.convener = None;
        expected.temporary_mob_custody = None;
        assert_eq!(loaded, expected);
    }

    #[tokio::test]
    async fn temporary_council_shares_the_realm_custody_database_with_capabilities() {
        let (_dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).expect("open");
        let capabilities = stores.forked_participant_store();
        let councils = SqliteTemporaryCouncilStore::open(&path).expect("open council store");

        let capability = forked_participant_contract::record("shared-custody");
        capabilities
            .insert_reserved(&capability)
            .await
            .expect("insert capability");
        let council = temporary_council_contract::record("shared-custody");
        councils.insert_new(&council).await.expect("insert council");

        assert!(
            capabilities
                .load_by_request_id(&capability.request_id)
                .await
                .expect("load capability")
                .is_some(),
            "council custody must not disturb capability custody in the same file"
        );
        assert!(
            councils
                .load(&council.council_id)
                .await
                .expect("load council")
                .is_some()
        );
    }

    // --- Forked participant capability store conformance ---

    fn sqlite_forked_participant_store() -> (tempfile::TempDir, SqliteForkedParticipantStore) {
        let (dir, path) = temp_db_path();
        let stores = SqliteMobStores::open(&path).expect("open");
        (dir, stores.forked_participant_store())
    }

    #[tokio::test]
    async fn forked_participant_insert_and_load_by_every_key() {
        let (_dir, store) = sqlite_forked_participant_store();
        forked_participant_contract::insert_and_load_by_every_key(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_duplicate_request_id_loses() {
        let (_dir, store) = sqlite_forked_participant_store();
        forked_participant_contract::duplicate_request_id_loses(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_commit_is_compare_and_swap() {
        let (_dir, store) = sqlite_forked_participant_store();
        forked_participant_contract::commit_is_compare_and_swap(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_load_exact_rejects_a_tampered_reference() {
        let (_dir, store) = sqlite_forked_participant_store();
        forked_participant_contract::load_exact_rejects_a_tampered_reference(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_list_all_returns_every_record() {
        let (_dir, store) = sqlite_forked_participant_store();
        forked_participant_contract::list_all_returns_every_record(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_load_by_fork_session_id_resolves_planned_and_activated() {
        let (_dir, store) = sqlite_forked_participant_store();
        forked_participant_contract::load_by_fork_session_id_resolves_planned_and_activated(&store)
            .await;
    }

    #[tokio::test]
    async fn forked_participant_fork_session_id_is_unique_across_records() {
        let (_dir, store) = sqlite_forked_participant_store();
        forked_participant_contract::fork_session_id_is_unique_across_records(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_fork_session_lookup_uses_the_expression_index() {
        // Containment consults this lookup on every plain resume, so it must be
        // index-backed rather than a full table scan. The predicate text has to
        // stay byte-identical to the indexed expression for SQLite to match it.
        let (_dir, path) = temp_db_path();
        let _stores = SqliteMobStores::open(&path).expect("open");
        let conn = open_connection(&path).expect("connection");
        let mut stmt = conn
            .prepare(
                "EXPLAIN QUERY PLAN SELECT record_json, revision FROM mob_forked_participants \
                 WHERE json_extract(record_json, '$.planned_child_session_id') = ?1",
            )
            .expect("prepare");
        let plan: Vec<String> = stmt
            .query_map(params!["session-plan-probe"], |row| row.get::<_, String>(3))
            .expect("query plan")
            .collect::<Result<Vec<_>, _>>()
            .expect("plan rows");
        let plan = plan.join("\n");
        assert!(
            plan.contains("mob_forked_participants_fork_session"),
            "fork session lookup must use the expression index, plan was: {plan}"
        );
        assert!(
            !plan.contains("SCAN"),
            "fork session lookup must not table scan, plan was: {plan}"
        );
    }

    #[tokio::test]
    async fn forked_participant_machine_state_and_cleanup_debt_round_trip() {
        let (_dir, store) = sqlite_forked_participant_store();
        forked_participant_contract::machine_state_and_cleanup_debt_round_trip(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_records_survive_reopen() {
        let (dir, path) = temp_db_path();
        let record = {
            let stores = SqliteMobStores::open(&path).expect("open");
            let store = stores.forked_participant_store();
            let record = forked_participant_contract::record("req-reopen");
            store.insert_reserved(&record).await.expect("insert")
        };

        // Reopen the same database file: every lifecycle and idempotency fact
        // must still be there, and the machine state must still be admissible.
        let stores = SqliteMobStores::open(&path).expect("reopen");
        let store = stores.forked_participant_store();
        let reloaded = store
            .load_by_capability_id(&record.capability_id)
            .await
            .expect("load")
            .expect("present");
        assert_eq!(reloaded, record);
        crate::machines::forked_participant_lifecycle::
            ForkedParticipantLifecycleMachineAuthority::recover_from_state(reloaded.machine_state)
            .expect("restored machine state recovers");
        drop(dir);
    }

    #[tokio::test]
    async fn realm_profile_create_and_get() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_create_and_get(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_get_nonexistent() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_get_nonexistent(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_create_duplicate_fails() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_create_duplicate_fails(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_update_correct_revision() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_update_with_correct_revision(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_update_wrong_revision() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_update_with_wrong_revision(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_update_nonexistent() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_update_nonexistent(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_delete_correct_revision() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_delete_with_correct_revision(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_delete_wrong_revision() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_delete_with_wrong_revision(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_delete_nonexistent() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_delete_nonexistent(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_list() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_list(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_list_empty() {
        let (_dir, store) = sqlite_realm_profile_store();
        contract_tests::test_list_empty(&store).await;
    }

    // -----------------------------------------------------------------------
    // SqliteRealmProfileStore::open() standalone constructor tests
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn sqlite_realm_profile_store_open_creates_directory() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a").join("b").join("realm_profiles.db");
        assert!(!nested.parent().unwrap().exists());
        let _store = SqliteRealmProfileStore::open(&nested).unwrap();
        assert!(nested.parent().unwrap().exists());
    }

    #[tokio::test]
    async fn sqlite_realm_profile_store_open_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("realm_profiles.db");

        // First open: create a profile.
        {
            let store = SqliteRealmProfileStore::open(&db_path).unwrap();
            let profile = Profile {
                model_fallback: None,
                model: "claude-sonnet-4-5".into(),
                provider: None,
                self_hosted_server_id: None,
                auth_binding: None,
                image_generation_provider: None,
                auto_compact_threshold: None,
                resume_overrides: Vec::new(),
                skills: Vec::new(),
                tools: ToolConfig::default(),
                peer_description: String::new(),
                external_addressable: false,
                backend: None,
                runtime_mode: crate::MobRuntimeMode::AutonomousHost,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            };
            store.create("test-profile", &profile).await.unwrap();
        }

        // Second open: must see the profile from the first session.
        {
            let store = SqliteRealmProfileStore::open(&db_path).unwrap();
            let got = store.get("test-profile").await.unwrap();
            assert!(got.is_some(), "profile must survive reopen");
            assert_eq!(got.unwrap().profile.model, "claude-sonnet-4-5");
        }
    }

    #[tokio::test]
    async fn sqlite_realm_profile_store_open_contract_create_and_get() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("realm_profiles.db");
        let store = SqliteRealmProfileStore::open(&db_path).unwrap();
        contract_tests::test_create_and_get(&store).await;
    }

    #[tokio::test]
    async fn sqlite_realm_profile_store_open_contract_get_nonexistent() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("realm_profiles.db");
        let store = SqliteRealmProfileStore::open(&db_path).unwrap();
        contract_tests::test_get_nonexistent(&store).await;
    }

    #[tokio::test]
    async fn sqlite_realm_profile_store_open_contract_list() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("realm_profiles.db");
        let store = SqliteRealmProfileStore::open(&db_path).unwrap();
        contract_tests::test_list(&store).await;
    }

    // The SQLite member binding journal tail reads the events from its
    // cursor on through the cursor key, with the same intent rows, in one
    // read transaction: from 0 it is the whole journal, past the last cursor
    // (or past the key domain) it is empty.
    #[tokio::test]
    async fn sqlite_member_binding_journal_tail_is_the_whole_read_from_its_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let storage =
            crate::MobStorage::persistent(dir.path().join("mob.db")).expect("open the mob store");
        let mob_id = MobId::from("mob");
        for owner in ["mob", "other-mob", "mob", "mob", "other-mob"] {
            storage
                .events
                .append(NewMobEvent {
                    mob_id: MobId::from(owner),
                    timestamp: None,
                    kind: MobEventKind::MobCompleted,
                })
                .await
                .expect("append");
        }
        let store = storage
            .identity_member
            .clone()
            .expect("the SQLite storage has the identity member store");
        let whole = store
            .read_member_binding_journal(&mob_id)
            .await
            .expect("read the whole journal");
        assert_eq!(
            whole.events.len(),
            5,
            "the journal holds every mob's events"
        );
        for from_cursor in 0..=7u64 {
            let tail = store
                .read_member_binding_journal_from(&mob_id, from_cursor)
                .await
                .expect("read the journal tail");
            let expected = whole
                .events
                .iter()
                .filter(|event| event.cursor >= from_cursor)
                .map(|event| event.cursor)
                .collect::<Vec<_>>();
            assert_eq!(
                tail.events
                    .iter()
                    .map(|event| event.cursor)
                    .collect::<Vec<_>>(),
                expected,
                "the tail from {from_cursor}"
            );
            assert_eq!(tail.intent_rows, whole.intent_rows);
        }
        assert!(
            store
                .read_member_binding_journal_from(&mob_id, u64::MAX)
                .await
                .expect("read past the key domain")
                .events
                .is_empty()
        );
    }
}

/// A runtime store that holds an async lock around an identity fence
/// retries a contended fence with that lock released between attempts, so a
/// mob.db write lock held across a slow status commit delays the fenced write
/// instead of refusing it, and blocks no other task meanwhile.
#[cfg(all(test, feature = "runtime-adapter"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod identity_fence_contention_tests {
    use super::*;
    use crate::identity::{
        IdentityActuationPermit, IdentityActuatorTarget, IdentityIntent, IdentityLeaseClaimOutcome,
        IdentityStoredObservation,
    };
    use meerkat_runtime::store::RuntimeStoreWriteFence;
    use meerkat_runtime::{
        MeerkatMachine, RuntimeSessionLifecycleObservation, RuntimeSessionRegistrationOutcome,
        RuntimeStoreError, RuntimeStoreWriteFenceOutcome,
    };
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// How long the holder keeps mob.db's write lock: a slow status commit.
    const HOLD: Duration = Duration::from_millis(300);

    /// How long one fence call takes on a heavily loaded host (a CI runner
    /// shared by many jobs): few of them fit in [`HOLD`].
    const LOADED_CALL: Duration = Duration::from_millis(100);

    /// Ends a [`hold_mob_db_until`] hold that nobody releases, so a fence
    /// that waits for the lock instead of its own bound fails instead of
    /// hanging the suite.
    const HOLD_GUARD: Duration = Duration::from_mins(1);

    /// An adopted identity with a current lease in a SQLite identity store.
    struct AdoptedIdentity {
        _dir: tempfile::TempDir,
        path: PathBuf,
        store: SqliteMobIdentityStore,
        mob_id: MobId,
        identity: AgentIdentity,
        session: DesiredSessionTarget,
        intent: IdentityIntentRecord,
        lease: crate::identity::IdentityLeaseClaim,
    }

    async fn adopted_identity() -> AdoptedIdentity {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mob.db");
        let stores = SqliteMobStores::open(&path).unwrap();
        let store = stores.identity_store();
        let mob_id = MobId::from("fence-contention-mob");
        let identity = AgentIdentity::from("worker-1");
        let (request, compiled) = crate::identity::identity_adoption_fixture(
            mob_id.clone(),
            identity.clone(),
            "fence-contention-1",
            meerkat_core::SessionId::new(),
        );
        store
            .adopt_member_identity_declaration(&request, &compiled)
            .await
            .unwrap();
        let lease = match store
            .claim_or_renew_identity_lease(
                &mob_id,
                &identity,
                "controller",
                "inc-a",
                IDENTITY_LEASE_MAX_TTL_MS,
            )
            .await
            .unwrap()
        {
            IdentityLeaseClaimOutcome::Acquired(claim) => claim,
            other => panic!("expected a fresh lease, got {other:?}"),
        };
        let intent = match store
            .observe_identity_intent(&mob_id, &identity)
            .await
            .unwrap()
        {
            IdentityStoredObservation::Valid(intent) => intent,
            other => panic!("expected the adopted intent, got {other:?}"),
        };
        let IdentityIntent::Present { session, .. } = &intent.intent else {
            panic!("the adopted intent is present");
        };
        let session = session.clone();
        AdoptedIdentity {
            _dir: dir,
            path,
            store,
            mob_id,
            identity,
            session,
            intent,
            lease,
        }
    }

    impl AdoptedIdentity {
        /// The identity's runtime write fence for `observed`, as the actor
        /// prepares it before a runtime registration.
        fn runtime_fence(
            &self,
            observed: &RuntimeSessionLifecycleObservation,
        ) -> Arc<dyn RuntimeStoreWriteFence> {
            let permit = IdentityActuationPermit {
                mob_id: self.mob_id.clone(),
                identity: self.identity.clone(),
                target: IdentityActuatorTarget::Runtime,
                intent_revision: self.intent.intent_revision,
                intent_digest: self.intent.intent_digest.clone(),
                intent_authority_digest: self.intent.authority_digest.clone(),
                lease_epoch: self.lease.epoch,
                lease_holder_id: self.lease.holder_id.clone(),
                lease_incarnation_id: self.lease.incarnation_id.clone(),
                lease_expires_at_ms: self.lease.expires_at_ms,
                target_observation: crate::store::identity_runtime_target_observation_version(
                    observed,
                ),
            };
            self.store
                .prepare_runtime_write_fence(permit, self.session.clone(), observed)
                .unwrap()
        }
    }

    /// Another connection takes mob.db's write lock and holds it for `hold`,
    /// as a status commit does across a slow fsync. Returns once the lock is
    /// held; the thread returns when it released the lock.
    fn hold_mob_db(path: &Path, hold: Duration) -> std::thread::JoinHandle<Instant> {
        let (holding, held) = std::sync::mpsc::channel();
        let path = path.to_path_buf();
        let holder = std::thread::spawn(move || {
            let mut conn = Connection::open(&path).unwrap();
            let lock = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            holding.send(()).unwrap();
            std::thread::sleep(hold);
            drop(lock);
            Instant::now()
        });
        held.recv().unwrap();
        holder
    }

    /// As [`hold_mob_db`], holding the lock until `release` fires or its
    /// sender is gone, or at most [`HOLD_GUARD`].
    fn hold_mob_db_until(
        path: &Path,
        release: std::sync::mpsc::Receiver<()>,
    ) -> std::thread::JoinHandle<Instant> {
        let (holding, held) = std::sync::mpsc::channel();
        let path = path.to_path_buf();
        let holder = std::thread::spawn(move || {
            let mut conn = Connection::open(&path).unwrap();
            let lock = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            holding.send(()).unwrap();
            let _ = release.recv_timeout(HOLD_GUARD);
            drop(lock);
            Instant::now()
        });
        held.recv().unwrap();
        holder
    }

    /// When a [`HoldMobDbAt`] releases mob.db.
    enum Release {
        /// After [`HOLD`]: for a caller that waits inside one fence call.
        AfterHold,
        /// Just before this fence call runs, the holder gone by then: for a
        /// caller that retries between attempts, however slow its calls.
        AtCall(usize),
    }

    /// Wraps a fence: just before its `at`-th call, mob.db is held until its
    /// [`Release`]. Records when each call started and when each operation
    /// ran, and counts the calls that returned. Each call can be made to
    /// take `call_delay` first, as on a loaded host.
    struct HoldMobDbAt {
        inner: Arc<dyn RuntimeStoreWriteFence>,
        path: PathBuf,
        at: usize,
        release: Release,
        call_delay: Duration,
        call_starts: std::sync::Mutex<Vec<Instant>>,
        operations: std::sync::Mutex<Vec<Instant>>,
        /// How many calls have returned.
        returned: tokio::sync::watch::Sender<usize>,
        holder: std::sync::Mutex<Option<std::thread::JoinHandle<Instant>>>,
        /// Ends a [`Release::AtCall`] hold.
        release_signal: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
        /// When a [`Release::AtCall`] hold ended.
        released: std::sync::Mutex<Option<Instant>>,
    }

    impl HoldMobDbAt {
        fn new(inner: Arc<dyn RuntimeStoreWriteFence>, path: &Path, at: usize) -> Arc<Self> {
            Self::build(inner, path, at, Release::AfterHold, Duration::ZERO)
        }

        /// Holds mob.db from the `at`-th call until just before the
        /// `release_at`-th call runs; every call takes `call_delay` first.
        fn until_call(
            inner: Arc<dyn RuntimeStoreWriteFence>,
            path: &Path,
            at: usize,
            release_at: usize,
            call_delay: Duration,
        ) -> Arc<Self> {
            assert!(release_at > at, "the hold spans at least one call");
            Self::build(inner, path, at, Release::AtCall(release_at), call_delay)
        }

        fn build(
            inner: Arc<dyn RuntimeStoreWriteFence>,
            path: &Path,
            at: usize,
            release: Release,
            call_delay: Duration,
        ) -> Arc<Self> {
            Arc::new(Self {
                inner,
                path: path.to_path_buf(),
                at,
                release,
                call_delay,
                call_starts: std::sync::Mutex::new(Vec::new()),
                operations: std::sync::Mutex::new(Vec::new()),
                returned: tokio::sync::watch::Sender::new(0),
                holder: std::sync::Mutex::new(None),
                release_signal: std::sync::Mutex::new(None),
                released: std::sync::Mutex::new(None),
            })
        }

        /// When the holder released mob.db.
        fn released_at(&self) -> Instant {
            if let Some(released) = *self.released.lock().unwrap() {
                return released;
            }
            self.holder
                .lock()
                .unwrap()
                .take()
                .expect("the holder ran")
                .join()
                .unwrap()
        }

        fn call_starts(&self) -> Vec<Instant> {
            self.call_starts.lock().unwrap().clone()
        }

        fn operations(&self) -> Vec<Instant> {
            self.operations.lock().unwrap().clone()
        }

        /// Records a call's start; the `at`-th call first has mob.db held.
        fn before_call(&self) {
            let call = {
                let mut starts = self.call_starts.lock().unwrap();
                starts.push(Instant::now());
                starts.len()
            };
            match self.release {
                Release::AfterHold if call == self.at => {
                    *self.holder.lock().unwrap() = Some(hold_mob_db(&self.path, HOLD));
                }
                Release::AtCall(_) if call == self.at => {
                    let (release, released) = std::sync::mpsc::channel();
                    *self.release_signal.lock().unwrap() = Some(release);
                    *self.holder.lock().unwrap() = Some(hold_mob_db_until(&self.path, released));
                }
                Release::AtCall(release_at) if call == release_at => {
                    // The holder is gone before this call runs.
                    drop(self.release_signal.lock().unwrap().take());
                    let holder = self.holder.lock().unwrap().take().expect("the holder ran");
                    *self.released.lock().unwrap() = Some(holder.join().unwrap());
                }
                _ => {}
            }
            if !self.call_delay.is_zero() {
                std::thread::sleep(self.call_delay);
            }
        }

        fn after_call(&self) {
            self.returned.send_modify(|returned| *returned += 1);
        }

        /// `operation`, recording when it runs.
        fn recorded<'a>(
            &'a self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + 'a>,
        ) -> Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + 'a> {
            Box::new(move || {
                self.operations.lock().unwrap().push(Instant::now());
                operation()
            })
        }
    }

    impl RuntimeStoreWriteFence for HoldMobDbAt {
        fn execute_if_current(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            self.before_call();
            let outcome = self.inner.execute_if_current(self.recorded(operation));
            self.after_call();
            outcome
        }

        fn execute_if_current_blocking(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            self.before_call();
            let outcome = self
                .inner
                .execute_if_current_blocking(self.recorded(operation));
            self.after_call();
            outcome
        }
    }

    /// RED-3: the in-memory store's fenced lifecycle CAS (the first fence
    /// call of a registration) meets mob.db held. It retries until the holder
    /// releases and registers; a plain read of the same store, issued on this
    /// one-thread runtime when the fourth call returned, runs at once, in the
    /// 40 ms pause that follows. On the paused clock the pauses take no wall
    /// time, the hold ends at a call, and the read's wait is exact, however
    /// slow the calls are.
    #[tokio::test(start_paused = true)]
    async fn an_in_memory_lifecycle_cas_waits_out_a_held_identity_fence_with_its_lock_released() {
        // The pause after the fourth Backoff is 40 ms (5, 10, 20, 40).
        const READ_AFTER_CALLS: usize = 4;
        let adopted = adopted_identity().await;
        let store = Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let machine = MeerkatMachine::persistent(
            store.clone(),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .unwrap();
        let session_id = adopted.session.session_id.clone();
        let observed = machine
            .observe_cold_runtime_lifecycle(&session_id)
            .await
            .unwrap();
        // Every call slowed as on a loaded host: the hold must not depend on
        // how many calls fit in it.
        let fence = HoldMobDbAt::until_call(
            adopted.runtime_fence(&observed),
            &adopted.path,
            1,
            READ_AFTER_CALLS + 2,
            LOADED_CALL,
        );
        let reader = tokio::spawn({
            let store = store.clone();
            let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
            let mut returned = fence.returned.subscribe();
            async move {
                returned
                    .wait_for(|returned| *returned >= READ_AFTER_CALLS)
                    .await
                    .unwrap();
                let issued = tokio::time::Instant::now();
                meerkat_runtime::RuntimeStore::load_machine_lifecycle_record(
                    store.as_ref(),
                    &runtime_id,
                )
                .await
                .unwrap();
                (issued.elapsed(), Instant::now())
            }
        });

        let outcome = machine
            .register_session_if_runtime_lifecycle_current(observed, fence.clone())
            .await;
        assert!(
            matches!(outcome, RuntimeSessionRegistrationOutcome::Applied { .. }),
            "the fenced registration rides out the held lock: {outcome:?}"
        );
        let released_at = fence.released_at();
        let operations = fence.operations();
        assert_eq!(
            operations.len(),
            2,
            "the CAS and the publication each ran their operation once"
        );
        assert!(
            operations[0] >= released_at,
            "the CAS wrote once the holder released mob.db"
        );
        let starts = fence.call_starts();
        assert!(
            starts.len() > READ_AFTER_CALLS + 1,
            "the CAS retried the contended fence: {} calls",
            starts.len()
        );
        let (read_waited, read_at) = reader.await.unwrap();
        assert!(read_at < released_at, "the read ran while mob.db was held");
        assert_eq!(
            read_waited,
            Duration::ZERO,
            "the read ran at once, in the pause: the CAS released its lock for the pause"
        );
        assert!(machine.contains_session(&session_id).await);
    }

    /// RED-4: the live-map publication (the second fence call) meets mob.db
    /// held. It retries until the holder releases and publishes; a read of
    /// the machine's session map, issued when the fifth call returned, runs
    /// at once, in the 40 ms pause that follows, and sees nothing published
    /// yet. The clock is paused as for the lifecycle CAS above.
    #[tokio::test(start_paused = true)]
    async fn a_registration_publication_waits_out_a_held_identity_fence_with_the_map_released() {
        // Call 1 is the CAS; the publication's attempts are calls 2, 3, ...,
        // and the pause after its fourth Backoff (call 5) is 40 ms.
        const READ_AFTER_CALLS: usize = 5;
        let adopted = adopted_identity().await;
        let store = Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let machine = Arc::new(
            MeerkatMachine::persistent(
                store.clone(),
                Arc::new(meerkat_store::MemoryBlobStore::new()),
            )
            .unwrap(),
        );
        let session_id = adopted.session.session_id.clone();
        let observed = machine
            .observe_cold_runtime_lifecycle(&session_id)
            .await
            .unwrap();
        // Every call slowed as on a loaded host: the hold must not depend on
        // how many calls fit in it.
        let fence = HoldMobDbAt::until_call(
            adopted.runtime_fence(&observed),
            &adopted.path,
            2,
            READ_AFTER_CALLS + 2,
            LOADED_CALL,
        );
        let reader = tokio::spawn({
            let machine = Arc::clone(&machine);
            let session_id = session_id.clone();
            let mut returned = fence.returned.subscribe();
            async move {
                returned
                    .wait_for(|returned| *returned >= READ_AFTER_CALLS)
                    .await
                    .unwrap();
                let issued = tokio::time::Instant::now();
                let published = machine.contains_session(&session_id).await;
                (published, issued.elapsed(), Instant::now())
            }
        });

        let outcome = machine
            .register_session_if_runtime_lifecycle_current(observed, fence.clone())
            .await;
        assert!(
            matches!(outcome, RuntimeSessionRegistrationOutcome::Applied { .. }),
            "the publication rides out the held lock: {outcome:?}"
        );
        let released_at = fence.released_at();
        let operations = fence.operations();
        assert_eq!(operations.len(), 2);
        assert!(
            operations[1] >= released_at,
            "the publication ran once the holder released mob.db"
        );
        let starts = fence.call_starts();
        assert!(
            starts.len() > READ_AFTER_CALLS + 1,
            "the publication retried the contended fence: {} calls",
            starts.len()
        );
        let (published_during_wait, read_waited, read_at) = reader.await.unwrap();
        assert!(
            !published_during_wait,
            "nothing is published before the fence admits the publication"
        );
        assert!(read_at < released_at, "the read ran while mob.db was held");
        assert_eq!(
            read_waited,
            Duration::ZERO,
            "the read ran at once, in the pause: the publication released the map for the pause"
        );
        assert!(machine.contains_session(&session_id).await);
    }

    /// How late a fence call can return on a heavily loaded host: SQLite's
    /// busy wait counts the sleeps it asked for, not the wall time they took.
    const LATE_RETURN: Duration = Duration::from_secs(1);

    /// Wraps a fence whose calls return `delay` after the inner fence
    /// answered.
    struct ReturnsLate {
        inner: Arc<dyn RuntimeStoreWriteFence>,
        delay: Duration,
    }

    impl RuntimeStoreWriteFence for ReturnsLate {
        fn execute_if_current(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            let outcome = self.inner.execute_if_current(operation);
            std::thread::sleep(self.delay);
            outcome
        }

        fn execute_if_current_blocking(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            let outcome = self.inner.execute_if_current_blocking(operation);
            std::thread::sleep(self.delay);
            outcome
        }
    }

    /// A fence call through the bounded-wait entry on a blocking thread, as
    /// the SQLite runtime store makes it: the outcome, whether the operation
    /// ran, and how long the call took.
    async fn blocking_fence_call(
        fence: Arc<dyn RuntimeStoreWriteFence>,
    ) -> (
        Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError>,
        bool,
        Duration,
    ) {
        tokio::task::spawn_blocking(move || {
            let ran = AtomicBool::new(false);
            let started = Instant::now();
            let outcome = fence.execute_if_current_blocking(Box::new(|| {
                ran.store(true, Ordering::SeqCst);
                Ok(())
            }));
            (outcome, ran.into_inner(), started.elapsed())
        })
        .await
        .unwrap()
    }

    /// The cold lifecycle observation of `session_id` in a fresh store.
    async fn cold_observation(
        session_id: &meerkat_core::SessionId,
    ) -> RuntimeSessionLifecycleObservation {
        MeerkatMachine::persistent(
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new()),
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .unwrap()
        .observe_cold_runtime_lifecycle(session_id)
        .await
        .unwrap()
    }

    /// RED-1: the SQLite runtime store's fenced lifecycle CAS runs in a
    /// blocking task and takes the bounded-wait entry, so it waits inside its
    /// one fence call for mob.db held by a status commit, and writes once the
    /// holder releases.
    #[tokio::test]
    async fn a_sqlite_runtime_store_cas_waits_inside_the_fence_for_a_held_mob_database() {
        let adopted = adopted_identity().await;
        let runtime_dir = tempfile::tempdir().unwrap();
        let store = Arc::new(
            meerkat_runtime::SqliteRuntimeStore::new(runtime_dir.path().join("runtime.sqlite3"))
                .unwrap(),
        );
        let machine =
            MeerkatMachine::persistent(store, Arc::new(meerkat_store::MemoryBlobStore::new()))
                .unwrap();
        let session_id = adopted.session.session_id.clone();
        let observed = machine
            .observe_cold_runtime_lifecycle(&session_id)
            .await
            .unwrap();
        let fence = HoldMobDbAt::new(adopted.runtime_fence(&observed), &adopted.path, 1);

        let outcome = machine
            .register_session_if_runtime_lifecycle_current(observed, fence.clone())
            .await;
        assert!(
            matches!(outcome, RuntimeSessionRegistrationOutcome::Applied { .. }),
            "the fenced registration rides out the held lock: {outcome:?}"
        );
        assert_eq!(
            fence.call_starts().len(),
            2,
            "the CAS waited inside its one fence call, then the publication ran"
        );
        let released_at = fence.released_at();
        let operations = fence.operations();
        assert_eq!(operations.len(), 2);
        assert!(
            operations[0] >= released_at,
            "the CAS wrote once the holder released mob.db"
        );
        assert!(machine.contains_session(&session_id).await);
    }

    /// With nothing holding mob.db, the bounded-wait entry admits at once.
    #[tokio::test]
    async fn an_uncontended_bounded_fence_admits_without_waiting() {
        let adopted = adopted_identity().await;
        let fence = adopted.runtime_fence(&cold_observation(&adopted.session.session_id).await);
        let (outcome, ran, took) = blocking_fence_call(fence).await;
        assert_eq!(outcome.unwrap(), RuntimeStoreWriteFenceOutcome::Applied);
        assert!(ran);
        assert!(
            took < Duration::from_millis(500),
            "no wait without contention: {took:?}"
        );
    }

    /// With mob.db held until the fence has answered, the bounded-wait
    /// entry answers the contended Backoff once its wait is spent, without
    /// running the operation. Its wait is bounded on both sides without a
    /// wall-clock window: its one attempt ran with exactly the bound as its
    /// connection's busy timeout (so it waits no longer), and waited at least
    /// the bound itself, the injected late return aside (so it waits no
    /// less). The non-blocking entry runs with no busy timeout. That the
    /// fence answered while mob.db was still held shows only that it
    /// answered before [`HOLD_GUARD`] ended the hold: a fence without a
    /// bound would wait for that guard, then run the operation and fail the
    /// Backoff, nothing-ran and ordering checks.
    #[tokio::test]
    async fn a_bounded_fence_answers_backoff_once_its_wait_is_spent() {
        let bound = IDENTITY_RUNTIME_WRITE_FENCE_WAIT;
        let adopted = adopted_identity().await;
        identity_fence_test_hooks::record_fence_attempts(&adopted.path);
        let fence = adopted.runtime_fence(&cold_observation(&adopted.session.session_id).await);
        // The call returns late, as on a loaded host.
        let fence: Arc<dyn RuntimeStoreWriteFence> = Arc::new(ReturnsLate {
            inner: fence,
            delay: LATE_RETURN,
        });
        let (release, released) = std::sync::mpsc::channel();
        let holder = hold_mob_db_until(&adopted.path, released);
        let (outcome, ran, took) = blocking_fence_call(fence).await;
        let answered_at = Instant::now();
        // The non-blocking entry, while mob.db is still held.
        let unblocked = adopted
            .runtime_fence(&cold_observation(&adopted.session.session_id).await)
            .execute_if_current(Box::new(|| Ok(())));
        drop(release);
        let released_at = holder.join().unwrap();
        let attempts = identity_fence_test_hooks::fence_attempts(&adopted.path);
        identity_fence_test_hooks::release(&adopted.path);
        assert_eq!(
            outcome.unwrap(),
            RuntimeStoreWriteFenceOutcome::Backoff {
                reason: "identity runtime write fence authority guard is contended".to_string(),
            }
        );
        assert!(!ran, "a refused fence runs nothing");
        assert!(took >= bound + LATE_RETURN, "{took:?}");
        let [blocking, non_blocking] = attempts.as_slice() else {
            panic!("one attempt per entry: {attempts:?}");
        };
        assert!(blocking.blocking && !blocking.took_lock, "{blocking:?}");
        assert_eq!(
            blocking.busy_timeout, bound,
            "the bounded entry waits at most its bound"
        );
        assert!(
            blocking.waited >= bound,
            "the fence itself waited its bound: {blocking:?}"
        );
        assert!(
            !non_blocking.blocking && !non_blocking.took_lock,
            "{non_blocking:?}"
        );
        assert_eq!(non_blocking.busy_timeout, Duration::ZERO);
        assert!(
            matches!(unblocked, Ok(RuntimeStoreWriteFenceOutcome::Backoff { .. })),
            "{unblocked:?}"
        );
        assert!(
            answered_at < released_at,
            "the fence answered before the hold's guard ended it"
        );
    }

    /// The basis of [`IDENTITY_RUNTIME_WRITE_FENCE_WAIT`]: how long a
    /// convergence-status write takes on this host, from its call to its
    /// commit (the write lock is held from its BEGIN IMMEDIATE through the
    /// commit's fsync). Prints numbers, asserts nothing about them:
    ///
    /// ```text
    /// ./scripts/repo-cargo test $(node scripts/core-workspace-args.mjs --tests -p meerkat-mob) \
    ///     --lib -- --ignored --nocapture bench_convergence_status_write
    /// ```
    #[tokio::test]
    #[ignore = "measurement: prints convergence-status write latencies"]
    async fn bench_convergence_status_write() {
        const WRITES: usize = 200;
        let adopted = adopted_identity().await;
        let statuses = SqliteMobStores::open(&adopted.path)
            .unwrap()
            .identity_status_store();
        let mut took = Vec::with_capacity(WRITES);
        for write in 0..WRITES {
            let status = crate::identity::IdentityConvergenceStatus {
                identity: adopted.identity.clone(),
                intent_revision: Some(1),
                active_intent_revision: Some(1),
                lease_epoch: Some(adopted.lease.epoch),
                decision: Some(crate::identity::IdentityReconcileDecision::Backoff),
                observed_at_ms: write as u64,
                detail: Some("convergence-status write measurement".to_string()),
            };
            let started = Instant::now();
            statuses
                .replace_identity_convergence_status(&adopted.mob_id, &status)
                .await
                .unwrap();
            took.push(started.elapsed());
        }
        took.sort();
        println!(
            "convergence-status writes: p50 {:?}, p99 {:?}, max {:?} over {WRITES}",
            took[WRITES / 2],
            took[WRITES * 99 / 100],
            took[WRITES - 1]
        );
    }
}

/// A store that cannot be read for a reason that passes by itself answers
/// the typed [`MobStoreError::Unavailable`] at its own doors, and a failure
/// that lasts answers as it always has once the store can be read.
///
/// The two causes are real: a second connection that holds the database
/// (the engine then answers busy, after its own wait), and the maintenance
/// fence held by another holder (a lock on the fence's own lock file by
/// another descriptor, as another process's fence is). No row waits a fixed
/// time: the holder is released by dropping it, and the door is asked again.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod passing_failure_tests {
    use super::*;
    use crate::MobQuarantineClass;
    use crate::storage::MobStorage;

    /// The wait the doors of these rows hand the engine: the engine's own
    /// wait for a held database, a minute in a release, kept short.
    ///
    /// A row shortens the wait only around the answers it expects to be
    /// Unavailable, where the holder is still there and the wait can only
    /// run out. An answer a row expects to pass, or to be a lasting
    /// failure, is asked with the product's own wait, which is then a
    /// bound for failure only: a short wait there would turn a moment's
    /// contention on a loaded host (this process's own operations draining,
    /// a last connection's checkpoint) into the answer the row refuses.
    const DOOR_WAIT: Duration = Duration::from_millis(50);

    /// A mob store at a path of its own, opened and kept.
    fn a_store() -> (tempfile::TempDir, PathBuf, SqliteMobStores) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mob.db");
        let stores = SqliteMobStores::open(&path).expect("open a new mob store");
        (dir, path, stores)
    }

    /// How long a holder waits to take its own lock: the store's change
    /// watch may be reading for a moment. A bound for failure only.
    const HOLDER_GUARD: Duration = Duration::from_secs(30);

    /// A second connection that holds the whole database: its locking mode
    /// is exclusive, so its first read takes the database's exclusive lock
    /// and keeps it until the connection closes. No other connection reads
    /// or writes the database meanwhile.
    fn holds_the_database(path: &Path) -> Connection {
        let holder = Connection::open(path).expect("a second connection");
        holder
            .busy_timeout(HOLDER_GUARD)
            .expect("the holder's own wait");
        holder
            .pragma_update_and_check(None, "locking_mode", "EXCLUSIVE", |row| {
                row.get::<_, String>(0)
            })
            .expect("exclusive locking mode");
        let _events: i64 = holder
            .query_row("SELECT COUNT(*) FROM mob_events", [], |row| row.get(0))
            .expect("the holder's read takes the database's lock");
        holder
    }

    /// A second connection that holds the database's write lock: readers
    /// still read (the database is in WAL mode), writers wait.
    fn holds_the_write_lock(path: &Path) -> Connection {
        let holder = Connection::open(path).expect("a second connection");
        holder
            .busy_timeout(HOLDER_GUARD)
            .expect("the holder's own wait");
        holder
            .execute_batch("BEGIN IMMEDIATE")
            .expect("the holder takes the write lock");
        holder
    }

    /// Another holder of the store's maintenance fence: an exclusive lock
    /// on the fence's lock file through a descriptor of its own, which is
    /// what another process's fence is to this one. (This process's own
    /// fence admits its own operations.)
    fn another_holder_fences(path: &Path) -> std::fs::File {
        let foreign = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(meerkat_sqlite::fence_lock_path(path))
            .expect("the fence's lock file");
        foreign.try_lock().expect("another holder takes the fence");
        foreign
    }

    /// The store's typed answer inside a mob error, if it is one.
    fn store_answer(error: &crate::MobError) -> Option<&MobStoreError> {
        match error {
            crate::MobError::StorageError(source) => source.downcast_ref::<MobStoreError>(),
            _ => None,
        }
    }

    fn is_unavailable(error: &MobStoreError) -> bool {
        matches!(error, MobStoreError::Unavailable(_))
    }

    /// The open of the store's bundle, as a load makes it, with how the
    /// load classes its failure.
    fn open_as_a_load(path: &Path) -> Result<(), (bool, MobQuarantineClass)> {
        match MobStorage::persistent(path) {
            Ok(storage) => {
                drop(storage);
                Ok(())
            }
            Err(error) => Err((
                store_answer(&error).is_some_and(is_unavailable),
                error.restore_quarantine_class(),
            )),
        }
    }

    /// The busy wait a door of the store handed the engine, read from the
    /// connection it opened.
    fn engine_wait(conn: &Connection) -> Duration {
        Duration::from_millis(
            conn.pragma_query_value(None, "busy_timeout", |row| row.get::<_, u64>(0))
                .expect("the connection's busy wait"),
        )
    }

    /// The busy wait of the door of an operation that may write, opened on
    /// the calling thread.
    fn write_door_wait(path: &Path) -> Duration {
        engine_wait(&open_connection(path).expect("the door of an operation that may write"))
    }

    /// The busy wait of the read-only door, opened on the calling thread.
    fn read_door_wait(path: &Path) -> Duration {
        engine_wait(&open_existing_read_connection(path).expect("the read-only door"))
    }

    /// The busy wait of a door opened by store work on a blocking thread,
    /// as every operation of the stores opens its door.
    async fn store_work_door_wait(path: PathBuf) -> Duration {
        run_sqlite_task(None, move || Ok(write_door_wait(&path)))
            .await
            .expect("the store's blocking work")
    }

    /// The busy wait a caller chose for its store work
    /// ([`with_busy_wait`]) is what the store's doors hand the engine for
    /// that work: a door opened on the caller's own task, the read-only
    /// door, and a door opened by the store's blocking work for it. A door
    /// opened for another task at the same time, and every door once the
    /// caller's work has returned, hands the engine the profile's own wait:
    /// nothing changes for any other caller, and nothing stays behind on a
    /// thread the work ran on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_callers_busy_wait_reaches_the_doors_of_its_own_store_work_and_no_other_door() {
        const CHOSEN: Duration = Duration::from_millis(1234);
        let profiles_own = meerkat_sqlite::SHARED_BUSY_TIMEOUT;
        assert_ne!(CHOSEN, profiles_own);
        let (_dir, path, _stores) = a_store();

        assert_eq!(
            (
                write_door_wait(&path),
                read_door_wait(&path),
                store_work_door_wait(path.clone()).await
            ),
            (profiles_own, profiles_own, profiles_own),
            "before any caller chose a wait"
        );

        let (own_task, read_only, blocking_work, another_task) = with_busy_wait(CHOSEN, async {
            let own_task = write_door_wait(&path);
            let read_only = read_door_wait(&path);
            let blocking_work = store_work_door_wait(path.clone()).await;
            // Another task's store work, while this caller's wait is in
            // force: it is that task's, and waits as the profile says.
            let another_task = tokio::spawn({
                let path = path.clone();
                async move {
                    (
                        write_door_wait(&path),
                        read_door_wait(&path),
                        store_work_door_wait(path).await,
                    )
                }
            })
            .await
            .expect("the other task");
            (own_task, read_only, blocking_work, another_task)
        })
        .await;
        assert_eq!(
            (own_task, read_only, blocking_work),
            (CHOSEN, CHOSEN, CHOSEN),
            "the doors of the caller's own store work wait as the caller chose"
        );
        assert_eq!(
            another_task,
            (profiles_own, profiles_own, profiles_own),
            "the doors of another task's store work, opened meanwhile, wait as the profile says"
        );

        assert_eq!(
            (
                write_door_wait(&path),
                read_door_wait(&path),
                store_work_door_wait(path.clone()).await
            ),
            (profiles_own, profiles_own, profiles_own),
            "once the caller's work has returned"
        );
    }

    /// A database another connection holds answers the typed Unavailable at
    /// each of the store's doors and in the reads through them, the store's
    /// own async reads included, and the load classes it as a store that
    /// could not serve; once the holder lets go the same doors read.
    #[tokio::test]
    async fn a_store_whose_database_another_connection_holds_answers_unavailable_until_it_lets_go()
    {
        let (_dir, path, stores) = a_store();
        let instance = stores.identity_store_instance_id.clone();
        let mob_id = MobId::from("held");
        let wait = door_busy_wait::shorten(&path, DOOR_WAIT);
        let holder = holds_the_database(&path);

        assert_eq!(
            open_as_a_load(&path),
            Err((true, MobQuarantineClass::StoreUnavailable)),
            "the store's open, as a load makes it"
        );
        let opened = open_connection(&path).map(drop);
        assert!(
            opened.as_ref().is_err_and(is_unavailable),
            "the door of an operation that may write: {opened:?}"
        );
        let latest = stores.event_store().latest_cursor().await;
        assert!(
            latest.as_ref().is_err_and(is_unavailable),
            "the event log's latest cursor: {latest:?}"
        );
        let replayed = stores
            .event_store()
            .replay_all()
            .await
            .map(|events| events.len());
        assert!(
            replayed.as_ref().is_err_and(is_unavailable),
            "a replay of the event log: {replayed:?}"
        );
        let polled = poll_events_sync(&path, 0, 10).map(|events| events.len());
        assert!(
            polled.as_ref().is_err_and(is_unavailable),
            "a poll of the event log: {polled:?}"
        );
        let runs = stores
            .run_store()
            .list_runs(&mob_id, None)
            .await
            .map(|runs| runs.len());
        assert!(
            runs.as_ref().is_err_and(is_unavailable),
            "a read through the read-only door beside the event log: {runs:?}"
        );
        let spec = stores
            .spec_store()
            .get_spec(&mob_id)
            .await
            .map(|spec| spec.is_some());
        assert!(
            spec.as_ref().is_err_and(is_unavailable),
            "a guarded read: {spec:?}"
        );
        let identity_read = open_existing_identity_read_connection(&path, &instance).map(drop);
        assert!(
            identity_read.as_ref().is_err_and(is_unavailable),
            "the identity store's door for a read: {identity_read:?}"
        );
        let identity_write = open_existing_identity_write_connection(&path, &instance).map(drop);
        assert!(
            identity_write.as_ref().is_err_and(is_unavailable),
            "the identity store's door for a write: {identity_write:?}"
        );
        let with_no_mob = read_mob_store_file(&path, |_| Ok(()));
        assert!(
            matches!(
                with_no_mob,
                Err(MobStoreFileReadFault::Read(MobStoreError::Unavailable(_)))
            ),
            "the read of a store with no running mob"
        );

        // What follows is expected to pass: the product's own wait.
        drop(wait);
        drop(holder);
        assert_eq!(open_as_a_load(&path), Ok(()), "the holder let go");
        assert_eq!(
            stores
                .event_store()
                .latest_cursor()
                .await
                .expect("the log reads"),
            0
        );
        assert_eq!(
            stores
                .run_store()
                .list_runs(&mob_id, None)
                .await
                .expect("the runs read")
                .len(),
            0
        );
        open_existing_identity_read_connection(&path, &instance)
            .map(drop)
            .expect("the identity store's read door opens");
        assert!(read_mob_store_file(&path, |_| Ok(())).is_ok());
    }

    /// A database another connection holds for writing answers the typed
    /// Unavailable at the store's open, which writes the store's instance
    /// marker; the reads of the event log are not held by a writer and
    /// still read.
    #[test]
    fn a_store_another_connection_writes_answers_unavailable_at_its_open_and_still_reads() {
        let (_dir, path, stores) = a_store();
        drop(stores);
        let wait = door_busy_wait::shorten(&path, DOOR_WAIT);
        let holder = holds_the_write_lock(&path);

        assert_eq!(
            open_as_a_load(&path),
            Err((true, MobQuarantineClass::StoreUnavailable)),
            "the store's open, as a load makes it"
        );
        // What follows is expected to pass: the product's own wait.
        drop(wait);
        assert_eq!(
            latest_event_cursor_sync(&path).expect("a writer does not hold the readers"),
            0
        );

        holder
            .execute_batch("ROLLBACK")
            .expect("the holder lets go");
        drop(holder);
        assert_eq!(open_as_a_load(&path), Ok(()), "the holder let go");
    }

    /// A store whose maintenance fence another holder has answers the typed
    /// Unavailable at the door every guarded operation takes, a read
    /// included, at the identity store's door for a write, and at the two
    /// fence claims (of a verified resume, which a restore takes after the
    /// store's open, and of a definition update) once their wait is over.
    /// The load classes it as a store that could not serve; once the fence
    /// is released the same operations pass. The reads through the
    /// read-only door take no fence and are not refused.
    #[tokio::test]
    async fn a_store_another_holder_fences_answers_unavailable_until_the_fence_is_released() {
        use crate::store::private::MobEventStoreSealed as _;

        let (_dir, path, stores) = a_store();
        let instance = stores.identity_store_instance_id.clone();
        let mob_id = MobId::from("fenced");
        // The claims wait for the fence; the rows' wait stands in for
        // their thirty seconds while another holder has it.
        let wait = door_busy_wait::shorten(&path, DOOR_WAIT);
        let fence = another_holder_fences(&path);

        assert_eq!(
            open_as_a_load(&path),
            Err((true, MobQuarantineClass::StoreUnavailable)),
            "the store's open, as a load makes it"
        );
        let resume = stores
            .event_store()
            .acquire_definition_resume_claim()
            .await
            .map(drop);
        assert!(
            resume.as_ref().is_err_and(is_unavailable),
            "the fence claim of a verified resume: {resume:?}"
        );
        let update = stores
            .event_store()
            .acquire_definition_update_claim()
            .await
            .map(drop);
        assert!(
            update.as_ref().is_err_and(is_unavailable),
            "the fence claim of a definition update: {update:?}"
        );
        let read = stores.spec_store().get_spec(&mob_id).await;
        assert!(
            read.as_ref().is_err_and(is_unavailable),
            "a guarded read of a store that was open before the fence: {read:?}"
        );
        let identity_write = open_existing_identity_write_connection(&path, &instance).map(drop);
        assert!(
            identity_write.as_ref().is_err_and(is_unavailable),
            "the identity store's door for a write: {identity_write:?}"
        );
        // What follows is expected to pass: the product's own waits. The
        // update's claim below drains this process's own operations and
        // kept connections within its wait, so a short one would bound a
        // success.
        drop(wait);
        assert_eq!(
            stores
                .event_store()
                .latest_cursor()
                .await
                .expect("the event log's reads take no fence"),
            0
        );

        fence.unlock().expect("the other holder releases the fence");
        drop(fence);
        assert_eq!(open_as_a_load(&path), Ok(()), "the fence is released");
        stores
            .event_store()
            .acquire_definition_resume_claim()
            .await
            .map(drop)
            .expect("the resume's claim is taken");
        stores
            .event_store()
            .acquire_definition_update_claim()
            .await
            .map(drop)
            .expect("the update's claim is taken");
        assert_eq!(
            stores
                .spec_store()
                .get_spec(&mob_id)
                .await
                .expect("the read passes"),
            None
        );
    }

    /// A file that is not a store does not answer Unavailable: the failure
    /// lasts, and the load classes it as a store that needs repair.
    #[test]
    fn a_file_that_is_not_a_store_does_not_answer_unavailable() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mob.db");
        std::fs::write(&path, b"this is not a mob store").expect("a file that is no database");

        assert_eq!(
            open_as_a_load(&path),
            Err((false, MobQuarantineClass::StoreUnreadable)),
            "the store's open, as a load makes it"
        );
        let latest = latest_event_cursor_sync(&path);
        assert!(
            latest.as_ref().is_err_and(|error| !is_unavailable(error)),
            "a read of the event log: {latest:?}"
        );
        assert!(
            matches!(
                read_mob_store_file(&path, |_| Ok(())),
                Err(MobStoreFileReadFault::ForeignSchema { .. })
            ),
            "the read of a store with no running mob refuses a file that is no store"
        );
    }

    /// A store of another schema (its ledger names a version this build
    /// does not know) does not answer Unavailable, also while another
    /// connection holds the write lock: the door reads the ledger before
    /// it writes, a writer does not hold that read, and the failure lasts.
    /// The load classes it as a store that needs repair.
    #[test]
    fn a_store_of_another_schema_does_not_answer_unavailable() {
        let (_dir, path, stores) = a_store();
        drop(stores);
        {
            let raw = Connection::open(&path).expect("a raw connection");
            let moved = raw
                .execute("UPDATE meerkat_schema SET version = version + 1000", [])
                .expect("move the ledger past this build");
            assert!(moved > 0, "the store has a schema ledger");
        }

        assert_eq!(
            open_as_a_load(&path),
            Err((false, MobQuarantineClass::StoreUnreadable)),
            "the store's open, as a load makes it"
        );
        assert!(
            matches!(
                read_mob_store_file(&path, |_| Ok(())),
                Err(MobStoreFileReadFault::ForeignSchema { .. })
            ),
            "the read of a store with no running mob refuses a store of another schema"
        );

        let writer = holds_the_write_lock(&path);
        assert_eq!(
            open_as_a_load(&path),
            Err((false, MobQuarantineClass::StoreUnreadable)),
            "with a writer elsewhere the ledger is still read, and still refused"
        );
        writer
            .execute_batch("ROLLBACK")
            .expect("the writer lets go");
    }

    /// What the door can tell depends on what it could read. It takes the
    /// fence before it looks at the file, so a file that is no store
    /// answers Unavailable while another holder has the fence, and its
    /// lasting answer once the fence is released.
    #[test]
    fn a_file_that_is_no_store_answers_its_lasting_failure_only_once_the_fence_is_released() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("mob.db");
        std::fs::write(&path, b"this is not a mob store").expect("a file that is no database");
        let fence = another_holder_fences(&path);

        assert_eq!(
            open_as_a_load(&path),
            Err((true, MobQuarantineClass::StoreUnavailable)),
            "while the fence is held the door has read nothing of the file"
        );

        fence.unlock().expect("the other holder releases the fence");
        drop(fence);
        assert_eq!(
            open_as_a_load(&path),
            Err((false, MobQuarantineClass::StoreUnreadable)),
            "once it can be read the file answers what it is"
        );
    }

    /// The answer rests on the engine's typed result code and the fence's
    /// typed refusal, never on a failure's text: a failure whose text says
    /// "database is locked" under another code is not Unavailable, and a
    /// busy or locked code is, whatever its text. A WAL conversion that
    /// stayed contended and a migration that could not run pass by
    /// themselves exactly when the engine failure they carry does.
    #[test]
    fn the_typed_answer_reads_the_result_code_and_never_the_text() {
        use meerkat_sqlite::SqliteStoreError;
        let failure = |code: std::os::raw::c_int, text: &str| {
            rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), Some(text.to_string()))
        };
        let path = PathBuf::from("/a/mob.db");
        for (code, text, passes) in [
            (rusqlite::ffi::SQLITE_BUSY, "an unrelated text", true),
            (rusqlite::ffi::SQLITE_LOCKED, "an unrelated text", true),
            (rusqlite::ffi::SQLITE_CORRUPT, "database is locked", false),
            (rusqlite::ffi::SQLITE_NOTADB, "database is busy", false),
            (rusqlite::ffi::SQLITE_IOERR, "database is locked", false),
        ] {
            assert_eq!(
                is_unavailable(&engine_error(failure(code, text))),
                passes,
                "engine code {code} with the text {text:?}"
            );
            assert_eq!(
                is_unavailable(&door_error(SqliteStoreError::Sqlite(failure(code, text)))),
                passes,
                "a door's failure with engine code {code} and the text {text:?}"
            );
            assert_eq!(
                is_unavailable(&door_error(SqliteStoreError::WalConversionContended {
                    path: path.clone(),
                    waited_ms: 60_000,
                    source: failure(code, text),
                })),
                passes,
                "a contended WAL conversion with engine code {code} and the text {text:?}"
            );
            assert_eq!(
                is_unavailable(&door_error(SqliteStoreError::MigrationFailed {
                    domain: "mob".to_string(),
                    version: 1,
                    name: "a migration".to_string(),
                    source: failure(code, text),
                })),
                passes,
                "a failed migration with engine code {code} and the text {text:?}"
            );
        }
        assert!(is_unavailable(&door_error(
            SqliteStoreError::MaintenanceFenceHeld { path: path.clone() }
        )));
        assert!(!is_unavailable(&door_error(
            SqliteStoreError::UnsupportedDatabaseFile {
                path,
                detail: "maintenance fence is held; database is locked".to_string(),
            }
        )));
    }
}
