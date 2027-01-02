//! InMemoryRuntimeStore — in-memory implementation for testing/ephemeral.
//!
//! The image is behind `image_lock::ImageLock`, a std mutex taken for one
//! step at a time. All mutations complete inside one step, and no step
//! awaits: the step's guard is not `Send`, so a step that awaited would not
//! compile.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
#[cfg(any(test, feature = "test-support"))]
use std::sync::atomic::{AtomicUsize, Ordering};

use indexmap::IndexMap;
use meerkat_core::lifecycle::{InputId, RunBoundaryReceipt, RunId};

use super::recovery_obligation::{BootFactsV1, runtime_has_recovery_obligation};
use super::{
    AuthOAuthFlowSnapshotUpdate, CommittedWholeBlobProvisionalTail, CommittedWholeBlobSnapshot,
    ContinuationAdmission, ContinuationAdmissionEntry, ContinuationAdmissionOutcome,
    ContinuationAdmissionTransition, ContinuationKeyBinding, ExactInputStateObservation,
    FencedInputStateBatchCasOutcome, FencedMachineLifecycleCasOutcome,
    InputStateBatchCasImplementationProfile, InputStateBatchCasOutcome, InputStateRow,
    KeyedRuntimeDeliveryCasOutcome, MachineLifecycleCasOutcome, MachineLifecycleCommit,
    MachineLifecycleExpectedVersion, MachineLifecycleObservation, MachineLifecycleStoreRecord,
    PreparedRecoveryInputSnapshot, PreparedRecoveryInputStateMutation,
    PreparedRuntimeSessionCommitResult, PreparedWholeBlobProvisionalTail,
    PreparedWholeBlobRewriteStoreParts, PreparedWholeBlobSnapshot, PreparedWholeBlobSnapshotCas,
    RecoveryInputSetRevision, RecoveryInputStateMutation, RuntimeDeliveryAuthorityCasOutcome,
    RuntimeDeliveryAuthorityRecord, RuntimeDeliveryStoreRecord, RuntimeSessionAuthority,
    RuntimeSessionAuthorityReadCost, RuntimeSessionPersistenceProfile,
    RuntimeSessionResumeObservation, RuntimeStore, RuntimeStoreError, RuntimeStoreWriteFence,
    RuntimeStoreWriteFenceOutcome, SerializedSessionSnapshot, WholeBlobProvisionalTailAuthority,
    WholeBlobSnapshotCasOutcome, WholeBlobStoreAuthority, classify_machine_lifecycle_record,
    complete_compaction_projection_intent, decoded_prepared_machine_lifecycle_replacement,
    execute_runtime_store_write_fence, parsed_whole_blob_snapshot, prepare_input_state_batch_cas,
    prepare_machine_lifecycle_replacement, prepare_recovery_input_state_mutations,
    validate_input_state_batch_read_ids, validate_machine_lifecycle_replacement,
};
use crate::identifiers::{IdempotencyKey, LogicalRuntimeId};
use crate::input_state::{InputStatePersistenceRecord, StoredInputState};
use crate::ops_lifecycle::PersistedOpsSnapshot;

mod image_lock;
pub(crate) mod journal;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod journal_image;

use image_lock::{ImageCustody, ImageLock};
use journal::{Group, Narrow, Tracked, TrackedSet, touch_runtime_entry};

/// Receipt key: (runtime_id, run_id, sequence).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ReceiptKey {
    runtime_id: String,
    run_id: RunId,
    sequence: u64,
}

#[derive(Debug, Clone)]
struct CompactionOutboxEntry {
    intent: meerkat_core::CompactionProjectionIntent,
    finalized: bool,
}

#[derive(Debug, Clone)]
struct StoredWholeBlobProvisionalTail {
    authority: WholeBlobProvisionalTailAuthority,
    candidate_bytes: Arc<Vec<u8>>,
    conversation_digest: String,
    message_count: u64,
    catalog_entry: super::RuntimeSessionCatalogEntry,
    compaction_projection_intents: Vec<meerkat_core::CompactionProjectionIntent>,
}

#[cfg(any(test, feature = "test-support"))]
type InputStateBatchCasTestBlock = (
    Arc<crate::tokio::sync::Notify>,
    Arc<crate::tokio::sync::Notify>,
);

/// The attempts of one atomic input write, counted for a test. Counting
/// starts when the test asks for it and ends with the first attempt that no
/// scripted refusal answers: the attempt the store takes.
#[cfg(test)]
#[derive(Debug, Default)]
struct CountedAtomicInputWrite {
    counting: bool,
    attempts: usize,
}

/// Inner state protected by the mutex.
///
/// Every map is [`Tracked`]: it reports the journal entries a mutation
/// touches to the host store journal's change log (see [`journal`]); outside
/// a capture it behaves as the plain map.
#[derive(Debug)]
struct Inner {
    /// runtime_id → (input_id → StoredInputState). IndexMap for deterministic iteration order.
    input_states: Tracked<String, IndexMap<InputId, StoredInputState>>,
    /// Runtime id → canonical owners of unfinished terminal work.
    pending_terminal_owners: Tracked<String, BTreeSet<uuid::Uuid>>,
    /// Runtime id → canonical complete set of nonterminal input ids.
    recovery_nonterminal_inputs: Tracked<String, BTreeSet<uuid::Uuid>>,
    /// Runtime id → store-owned revision bumped for every input-row mutation.
    ///
    /// Missing is canonical generation zero and remains a real absence fence.
    recovery_input_set_revisions: Tracked<String, u64>,
    /// Runtime id → exact idempotency key → input id.
    input_idempotency_index: Tracked<String, HashMap<String, InputId>>,
    /// Receipt storage.
    receipts: Tracked<ReceiptKey, RunBoundaryReceipt>,
    /// Exact machine-authorized recovery witness by runtime/candidate.
    recovery_boundaries: Tracked<(String, String), super::CommittedRecoveryBoundary>,
    /// Runtime session snapshots keyed by canonical runtime id.
    sessions: Tracked<String, Arc<Vec<u8>>>,
    /// Fixed-size authority paired atomically with every WholeBlob snapshot.
    session_authorities: Tracked<String, WholeBlobStoreAuthority>,
    /// Body-free session listing/lifecycle projection.
    session_catalog: Tracked<String, super::RuntimeSessionCatalogEntry>,
    /// Store-owned provisional candidate body and exact base/run identity.
    whole_blob_provisional_tails: Tracked<String, StoredWholeBlobProvisionalTail>,
    /// Canonical runtime ids whose projection fallback is quarantined.
    ///
    /// Mirrors the durable SQLite `runtime_projection_quarantine` table: set
    /// when a rejected runtime snapshot is cleared via
    /// `clear_session_snapshot_if_current`, cleared whenever a live snapshot is
    /// written for the runtime.
    projection_quarantine: TrackedSet<String>,
    /// Exact persisted machine-lifecycle bytes. Raw storage is required so
    /// malformed and unsupported rows remain observable instead of being
    /// normalized by an eager typed decode.
    runtime_lifecycle: Tracked<String, Vec<u8>>,
    /// Durable semantic high-water for peer-only member sessions. Runtime
    /// bearer tokens are deliberately never persisted here.
    direct_member_incarnation_high_waters:
        Tracked<String, meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation>,
    /// Runtime id -> transcript-rewrite-keyed compaction projection outbox.
    compaction_projection_outbox:
        Tracked<String, HashMap<meerkat_core::CompactionProjectionId, CompactionOutboxEntry>>,
    /// Exact generated runtime-delivery authority by logical runtime.
    runtime_delivery_authority: Tracked<String, RuntimeDeliveryAuthorityRecord>,
    /// Durable runtime-delivery rows ordered by generated sequence.
    runtime_delivery_records: Tracked<String, BTreeMap<u64, RuntimeDeliveryStoreRecord>>,
    continuation_key_bindings: Tracked<(String, String), ContinuationKeyBinding>,
    continuation_admissions: Tracked<(String, String), ContinuationAdmission>,
}

impl Default for Inner {
    fn default() -> Self {
        use journal::{
            key_binding, member_high_water, receipt_entry, runtime_pair_entry, whole_runtime,
        };
        Self {
            input_states: Tracked::new(Group::InputStates, whole_runtime),
            pending_terminal_owners: Tracked::new(Group::PendingOwners, whole_runtime),
            recovery_nonterminal_inputs: Tracked::new(Group::Nonterminal, whole_runtime),
            recovery_input_set_revisions: Tracked::new(Group::InputSetRevision, whole_runtime),
            input_idempotency_index: Tracked::new(Group::IdempotencyIndex, whole_runtime),
            receipts: Tracked::new(Group::Receipts, receipt_entry),
            recovery_boundaries: Tracked::new(Group::RecoveryBoundaries, runtime_pair_entry),
            sessions: Tracked::new(Group::Sessions, whole_runtime),
            session_authorities: Tracked::new(Group::SessionAuthorities, whole_runtime),
            session_catalog: Tracked::new(Group::Catalog, whole_runtime),
            whole_blob_provisional_tails: Tracked::new(Group::ProvisionalTails, whole_runtime),
            projection_quarantine: TrackedSet::new(Group::Quarantine, whole_runtime),
            runtime_lifecycle: Tracked::new(Group::Lifecycle, whole_runtime),
            direct_member_incarnation_high_waters: Tracked::new(
                Group::MemberHighWaters,
                member_high_water,
            ),
            compaction_projection_outbox: Tracked::new(Group::CompactionOutbox, whole_runtime),
            runtime_delivery_authority: Tracked::new(Group::DeliveryAuthority, whole_runtime),
            runtime_delivery_records: Tracked::new(Group::DeliveryRecords, whole_runtime),
            continuation_key_bindings: Tracked::new(Group::KeyBindings, key_binding),
            continuation_admissions: Tracked::new(Group::Admissions, runtime_pair_entry),
        }
    }
}

/// A controller custody of the in-memory image: a state of its lock, kept
/// until this is dropped. Every call waits meanwhile.
struct MemoryControllerCustody<'a> {
    inner: ImageCustody<'a, Inner>,
}

impl super::RuntimeStoreControllerCustody for MemoryControllerCustody<'_> {
    fn visit_runtimes(
        &self,
        visit: &mut dyn FnMut(&super::RuntimeStoreControllerRuntime) -> bool,
    ) -> Result<bool, RuntimeStoreError> {
        // Scan canonical owners under the custody, which keeps out every
        // lifecycle/input commit. Input-only owners must remain visible; the
        // listing catalog and accumulated receipts are not absence evidence.
        self.inner.read(|inner| visit_runtimes_of(inner, visit))
    }
}

fn visit_runtimes_of(
    inner: &Inner,
    visit: &mut dyn FnMut(&super::RuntimeStoreControllerRuntime) -> bool,
) -> Result<bool, RuntimeStoreError> {
    let owners = inner
        .runtime_lifecycle
        .keys()
        .chain(inner.input_states.iter().filter_map(|(id, rows)| {
            (!rows.is_empty() && !inner.runtime_lifecycle.contains_key(id)).then_some(id)
        }));
    for id in owners {
        let lifecycle = inner
            .runtime_lifecycle
            .get(id)
            .map_or(MachineLifecycleObservation::Missing, |bytes| {
                classify_machine_lifecycle_record(bytes)
            });
        // A session runtime's binding names the mob runtime it serves,
        // which has its own id; any other runtime must name itself.
        let session_runtime = LogicalRuntimeId::new(id.clone()).session_id().is_some();
        let run = match &lifecycle {
            MachineLifecycleObservation::Decoded { record, .. }
                if record
                    .binding()
                    .agent_runtime_id()
                    .is_none_or(|bound| session_runtime || bound == id) =>
            {
                record.run().current_run_id()
            }
            MachineLifecycleObservation::Missing => None,
            _ => {
                return Err(RuntimeStoreError::ReadFailed(
                    "controller custody lifecycle is undecodable or bound to another runtime"
                        .into(),
                ));
            }
        };
        let mut input_states = Vec::new();
        if let Some(rows) = inner.input_states.get(id) {
            for (input_id, stored) in rows {
                if input_id != &stored.state.input_id {
                    return Err(RuntimeStoreError::ReadFailed(
                        "controller custody input identity differs from its physical key".into(),
                    ));
                }
                if super::input_state_is_recovery_nonterminal(stored)
                    || (run.is_some() && stored.seed.last_run_id.as_ref() == run)
                {
                    input_states.push(stored.clone());
                }
            }
        }
        if visit(&super::RuntimeStoreControllerRuntime::new(
            LogicalRuntimeId::new(id.clone()),
            lifecycle,
            input_states,
        )) {
            return Ok(true);
        }
    }
    Ok(false)
}

// Keep the existing update-descending, session-id-ascending order. SessionId
// compares UUID bytes, the same order as their fixed-width canonical text.
fn select_catalog_page<'a>(
    entries: impl Iterator<Item = &'a super::RuntimeSessionCatalogEntry>,
    filter: meerkat_core::SessionFilter,
) -> Vec<super::RuntimeSessionCatalogEntry> {
    let matches = entries.filter(|entry| {
        filter
            .created_after
            .is_none_or(|after| entry.created_at() >= after)
            && filter
                .updated_after
                .is_none_or(|after| entry.updated_at() >= after)
    });
    let offset = filter.offset.unwrap_or(0);
    let limit = filter.limit.unwrap_or(usize::MAX);
    let order = |left: &&super::RuntimeSessionCatalogEntry,
                 right: &&super::RuntimeSessionCatalogEntry| {
        right
            .updated_at()
            .cmp(&left.updated_at())
            .then_with(|| left.session_id().cmp(right.session_id()))
    };
    // The provider startup probe requests exactly one entry. Scan once under
    // the same store lock and clone just the winner, including all its labels.
    if offset == 0 && limit == 1 {
        return matches.min_by(order).cloned().into_iter().collect();
    }
    let mut matching = matches.collect::<Vec<_>>();
    matching.sort_by(order);
    matching
        .into_iter()
        .skip(offset)
        .take(limit)
        .cloned()
        .collect()
}

fn sync_runtime_session_catalog_lifecycle(
    inner: &mut Inner,
    runtime_id: &str,
    runtime_state: crate::RuntimeState,
) {
    if let Some(entry) = inner.session_catalog.get_mut(runtime_id) {
        entry.set_runtime_state(Some(runtime_state));
    }
}

/// The boot facts of runtime `rt` as `inner` and `ops` hold them. The host
/// store adapter pins exactly these in the runtime's head.
fn boot_facts(inner: &Inner, ops: &OpsLifecycleState, rt: &str) -> BootFactsV1 {
    let mut facts = row_boot_facts(inner, rt);
    // Work the runtime's ops lifecycle snapshot owes (an undelivered
    // background operation completion, a running detached job wait) is
    // pending work, as a nonterminal input is.
    facts.nonterminal |= ops
        .snapshots
        .get(rt)
        .is_some_and(PersistedOpsSnapshot::holds_recovery_work);
    facts
}

/// The boot facts of runtime `rt` from its input and tail rows alone, without
/// its ops lifecycle snapshot.
fn row_boot_facts(inner: &Inner, rt: &str) -> BootFactsV1 {
    BootFactsV1 {
        v: BootFactsV1::VERSION,
        nonterminal: inner
            .recovery_nonterminal_inputs
            .get(rt)
            .is_some_and(|ids| !ids.is_empty()),
        pending_owners: inner
            .pending_terminal_owners
            .get(rt)
            .is_some_and(|owners| !owners.is_empty()),
        tail: inner.whole_blob_provisional_tails.contains_key(rt),
        inputs: inner
            .input_states
            .get(rt)
            .is_some_and(|states| !states.is_empty()),
    }
}

/// Every runtime `inner` and `ops` hold whose facts carry recovery work
/// ([`runtime_has_recovery_obligation`]), in runtime id order. A runtime
/// carries work only through the maps read here, so their keys are the
/// candidates.
fn runtimes_with_recovery_work(inner: &Inner, ops: &OpsLifecycleState) -> Vec<LogicalRuntimeId> {
    let candidates: BTreeSet<&str> = inner
        .input_states
        .keys()
        .chain(inner.pending_terminal_owners.keys())
        .chain(inner.recovery_nonterminal_inputs.keys())
        .chain(inner.whole_blob_provisional_tails.keys())
        .chain(inner.runtime_lifecycle.keys())
        .chain(ops.snapshots.keys())
        .map(String::as_str)
        .collect();
    candidates
        .into_iter()
        .filter(|runtime| runtime_holds_recovery_work_in(inner, ops, runtime))
        .map(LogicalRuntimeId::new)
        .collect()
}

/// Whether `runtime_id` holds recovery work, by the one predicate the scan
/// asks of each runtime ([`runtimes_with_recovery_work`]). A runtime the
/// store never held has default facts and no lifecycle record: none.
fn runtime_holds_recovery_work_in(
    inner: &Inner,
    ops: &OpsLifecycleState,
    runtime_id: &str,
) -> bool {
    runtime_has_recovery_obligation(
        &boot_facts(inner, ops, runtime_id),
        inner.runtime_lifecycle.get(runtime_id).map(Vec::as_slice),
        inner.session_catalog.get(runtime_id),
    )
}

fn store_input_state_prechecked(
    inner: &mut Inner,
    runtime_id: &str,
    bundle: StoredInputState,
    next_revision: u64,
) {
    // The journal records the exact input row and index keys this changes.
    let _narrow = Narrow::begin(&[Group::InputStates, Group::IdempotencyIndex]);
    let input_id = bundle.state.input_id.clone();
    touch_runtime_entry(runtime_id, Group::InputStates, || input_id.0.to_string());
    let new_idempotency_key = bundle
        .state
        .idempotency_key
        .as_ref()
        .map(|key| key.0.clone());
    let old_idempotency_key = inner
        .input_states
        .get(runtime_id)
        .and_then(|states| states.get(&input_id))
        .and_then(|state| state.state.idempotency_key.as_ref())
        .map(|key| key.0.clone());
    let owners_empty = {
        let owners = inner
            .pending_terminal_owners
            .entry(runtime_id.to_string())
            .or_default();
        if super::input_state_is_pending_terminal_owner(&bundle.state) {
            owners.insert(input_id.0);
        } else {
            owners.remove(&input_id.0);
        }
        owners.is_empty()
    };
    if owners_empty {
        inner.pending_terminal_owners.remove(runtime_id);
    }
    let nonterminal_empty = {
        let nonterminal = inner
            .recovery_nonterminal_inputs
            .entry(runtime_id.to_string())
            .or_default();
        if super::input_state_is_recovery_nonterminal(&bundle) {
            nonterminal.insert(input_id.0);
        } else {
            nonterminal.remove(&input_id.0);
        }
        nonterminal.is_empty()
    };
    if nonterminal_empty {
        inner.recovery_nonterminal_inputs.remove(runtime_id);
    }
    inner
        .input_states
        .entry(runtime_id.to_string())
        .or_default()
        .insert(input_id.clone(), bundle);
    if old_idempotency_key != new_idempotency_key {
        let remove_empty_index = if let Some(old_key) = old_idempotency_key
            && let Some(index) = inner.input_idempotency_index.get_mut(runtime_id)
        {
            if index.get(&old_key) == Some(&input_id) {
                index.remove(&old_key);
                touch_runtime_entry(runtime_id, Group::IdempotencyIndex, || old_key.clone());
            }
            index.is_empty()
        } else {
            false
        };
        if remove_empty_index {
            inner.input_idempotency_index.remove(runtime_id);
        }
        if let Some(new_key) = new_idempotency_key {
            touch_runtime_entry(runtime_id, Group::IdempotencyIndex, || new_key.clone());
            inner
                .input_idempotency_index
                .entry(runtime_id.to_string())
                .or_default()
                .insert(new_key, input_id);
        }
    }
    inner
        .recovery_input_set_revisions
        .insert(runtime_id.to_string(), next_revision);
}

fn store_input_state(
    inner: &mut Inner,
    runtime_id: &str,
    bundle: StoredInputState,
) -> Result<(), RuntimeStoreError> {
    let next_revision = inner
        .recovery_input_set_revisions
        .get(runtime_id)
        .copied()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| {
            RuntimeStoreError::WriteFailed(format!(
                "input-set revision exhausted for runtime {runtime_id}"
            ))
        })?;
    let input_id = &bundle.state.input_id;
    if let Some(key) = bundle.state.idempotency_key.as_ref()
        && inner
            .input_idempotency_index
            .get(runtime_id)
            .and_then(|index| index.get(&key.0))
            .is_some_and(|indexed_input_id| indexed_input_id != input_id)
    {
        return Err(RuntimeStoreError::WriteFailed(format!(
            "idempotency key `{key}` already belongs to another input in runtime {runtime_id}"
        )));
    }
    store_input_state_prechecked(inner, runtime_id, bundle, next_revision);
    Ok(())
}

fn delete_input_state_prechecked(
    inner: &mut Inner,
    runtime_id: &str,
    input_id: &InputId,
    next_revision: u64,
) {
    // The journal records the exact input row and index key this removes.
    let _narrow = Narrow::begin(&[Group::InputStates, Group::IdempotencyIndex]);
    touch_runtime_entry(runtime_id, Group::InputStates, || input_id.0.to_string());
    let removed = inner
        .input_states
        .get_mut(runtime_id)
        .and_then(|states| states.shift_remove(input_id));
    let Some(removed) = removed else {
        // Prepared batches prove row presence while holding the same store
        // mutex. Treat an impossible internal mismatch as a no-op instead of
        // introducing a fallible boundary after sibling effects are visible.
        return;
    };
    if inner
        .input_states
        .get(runtime_id)
        .is_some_and(IndexMap::is_empty)
    {
        inner.input_states.remove(runtime_id);
    }
    if let Some(owners) = inner.pending_terminal_owners.get_mut(runtime_id) {
        owners.remove(&input_id.0);
        if owners.is_empty() {
            inner.pending_terminal_owners.remove(runtime_id);
        }
    }
    if let Some(nonterminal) = inner.recovery_nonterminal_inputs.get_mut(runtime_id) {
        nonterminal.remove(&input_id.0);
        if nonterminal.is_empty() {
            inner.recovery_nonterminal_inputs.remove(runtime_id);
        }
    }
    let remove_empty_index = if let Some(key) = removed.state.idempotency_key.as_ref()
        && let Some(index) = inner.input_idempotency_index.get_mut(runtime_id)
    {
        if index.get(&key.0) == Some(input_id) {
            index.remove(&key.0);
            touch_runtime_entry(runtime_id, Group::IdempotencyIndex, || key.0.clone());
        }
        index.is_empty()
    } else {
        false
    };
    if remove_empty_index {
        inner.input_idempotency_index.remove(runtime_id);
    }
    inner
        .recovery_input_set_revisions
        .insert(runtime_id.to_string(), next_revision);
}

enum MemoryInputStateMutation {
    Upsert(StoredInputState),
    Delete(InputId),
}

impl MemoryInputStateMutation {
    fn input_id(&self) -> &InputId {
        match self {
            Self::Upsert(bundle) => &bundle.state.input_id,
            Self::Delete(input_id) => input_id,
        }
    }

    fn target_idempotency_key(&self) -> Option<&str> {
        match self {
            Self::Upsert(bundle) => bundle
                .state
                .idempotency_key
                .as_ref()
                .map(|key| key.0.as_str()),
            Self::Delete(_) => None,
        }
    }
}

struct PreparedMemoryInputStateMutation {
    mutation: MemoryInputStateMutation,
    next_revision: u64,
}

/// Validate a complete in-memory input mutation set before any sibling effect
/// becomes visible.
///
/// Besides revision exhaustion and duplicate input ids, this releases and
/// reclaims idempotency keys as one logical batch. That permits valid key swaps
/// while rejecting a collision with any input outside the mutation set.
fn prepare_memory_input_state_mutations(
    inner: &Inner,
    runtime_id: &str,
    mutations: Vec<MemoryInputStateMutation>,
) -> Result<Vec<PreparedMemoryInputStateMutation>, RuntimeStoreError> {
    let mut target_ids = HashSet::with_capacity(mutations.len());
    for mutation in &mutations {
        if !target_ids.insert(mutation.input_id().clone()) {
            return Err(RuntimeStoreError::WriteFailed(format!(
                "atomic input-state mutation set repeats input {} in runtime {runtime_id}",
                mutation.input_id()
            )));
        }
        if matches!(mutation, MemoryInputStateMutation::Delete(_))
            && !inner
                .input_states
                .get(runtime_id)
                .is_some_and(|states| states.contains_key(mutation.input_id()))
        {
            return Err(RuntimeStoreError::InputRowVersionConflict {
                input_id: mutation.input_id().to_string(),
            });
        }
    }

    let mut target_keys: HashMap<String, InputId> = HashMap::new();
    for mutation in &mutations {
        let Some(key) = mutation.target_idempotency_key() else {
            continue;
        };
        if let Some(other_input_id) =
            target_keys.insert(key.to_string(), mutation.input_id().clone())
            && other_input_id != *mutation.input_id()
        {
            return Err(RuntimeStoreError::WriteFailed(format!(
                "idempotency key `{key}` is claimed by both {other_input_id} and {} in runtime {runtime_id}",
                mutation.input_id()
            )));
        }
        if let Some(existing_input_id) = inner
            .input_idempotency_index
            .get(runtime_id)
            .and_then(|index| index.get(key))
            && existing_input_id != mutation.input_id()
            && !target_ids.contains(existing_input_id)
        {
            return Err(RuntimeStoreError::WriteFailed(format!(
                "idempotency key `{key}` already belongs to input {existing_input_id} outside the atomic mutation set for runtime {runtime_id}"
            )));
        }
    }

    let current_revision = inner
        .recovery_input_set_revisions
        .get(runtime_id)
        .copied()
        .unwrap_or(0);
    let mutation_count = u64::try_from(mutations.len()).map_err(|_| {
        RuntimeStoreError::WriteFailed(format!(
            "input-set mutation count does not fit the revision for runtime {runtime_id}"
        ))
    })?;
    current_revision
        .checked_add(mutation_count)
        .ok_or_else(|| {
            RuntimeStoreError::WriteFailed(format!(
                "input-set revision exhausted for runtime {runtime_id}"
            ))
        })?;

    mutations
        .into_iter()
        .enumerate()
        .map(|(index, mutation)| {
            let offset = u64::try_from(index + 1).map_err(|_| {
                RuntimeStoreError::WriteFailed(format!(
                    "input-set mutation ordinal does not fit the revision for runtime {runtime_id}"
                ))
            })?;
            Ok(PreparedMemoryInputStateMutation {
                mutation,
                next_revision: current_revision + offset,
            })
        })
        .collect()
}

/// Apply a previously validated input batch while retaining the same store
/// mutex. No fallible work remains here, so a larger boundary can safely write
/// its other effects before or after this call.
fn apply_prepared_memory_input_state_mutations(
    inner: &mut Inner,
    runtime_id: &str,
    prepared: Vec<PreparedMemoryInputStateMutation>,
) {
    // The journal records the exact index keys this removes; the row
    // helpers below record their own rows and keys.
    let _narrow = Narrow::begin(&[Group::IdempotencyIndex]);
    let remove_empty_index = if let Some(index) = inner.input_idempotency_index.get_mut(runtime_id)
    {
        for mutation in &prepared {
            let input_id = mutation.mutation.input_id();
            let old_key = inner
                .input_states
                .get(runtime_id)
                .and_then(|states| states.get(input_id))
                .and_then(|bundle| bundle.state.idempotency_key.as_ref())
                .map(|key| key.0.as_str());
            if let Some(old_key) = old_key
                && Some(old_key) != mutation.mutation.target_idempotency_key()
                && index.get(old_key) == Some(input_id)
            {
                index.remove(old_key);
                touch_runtime_entry(runtime_id, Group::IdempotencyIndex, || old_key.to_string());
            }
        }
        index.is_empty()
    } else {
        false
    };
    if remove_empty_index {
        inner.input_idempotency_index.remove(runtime_id);
    }

    for prepared in prepared {
        match prepared.mutation {
            MemoryInputStateMutation::Upsert(bundle) => {
                store_input_state_prechecked(inner, runtime_id, bundle, prepared.next_revision);
            }
            MemoryInputStateMutation::Delete(input_id) => {
                delete_input_state_prechecked(inner, runtime_id, &input_id, prepared.next_revision);
            }
        }
    }
}

/// Ops lifecycle state, kept apart from [`Inner`] (#1654).
///
/// The ops lifecycle persistence worker writes here while a terminal
/// transition holds its runtime thread for the worker's reply. Any task can
/// hold `inner` across an await; if the worker needed `inner`, a task holding
/// it on the blocked thread could never resume to release it, and the thread
/// would never wake. So this lock is a std mutex, held only for short sections
/// that never await, and it never waits on `inner`. Lock order where both are
/// needed (`commit_unregister_finalization`): `inner`, then this.
#[derive(Debug)]
struct OpsLifecycleState {
    /// Persisted ops lifecycle snapshots.
    snapshots: Tracked<String, PersistedOpsSnapshot>,
    /// Exact ops epochs retired by atomic unregister finalization. Tombstones
    /// outlive row deletion so detached callbacks cannot resurrect them.
    retired_epochs: TrackedSet<(String, meerkat_core::RuntimeEpochId)>,
}

impl Default for OpsLifecycleState {
    fn default() -> Self {
        Self {
            snapshots: Tracked::new(Group::OpsSnapshots, journal::whole_runtime),
            retired_epochs: TrackedSet::new(Group::OpsRetiredEpochs, journal::retired_epoch),
        }
    }
}

/// The in-memory service-call audit log: each key's observations, oldest
/// first.
type ServiceCallAuditLog = BTreeMap<
    super::ServiceCallAuditKey,
    Vec<meerkat_authorization_contracts::audit::StoredAuthorizationAuditObservation>,
>;

/// An observer of every service-call audit append a store is asked for
/// (test support).
#[cfg(any(test, feature = "test-support"))]
pub type ServiceCallAuditAppendObserver = Arc<dyn Fn(&super::ServiceCallAuditBatch) + Send + Sync>;

/// Test support: what the next service-call audit appends do.
#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
struct ServiceCallAuditFaults {
    /// Each append first calls this, with the batch it was asked to write.
    observer: Option<ServiceCallAuditAppendObserver>,
    /// The next appends to refuse, and the error they answer; nothing is
    /// written for a refused append.
    refuse: Option<(usize, RuntimeStoreError)>,
    /// The next append for this key signals the first notify, then waits
    /// for the second before it does anything else.
    block: Option<(super::ServiceCallAuditKey, InputStateBatchCasTestBlock)>,
}

#[cfg(any(test, feature = "test-support"))]
impl std::fmt::Debug for ServiceCallAuditFaults {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServiceCallAuditFaults")
    }
}

/// The in-memory scoped tool grant tables.
#[derive(Debug, Default)]
struct ToolGrantTables {
    /// Each grant's subject key and stored row, by grant id.
    grants: BTreeMap<String, (String, Vec<u8>)>,
    /// Each subject's audit rows, oldest first, so a row's sequence is its
    /// index. Append-only.
    audit: BTreeMap<String, Vec<Vec<u8>>>,
    #[cfg(any(test, feature = "test-support"))]
    lose_insert_ack: bool,
}

impl ToolGrantTables {
    fn append_audit(
        &mut self,
        subject_key: &str,
        audit_rows: &[Vec<u8>],
    ) -> Result<(), RuntimeStoreError> {
        if audit_rows.is_empty() {
            return Ok(());
        }
        let rows = self.audit.entry(subject_key.to_string()).or_default();
        rows.try_reserve(audit_rows.len())
            .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
        rows.extend(audit_rows.iter().cloned());
        Ok(())
    }
}

/// Test support: the self-fence an [`InMemoryRuntimeStore`] reports
/// ([`InMemoryRuntimeStore::set_self_fence_for_test`]), shared by every clone
/// of the store.
#[cfg(any(test, feature = "test-support"))]
#[derive(Clone, Default)]
struct SelfFenceForTest(Arc<StdMutex<Option<Arc<dyn meerkat_core::host_store::SelfFence>>>>);

#[cfg(any(test, feature = "test-support"))]
impl std::fmt::Debug for SelfFenceForTest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelfFenceForTest").finish_non_exhaustive()
    }
}

/// Test support: one machine lifecycle commit held where it starts
/// ([`InMemoryRuntimeStore::hold_next_machine_lifecycle_commit`]).
#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct HeldMachineLifecycleCommit {
    reached: Arc<crate::tokio::sync::Semaphore>,
    release: Arc<crate::tokio::sync::Semaphore>,
}

#[cfg(test)]
impl HeldMachineLifecycleCommit {
    /// Wait until the held commit has started.
    pub(crate) async fn reached(&self) {
        if let Ok(permit) = self.reached.acquire().await {
            permit.forget();
        }
    }

    /// Let the held commit go on.
    pub(crate) fn release(&self) {
        self.release.add_permits(1);
    }
}

/// In-memory runtime store. Thread-safe: the image is behind its
/// `ImageLock`, taken for one step at a time, and the ops lifecycle state
/// is behind its own std mutex (see `OpsLifecycleState`).
#[derive(Debug, Clone)]
pub struct InMemoryRuntimeStore {
    // Created once with the actual shared memory backend. Derived Clone keeps
    // this same mechanical owner along with the same row-state Inner.
    execution_custody: super::RuntimeStoreExecutionCustody,
    inner: Arc<ImageLock<Inner>>,
    ops_lifecycle: Arc<StdMutex<OpsLifecycleState>>,
    auth_oauth_flow_snapshot: Arc<StdMutex<Option<Vec<u8>>>>,
    /// The service-call audit log: each key's rows, oldest first, so a
    /// row's sequence is its index. Append-only.
    service_call_audit: Arc<StdMutex<ServiceCallAuditLog>>,
    /// Test support: scripted outcomes of service-call audit appends.
    #[cfg(any(test, feature = "test-support"))]
    service_call_audit_faults: Arc<StdMutex<ServiceCallAuditFaults>>,
    /// The scoped tool grant rows and their audit logs.
    tool_grants: Arc<StdMutex<ToolGrantTables>>,
    // Ordinary writers share this lock. A retirement holds it exclusively
    // through the read and staging, across clones of the same memory store.
    tool_grant_writers: Arc<crate::tokio::sync::RwLock<()>>,
    /// Test support: while set, every scoped tool grant method fails with
    /// this cause and writes nothing.
    #[cfg(any(test, feature = "test-support"))]
    tool_grant_failure: Arc<StdMutex<Option<String>>>,
    /// Test support: the scoped tool grant subjects whose every method fails,
    /// each with its cause, writing nothing.
    #[cfg(any(test, feature = "test-support"))]
    tool_grant_subject_failures: Arc<StdMutex<BTreeMap<String, String>>>,
    /// Test support: how many more scoped tool grant compare-and-put calls
    /// find the row changed by another writer.
    #[cfg(any(test, feature = "test-support"))]
    tool_grant_conflicts: Arc<StdMutex<usize>>,
    #[cfg(test)]
    auth_oauth_flow_store_calls: Arc<AtomicUsize>,
    #[cfg(test)]
    machine_lifecycle_fenced_cas_calls: Arc<AtomicUsize>,
    #[cfg(test)]
    ops_lifecycle_persist_before: Arc<StdMutex<Option<InputStateBatchCasTestBlock>>>,
    #[cfg(test)]
    atomic_input_persist_before: Arc<StdMutex<Option<InputStateBatchCasTestBlock>>>,
    #[cfg(test)]
    atomic_input_persist_ack_loss: Arc<std::sync::atomic::AtomicBool>,
    /// What the next atomic input persists answer, one each in order, before
    /// they write anything, and how long each waits before it answers.
    #[cfg(test)]
    atomic_input_persist_refusals:
        Arc<StdMutex<std::collections::VecDeque<(std::time::Duration, RuntimeStoreError)>>>,
    /// The attempts of the one atomic input write a test asked to have
    /// counted.
    #[cfg(test)]
    counted_atomic_input_write: Arc<StdMutex<CountedAtomicInputWrite>>,
    #[cfg(test)]
    unregister_finalization_outcome_unknown: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    input_state_batch_cas_before: Arc<StdMutex<Option<InputStateBatchCasTestBlock>>>,
    #[cfg(test)]
    input_state_batch_cas_after_commit: Arc<StdMutex<Option<InputStateBatchCasTestBlock>>>,
    #[cfg(test)]
    machine_lifecycle_commit_after_commit: Arc<StdMutex<Option<InputStateBatchCasTestBlock>>>,
    #[cfg(test)]
    machine_lifecycle_load_before: Arc<StdMutex<Option<InputStateBatchCasTestBlock>>>,
    #[cfg(test)]
    machine_lifecycle_load_calls: Arc<AtomicUsize>,
    /// Raw committed WholeBlob byte loads, and whether they report
    /// `Unsupported` (the fallback path of callers that cannot get raw bytes).
    #[cfg(test)]
    committed_whole_blob_bytes_loads: Arc<AtomicUsize>,
    #[cfg(test)]
    committed_whole_blob_bytes_unsupported: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(test)]
    machine_lifecycle_load_panics_remaining: Arc<AtomicUsize>,
    #[cfg(test)]
    machine_lifecycle_cas_conflicts_remaining: Arc<AtomicUsize>,
    #[cfg(any(test, feature = "test-support"))]
    machine_lifecycle_observe_errors_remaining: Arc<AtomicUsize>,
    #[cfg(any(test, feature = "test-support"))]
    machine_lifecycle_commit_errors_remaining: Arc<AtomicUsize>,
    #[cfg(test)]
    machine_lifecycle_commit_ack_losses_remaining: Arc<AtomicUsize>,
    #[cfg(test)]
    machine_lifecycle_commit_hold: Arc<StdMutex<Option<HeldMachineLifecycleCommit>>>,
    #[cfg(test)]
    machine_lifecycle_commit_fail_after: Arc<StdMutex<Option<usize>>>,
    #[cfg(any(test, feature = "test-support"))]
    direct_member_high_water_before: Arc<StdMutex<Option<InputStateBatchCasTestBlock>>>,
    /// Candidate bytes shipped into the snapshot byte-equality compare.
    /// Observability seam for the length-gate regression tests only.
    #[cfg(test)]
    snapshot_byte_probe_bytes: Arc<std::sync::atomic::AtomicU64>,
    /// While set, a read of a WholeBlob provisional tail fails, as a store
    /// that cannot be read answers it.
    #[cfg(any(test, feature = "test-support"))]
    whole_blob_provisional_tail_reads_refused: Arc<std::sync::atomic::AtomicBool>,
    /// The self-fence a row set for the store to report.
    #[cfg(any(test, feature = "test-support"))]
    self_fence_for_test: SelfFenceForTest,
}

impl InMemoryRuntimeStore {
    /// Test support: call `observer` with every service-call audit batch
    /// this store is asked to append, before the append is decided.
    #[cfg(any(test, feature = "test-support"))]
    pub fn observe_service_call_audit_appends_for_test(
        &self,
        observer: ServiceCallAuditAppendObserver,
    ) {
        if let Ok(mut faults) = self.service_call_audit_faults.lock() {
            faults.observer = Some(observer);
        }
    }

    /// Test support: refuse the next `appends` service-call audit appends
    /// with `error`, writing nothing for them (`Unsupported` stands for a
    /// store without the log).
    #[cfg(any(test, feature = "test-support"))]
    pub fn refuse_service_call_audit_appends_for_test(
        &self,
        appends: usize,
        error: RuntimeStoreError,
    ) {
        if let Ok(mut faults) = self.service_call_audit_faults.lock() {
            faults.refuse = (appends > 0).then_some((appends, error));
        }
    }

    /// Test support: the next service-call audit append for `key` signals
    /// `entered`, then waits for `release` before it is decided or written.
    /// Appends for other keys go on meanwhile.
    #[cfg(any(test, feature = "test-support"))]
    pub fn block_next_service_call_audit_append_for_test(
        &self,
        key: super::ServiceCallAuditKey,
        entered: Arc<crate::tokio::sync::Notify>,
        release: Arc<crate::tokio::sync::Notify>,
    ) {
        if let Ok(mut faults) = self.service_call_audit_faults.lock() {
            faults.block = Some((key, (entered, release)));
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    fn take_service_call_audit_block(
        &self,
        key: &super::ServiceCallAuditKey,
    ) -> Option<InputStateBatchCasTestBlock> {
        let mut faults = self.service_call_audit_faults.lock().ok()?;
        if faults
            .block
            .as_ref()
            .is_some_and(|(blocked, _)| blocked == key)
        {
            return faults.block.take().map(|(_, block)| block);
        }
        None
    }

    #[cfg(any(test, feature = "test-support"))]
    fn scripted_service_call_audit_append(
        &self,
        batch: &super::ServiceCallAuditBatch,
    ) -> Result<(), RuntimeStoreError> {
        let (observer, refusal) = {
            let mut faults = self.service_call_audit_faults.lock().map_err(|_| {
                RuntimeStoreError::WriteFailed("service call audit faults poisoned".into())
            })?;
            let refusal = match faults.refuse.take() {
                Some((remaining, error)) => {
                    if remaining > 1 {
                        faults.refuse = Some((remaining - 1, error.clone()));
                    }
                    Some(error)
                }
                None => None,
            };
            (faults.observer.clone(), refusal)
        };
        if let Some(observer) = observer {
            observer(batch);
        }
        refusal.map_or(Ok(()), Err)
    }

    /// Test support: while `cause` is set, every scoped tool grant method
    /// fails with it (a read as `ReadFailed`, a write as `WriteFailed`) and
    /// writes nothing; `None` ends the failure.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_tool_grant_store_for_test(&self, cause: Option<&str>) {
        if let Ok(mut failure) = self.tool_grant_failure.lock() {
            *failure = cause.map(str::to_string);
        }
    }

    /// Report a write failure after the next grant insert and its audit
    /// rows have landed, as when the caller loses the acknowledgement.
    #[cfg(any(test, feature = "test-support"))]
    pub fn lose_tool_grant_insert_ack_for_test(&self) {
        self.tool_grants
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .lose_insert_ack = true;
    }

    /// The scripted failure of a scoped tool grant method, when one is set.
    fn tool_grant_failure(&self, write: bool) -> Result<(), RuntimeStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(cause) = self
            .tool_grant_failure
            .lock()
            .map_err(|_| RuntimeStoreError::ReadFailed("tool grant faults poisoned".into()))?
            .clone()
        {
            return Err(if write {
                RuntimeStoreError::WriteFailed(cause)
            } else {
                RuntimeStoreError::ReadFailed(cause)
            });
        }
        let _ = write;
        Ok(())
    }

    /// Test support: while `cause` is set, every scoped tool grant method of
    /// the subject `subject_key` fails with it (a read as `ReadFailed`, a
    /// write as `WriteFailed`) and writes nothing, the other subjects' as
    /// before; `None` ends that subject's failure.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_tool_grant_subject_for_test(&self, subject_key: &str, cause: Option<&str>) {
        if let Ok(mut failures) = self.tool_grant_subject_failures.lock() {
            match cause {
                Some(cause) => {
                    failures.insert(subject_key.to_string(), cause.to_string());
                }
                None => {
                    failures.remove(subject_key);
                }
            }
        }
    }

    /// Test support: each of the next `count` scoped tool grant
    /// compare-and-put calls finds the row changed by another writer and
    /// writes nothing, as a concurrent writer that won would; `0` ends them.
    #[cfg(any(test, feature = "test-support"))]
    pub fn conflict_tool_grant_writes_for_test(&self, count: usize) {
        if let Ok(mut conflicts) = self.tool_grant_conflicts.lock() {
            *conflicts = count;
        }
    }

    /// The scripted failure of a scoped tool grant method of `subject_key`,
    /// when one is set for that subject.
    fn tool_grant_subject_failure(
        &self,
        subject_key: &str,
        write: bool,
    ) -> Result<(), RuntimeStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(cause) = self
            .tool_grant_subject_failures
            .lock()
            .map_err(|_| RuntimeStoreError::ReadFailed("tool grant faults poisoned".into()))?
            .get(subject_key)
            .cloned()
        {
            return Err(if write {
                RuntimeStoreError::WriteFailed(cause)
            } else {
                RuntimeStoreError::ReadFailed(cause)
            });
        }
        let _ = (subject_key, write);
        Ok(())
    }

    /// Whether a scripted conflict takes this compare-and-put, consuming it.
    fn take_tool_grant_conflict(&self) -> Result<bool, RuntimeStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        {
            let mut conflicts = self
                .tool_grant_conflicts
                .lock()
                .map_err(|_| RuntimeStoreError::WriteFailed("tool grant faults poisoned".into()))?;
            if *conflicts > 0 {
                *conflicts -= 1;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn lock_tool_grants(
        &self,
        write: bool,
    ) -> Result<std::sync::MutexGuard<'_, ToolGrantTables>, RuntimeStoreError> {
        self.tool_grant_failure(write)?;
        self.tool_grants.lock().map_err(|_| {
            let cause = "tool grant tables poisoned".to_string();
            if write {
                RuntimeStoreError::WriteFailed(cause)
            } else {
                RuntimeStoreError::ReadFailed(cause)
            }
        })
    }

    #[cfg(test)]
    pub(crate) fn auth_oauth_flow_store_calls(&self) -> usize {
        self.auth_oauth_flow_store_calls.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn machine_lifecycle_fenced_cas_calls(&self) -> usize {
        self.machine_lifecycle_fenced_cas_calls
            .load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn block_next_ops_lifecycle_persist(
        &self,
        entered: Arc<crate::tokio::sync::Notify>,
        release: Arc<crate::tokio::sync::Notify>,
    ) {
        *self
            .ops_lifecycle_persist_before
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered, release));
    }

    #[cfg(test)]
    pub(crate) fn block_next_atomic_input_persist(
        &self,
        entered: Arc<crate::tokio::sync::Notify>,
        release: Arc<crate::tokio::sync::Notify>,
    ) {
        *self
            .atomic_input_persist_before
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered, release));
    }

    #[cfg(test)]
    pub(crate) fn lose_next_atomic_input_persist_acknowledgement(&self) {
        self.atomic_input_persist_ack_loss
            .store(true, Ordering::Release);
    }

    /// Make the next atomic input persists answer `refusals`, one each in
    /// order, and write nothing. The persists after them write as usual.
    #[cfg(test)]
    pub(crate) fn refuse_next_atomic_input_persists(
        &self,
        refusals: impl IntoIterator<Item = RuntimeStoreError>,
    ) {
        self.atomic_input_persist_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(
                refusals
                    .into_iter()
                    .map(|refusal| (std::time::Duration::ZERO, refusal)),
            );
    }

    /// Make the atomic input persist after the scripted ones answer `refusal`
    /// only when `wait` has passed, and write nothing: a store that waits out
    /// a busy database before it says that the write did not begin.
    #[cfg(test)]
    pub(crate) fn refuse_next_atomic_input_persist_after(
        &self,
        wait: std::time::Duration,
        refusal: RuntimeStoreError,
    ) {
        self.atomic_input_persist_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back((wait, refusal));
    }

    /// Drop the scripted refusals that no atomic input persist has taken.
    #[cfg(test)]
    pub(crate) fn clear_atomic_input_persist_refusals(&self) {
        self.atomic_input_persist_refusals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
    }

    /// Count the attempts of the next atomic input write, and of that write
    /// only: every atomic input persist from this call up to and including
    /// the first one that no scripted refusal answers. A write is over with
    /// the attempt the store takes. What the store is asked for after it
    /// belongs to another write, such as a runtime loop's staging of the
    /// input an admission has just written, and is not counted.
    #[cfg(test)]
    pub(crate) fn count_next_atomic_input_write(&self) {
        *self
            .counted_atomic_input_write
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = CountedAtomicInputWrite {
            counting: true,
            attempts: 0,
        };
    }

    /// How many attempts the write counted since
    /// [`Self::count_next_atomic_input_write`] has made, refused ones
    /// included.
    #[cfg(test)]
    pub(crate) fn counted_atomic_input_write_attempts(&self) -> usize {
        self.counted_atomic_input_write
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .attempts
    }

    /// Answer the next unregister finalization with an unknown outcome,
    /// committing nothing: its unregister keeps the final transition for a
    /// retry, and the registration refuses lifecycle mutations until then.
    #[cfg(test)]
    pub(crate) fn report_next_unregister_finalization_outcome_unknown(&self) {
        self.unregister_finalization_outcome_unknown
            .store(true, Ordering::Release);
    }

    /// Report `fence` as this store's self-fence
    /// ([`RuntimeStore::self_fence`]) on every clone of the store, or none
    /// again: a store whose writes hold a host store fence, for rows of the
    /// runtime's waits at a store fence gap. The store's own writes do not
    /// consult it.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn set_self_fence_for_test(
        &self,
        fence: Option<Arc<dyn meerkat_core::host_store::SelfFence>>,
    ) {
        *self
            .self_fence_for_test
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = fence;
    }

    /// Keep every store operation out of the shared state, as a controller
    /// custody does, until the answer is dropped. Test support for the
    /// persistence-wait deadlock shape (#1654).
    #[cfg(test)]
    pub(crate) async fn hold_state_lock_for_test(&self) -> impl Drop + '_ {
        self.inner.custody().await
    }

    /// Point `key` of `runtime_id`'s input idempotency index at `input_id`,
    /// touching no input row: an index entry its store cannot prove. Test
    /// support for readers that must refuse an uncertain index.
    #[cfg(test)]
    pub(crate) async fn point_input_idempotency_key_for_test(
        &self,
        runtime_id: &LogicalRuntimeId,
        key: &IdempotencyKey,
        input_id: &InputId,
    ) {
        self.inner
            .lock()
            .await
            .input_idempotency_index
            .entry(runtime_id.0.clone())
            .or_default()
            .insert(key.0.clone(), input_id.clone());
    }

    /// Install committed WholeBlob body bytes verbatim, bypassing every
    /// writer-side guard, so recovery tests can start from a document the
    /// current decoder refuses. The authority advances exactly as a real
    /// commit would.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn inject_committed_whole_blob_bytes_for_test(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_id: &meerkat_core::types::SessionId,
        bytes: Vec<u8>,
    ) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
        let blob_sha256 = whole_blob_body_sha256(&bytes);
        let mut inner = self.inner.lock().await;
        let authority = issue_whole_blob_store_authority(
            inner.session_authorities.get(&runtime_id.0),
            session_id,
            &blob_sha256,
        )?;
        inner.sessions.insert(runtime_id.0.clone(), Arc::new(bytes));
        inner
            .session_authorities
            .insert(runtime_id.0.clone(), authority.clone());
        Ok(authority)
    }

    pub fn new() -> Self {
        Self {
            execution_custody: super::RuntimeStoreExecutionCustody::new(),
            inner: Arc::new(ImageLock::new(Inner::default())),
            ops_lifecycle: Arc::new(StdMutex::new(OpsLifecycleState::default())),
            auth_oauth_flow_snapshot: Arc::new(StdMutex::new(None)),
            service_call_audit: Arc::new(StdMutex::new(ServiceCallAuditLog::new())),
            #[cfg(any(test, feature = "test-support"))]
            service_call_audit_faults: Arc::new(StdMutex::new(ServiceCallAuditFaults::default())),
            tool_grants: Arc::new(StdMutex::new(ToolGrantTables::default())),
            tool_grant_writers: Arc::new(crate::tokio::sync::RwLock::new(())),
            #[cfg(any(test, feature = "test-support"))]
            tool_grant_failure: Arc::new(StdMutex::new(None)),
            #[cfg(any(test, feature = "test-support"))]
            tool_grant_subject_failures: Arc::new(StdMutex::new(BTreeMap::new())),
            #[cfg(any(test, feature = "test-support"))]
            tool_grant_conflicts: Arc::new(StdMutex::new(0)),
            #[cfg(test)]
            auth_oauth_flow_store_calls: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            machine_lifecycle_fenced_cas_calls: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            ops_lifecycle_persist_before: Arc::new(StdMutex::new(None)),
            #[cfg(test)]
            atomic_input_persist_before: Arc::new(StdMutex::new(None)),
            #[cfg(test)]
            atomic_input_persist_ack_loss: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            #[cfg(test)]
            atomic_input_persist_refusals: Arc::new(StdMutex::new(
                std::collections::VecDeque::new(),
            )),
            #[cfg(test)]
            counted_atomic_input_write: Arc::new(StdMutex::new(CountedAtomicInputWrite::default())),
            #[cfg(test)]
            unregister_finalization_outcome_unknown: Arc::new(std::sync::atomic::AtomicBool::new(
                false,
            )),
            #[cfg(test)]
            input_state_batch_cas_before: Arc::new(StdMutex::new(None)),
            #[cfg(test)]
            input_state_batch_cas_after_commit: Arc::new(StdMutex::new(None)),
            #[cfg(test)]
            machine_lifecycle_commit_after_commit: Arc::new(StdMutex::new(None)),
            #[cfg(test)]
            machine_lifecycle_load_before: Arc::new(StdMutex::new(None)),
            #[cfg(test)]
            machine_lifecycle_load_calls: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            committed_whole_blob_bytes_loads: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            committed_whole_blob_bytes_unsupported: Arc::new(std::sync::atomic::AtomicBool::new(
                false,
            )),
            #[cfg(test)]
            machine_lifecycle_load_panics_remaining: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            machine_lifecycle_cas_conflicts_remaining: Arc::new(AtomicUsize::new(0)),
            #[cfg(any(test, feature = "test-support"))]
            machine_lifecycle_observe_errors_remaining: Arc::new(AtomicUsize::new(0)),
            #[cfg(any(test, feature = "test-support"))]
            machine_lifecycle_commit_errors_remaining: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            machine_lifecycle_commit_ack_losses_remaining: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            machine_lifecycle_commit_hold: Arc::new(StdMutex::new(None)),
            #[cfg(test)]
            machine_lifecycle_commit_fail_after: Arc::new(StdMutex::new(None)),
            #[cfg(any(test, feature = "test-support"))]
            direct_member_high_water_before: Arc::new(StdMutex::new(None)),
            #[cfg(test)]
            snapshot_byte_probe_bytes: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            #[cfg(any(test, feature = "test-support"))]
            whole_blob_provisional_tail_reads_refused: Arc::new(
                std::sync::atomic::AtomicBool::new(false),
            ),
            #[cfg(any(test, feature = "test-support"))]
            self_fence_for_test: SelfFenceForTest::default(),
        }
    }

    /// Test support: while `refused`, every read of a WholeBlob provisional
    /// tail fails as a store that cannot be read answers it (`ReadFailed`);
    /// the tail itself is untouched, and `false` ends the failure.
    #[cfg(any(test, feature = "test-support"))]
    pub fn refuse_whole_blob_provisional_tail_reads_for_test(&self, refused: bool) {
        self.whole_blob_provisional_tail_reads_refused
            .store(refused, Ordering::SeqCst);
    }

    /// Total candidate bytes this store has shipped into the snapshot
    /// byte-equality compare. Length-gate regression tests only.
    #[cfg(test)]
    pub(crate) fn snapshot_byte_probe_bytes(&self) -> u64 {
        self.snapshot_byte_probe_bytes
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn block_next_input_state_batch_cas_before_mutation(
        &self,
        entered: Arc<crate::tokio::sync::Notify>,
        release: Arc<crate::tokio::sync::Notify>,
    ) {
        *self
            .input_state_batch_cas_before
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered, release));
    }

    /// Pause one real receiver admission for cross-crate custody regressions.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn block_next_direct_member_high_water_admission(
        &self,
        entered: Arc<crate::tokio::sync::Notify>,
        release: Arc<crate::tokio::sync::Notify>,
    ) {
        *self
            .direct_member_high_water_before
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered, release));
    }

    #[cfg(test)]
    pub(crate) fn block_next_input_state_batch_cas_after_commit(
        &self,
        entered: Arc<crate::tokio::sync::Notify>,
        release: Arc<crate::tokio::sync::Notify>,
    ) {
        *self
            .input_state_batch_cas_after_commit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered, release));
    }

    /// Hold the next machine lifecycle commit right after it committed,
    /// before it returns, until `release` is notified.
    #[cfg(test)]
    pub(crate) fn block_next_machine_lifecycle_commit_after_commit(
        &self,
        entered: Arc<crate::tokio::sync::Notify>,
        release: Arc<crate::tokio::sync::Notify>,
    ) {
        *self
            .machine_lifecycle_commit_after_commit
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered, release));
    }

    #[cfg(test)]
    pub(crate) fn block_next_machine_lifecycle_load(
        &self,
        entered: Arc<crate::tokio::sync::Notify>,
        release: Arc<crate::tokio::sync::Notify>,
    ) {
        *self
            .machine_lifecycle_load_before
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered, release));
    }

    #[cfg(test)]
    pub(crate) fn committed_whole_blob_bytes_loads(&self) -> usize {
        self.committed_whole_blob_bytes_loads
            .load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn report_committed_whole_blob_bytes_unsupported(&self) {
        self.committed_whole_blob_bytes_unsupported
            .store(true, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn machine_lifecycle_load_calls(&self) -> usize {
        self.machine_lifecycle_load_calls.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn panic_next_machine_lifecycle_load(&self) {
        self.machine_lifecycle_load_panics_remaining
            .fetch_add(1, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) async fn seed_machine_lifecycle_raw(
        &self,
        runtime_id: &LogicalRuntimeId,
        bytes: Vec<u8>,
    ) {
        self.inner
            .lock()
            .await
            .runtime_lifecycle
            .insert(runtime_id.0.clone(), bytes);
    }

    #[cfg(test)]
    pub(crate) fn conflict_next_machine_lifecycle_cas(&self) {
        self.machine_lifecycle_cas_conflicts_remaining
            .fetch_add(1, Ordering::SeqCst);
    }

    /// Test support: fail the store's next machine lifecycle observation
    /// (every clone of the store shares the count) with a read failure.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn fail_next_machine_lifecycle_observation(&self) {
        self.machine_lifecycle_observe_errors_remaining
            .fetch_add(1, Ordering::SeqCst);
    }

    /// Test support: fail the store's next machine lifecycle commit (every
    /// clone of the store shares the count) with a write failure, and write
    /// nothing.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn fail_next_machine_lifecycle_commit(&self) {
        self.machine_lifecycle_commit_errors_remaining
            .fetch_add(1, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn lose_next_machine_lifecycle_commit_acknowledgement(&self) {
        self.machine_lifecycle_commit_ack_losses_remaining
            .fetch_add(1, Ordering::SeqCst);
    }

    /// Test support: hold the store's next machine lifecycle commit where
    /// it starts, with nothing written, until the returned hold is
    /// released. A failure armed with
    /// [`Self::fail_next_machine_lifecycle_commit`] is judged after the
    /// hold.
    #[cfg(test)]
    pub(crate) fn hold_next_machine_lifecycle_commit(&self) -> HeldMachineLifecycleCommit {
        let held = HeldMachineLifecycleCommit {
            reached: Arc::new(crate::tokio::sync::Semaphore::new(0)),
            release: Arc::new(crate::tokio::sync::Semaphore::new(0)),
        };
        *self
            .machine_lifecycle_commit_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(held.clone());
        held
    }

    /// Test support: let the store's next `landing` machine lifecycle
    /// commits land and fail the one after them with a write failure,
    /// writing nothing for it. Judged after a hold and before a failure
    /// armed with [`Self::fail_next_machine_lifecycle_commit`].
    #[cfg(test)]
    pub(crate) fn fail_machine_lifecycle_commit_after(&self, landing: usize) {
        *self
            .machine_lifecycle_commit_fail_after
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(landing);
    }

    async fn commit_session_snapshot_inner(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobSnapshot,
    ) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
        if &LogicalRuntimeId::for_session(prepared.session().id()) != runtime_id {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: format!(
                    "WholeBlob payload session {} does not bind this runtime",
                    prepared.session().id()
                ),
            });
        }
        let mut inner = self.inner.lock().await;
        ensure_compaction_intents_already_outboxed(&inner, runtime_id, prepared.session())?;
        commit_prepared_whole_blob_snapshot_locked(&mut inner, runtime_id, prepared)
    }

    async fn atomic_apply_prepared_whole_blob(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared_session: Option<PreparedWholeBlobSnapshot>,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: Option<meerkat_core::types::SessionId>,
        tail_admission: super::ReceiptOnlyTailAdmission,
    ) -> Result<Option<WholeBlobStoreAuthority>, RuntimeStoreError> {
        let rid = runtime_id.0.clone();
        let compaction_intents = prepared_session
            .as_ref()
            .map(|prepared| super::validated_compaction_projection_intents(prepared.session()))
            .transpose()?
            .unwrap_or_default();
        if let (Some(prepared), Some(session_store_key)) =
            (prepared_session.as_ref(), session_store_key.as_ref())
            && prepared.session().id() != session_store_key
        {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: session_store_key.clone(),
                actual: prepared.session().id().clone(),
            });
        }

        let input_updates = input_updates
            .into_iter()
            .map(InputStatePersistenceRecord::into_stored_and_expected)
            .collect::<Vec<_>>();
        let key = ReceiptKey {
            runtime_id: rid.clone(),
            run_id: receipt.run_id.clone(),
            sequence: receipt.sequence,
        };
        let mut inner = self.inner.lock().await;
        // Only a mid-run checkpoint receipt of the tail's own run commits
        // beside it; any other receipt-only boundary would bypass the
        // store-owned candidate.
        if prepared_session.is_none()
            && let Some(tail) = inner.whole_blob_provisional_tails.get(&rid)
            && !tail_admission.admits(&receipt.run_id, tail.authority.run_id())
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: rid,
                detail: "receipt-only boundary cannot bypass a store-owned WholeBlob candidate"
                    .to_string(),
            });
        }
        if let Some(existing) = inner.compaction_projection_outbox.get(&rid) {
            for intent in &compaction_intents {
                if let Some(entry) = existing.get(&intent.projection) {
                    if entry.finalized {
                        return Err(RuntimeStoreError::WriteFailed(format!(
                            "atomic session snapshot replays finalized compaction intent {}",
                            intent.projection.revision()
                        )));
                    }
                    if entry.intent != *intent {
                        return Err(RuntimeStoreError::WriteFailed(format!(
                            "conflicting compaction outbox intent for rewrite {}",
                            intent.projection.revision()
                        )));
                    }
                }
            }
        }
        if inner.receipts.contains_key(&key) {
            return Err(RuntimeStoreError::WriteFailed(format!(
                "boundary receipt already exists for runtime '{}' run {} sequence {}",
                runtime_id, receipt.run_id, receipt.sequence
            )));
        }
        precheck_fenced_input_updates(inner.input_states.get(&rid), &input_updates)?;
        let prepared_input_mutations = prepare_memory_input_state_mutations(
            &inner,
            &rid,
            input_updates
                .into_iter()
                .map(|(bundle, _expected)| MemoryInputStateMutation::Upsert(bundle))
                .collect(),
        )?;

        // The body/authority promotion is the final fallible step before any
        // other mutation. Everything below is infallible under this lock, so a
        // stale base/run/candidate cannot leave a partial receipt or outbox.
        let authority = prepared_session
            .map(|prepared| {
                commit_prepared_whole_blob_snapshot_locked(&mut inner, runtime_id, prepared)
            })
            .transpose()?;
        let outbox = inner
            .compaction_projection_outbox
            .entry(rid.clone())
            .or_default();
        for intent in compaction_intents {
            outbox
                .entry(intent.projection.clone())
                .or_insert(CompactionOutboxEntry {
                    intent,
                    finalized: false,
                });
        }
        inner.receipts.insert(key, receipt);
        apply_prepared_memory_input_state_mutations(&mut inner, &rid, prepared_input_mutations);
        Ok(authority)
    }

    async fn atomic_apply_prepared_whole_blob_with_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobSnapshot,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
        if prepared.session().id() != &session_store_key {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: session_store_key,
                actual: prepared.session().id().clone(),
            });
        }
        let rid = runtime_id.0.clone();
        let compaction_intents =
            super::validated_compaction_projection_intents(prepared.session())?;
        let machine_lifecycle_record = machine_lifecycle.store_record().encode()?;
        let lifecycle_expected = machine_lifecycle.expected_version().cloned();
        let input_updates = input_updates
            .into_iter()
            .map(InputStatePersistenceRecord::into_stored_and_expected)
            .collect::<Vec<_>>();
        let key = ReceiptKey {
            runtime_id: rid.clone(),
            run_id: receipt.run_id.clone(),
            sequence: receipt.sequence,
        };

        let mut inner = self.inner.lock().await;
        if let Some(existing) = inner.compaction_projection_outbox.get(&rid) {
            for intent in &compaction_intents {
                if let Some(entry) = existing.get(&intent.projection) {
                    if entry.finalized {
                        return Err(RuntimeStoreError::WriteFailed(format!(
                            "atomic session snapshot replays finalized compaction intent {}",
                            intent.projection.revision()
                        )));
                    }
                    if entry.intent != *intent {
                        return Err(RuntimeStoreError::WriteFailed(format!(
                            "conflicting compaction outbox intent for rewrite {}",
                            intent.projection.revision()
                        )));
                    }
                }
            }
        }
        if inner.receipts.contains_key(&key) {
            return Err(RuntimeStoreError::WriteFailed(format!(
                "boundary receipt already exists for runtime '{}' run {} sequence {}",
                runtime_id, receipt.run_id, receipt.sequence
            )));
        }
        precheck_fenced_input_updates(inner.input_states.get(&rid), &input_updates)?;
        let prepared_input_mutations = prepare_memory_input_state_mutations(
            &inner,
            &rid,
            input_updates
                .into_iter()
                .map(|(bundle, _expected)| MemoryInputStateMutation::Upsert(bundle))
                .collect(),
        )?;
        if let Some(expected) = &lifecycle_expected {
            let existing = inner.runtime_lifecycle.get(&rid);
            let matches = match expected {
                MachineLifecycleExpectedVersion::Missing => existing.is_none(),
                MachineLifecycleExpectedVersion::Version(version) => {
                    existing.is_some_and(|bytes| {
                        super::MachineLifecycleObservationVersion::from_raw_record(bytes)
                            == *version
                    })
                }
            };
            if !matches {
                return Err(RuntimeStoreError::MachineLifecycleVersionConflict { runtime_id: rid });
            }
        }

        let authority =
            commit_prepared_whole_blob_snapshot_locked(&mut inner, runtime_id, prepared)?;
        let outbox = inner
            .compaction_projection_outbox
            .entry(rid.clone())
            .or_default();
        for intent in compaction_intents {
            outbox
                .entry(intent.projection.clone())
                .or_insert(CompactionOutboxEntry {
                    intent,
                    finalized: false,
                });
        }
        inner
            .runtime_lifecycle
            .insert(rid.clone(), machine_lifecycle_record);
        inner.receipts.insert(key, receipt);
        apply_prepared_memory_input_state_mutations(&mut inner, &rid, prepared_input_mutations);
        Ok(authority)
    }

    async fn atomic_promote_whole_blob(
        &self,
        runtime_id: &LogicalRuntimeId,
        promotion: super::PreparedWholeBlobProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
        let (authority, checkpoint_conversation_digest, checkpoint_message_count) =
            promotion.into_parts();
        if authority.session_id() != &session_store_key {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: authority.session_id().clone(),
                actual: session_store_key,
            });
        }
        let rid = runtime_id.0.clone();
        let key = ReceiptKey {
            runtime_id: rid.clone(),
            run_id: receipt.run_id.clone(),
            sequence: receipt.sequence,
        };
        let input_updates = input_updates
            .into_iter()
            .map(InputStatePersistenceRecord::into_stored_and_expected)
            .collect::<Vec<_>>();
        let mut inner = self.inner.lock().await;
        if inner.receipts.contains_key(&key) {
            return Err(RuntimeStoreError::WriteFailed(format!(
                "boundary receipt already exists for runtime '{}' run {} sequence {}",
                runtime_id, receipt.run_id, receipt.sequence
            )));
        }
        precheck_fenced_input_updates(inner.input_states.get(&rid), &input_updates)?;
        let prepared_input_mutations = prepare_memory_input_state_mutations(
            &inner,
            &rid,
            input_updates
                .into_iter()
                .map(|(bundle, _expected)| MemoryInputStateMutation::Upsert(bundle))
                .collect(),
        )?;
        let committed = promote_whole_blob_provisional_locked(
            &mut inner,
            runtime_id,
            &authority,
            &receipt,
            &checkpoint_conversation_digest,
            checkpoint_message_count,
            None,
        )?;
        inner.receipts.insert(key, receipt);
        apply_prepared_memory_input_state_mutations(&mut inner, &rid, prepared_input_mutations);
        Ok(committed)
    }

    async fn atomic_promote_whole_blob_with_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        promotion: super::PreparedWholeBlobProvisionalPromotion,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
        let (authority, checkpoint_conversation_digest, checkpoint_message_count) =
            promotion.into_parts();
        if authority.session_id() != &session_store_key {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: authority.session_id().clone(),
                actual: session_store_key,
            });
        }
        let rid = runtime_id.0.clone();
        let key = ReceiptKey {
            runtime_id: rid.clone(),
            run_id: receipt.run_id.clone(),
            sequence: receipt.sequence,
        };
        let machine_lifecycle_record = machine_lifecycle.store_record().encode()?;
        let lifecycle_expected = machine_lifecycle.expected_version().cloned();
        let runtime_state = machine_lifecycle.runtime_state();
        let input_updates = input_updates
            .into_iter()
            .map(InputStatePersistenceRecord::into_stored_and_expected)
            .collect::<Vec<_>>();
        let mut inner = self.inner.lock().await;
        if inner.receipts.contains_key(&key) {
            return Err(RuntimeStoreError::WriteFailed(format!(
                "boundary receipt already exists for runtime '{}' run {} sequence {}",
                runtime_id, receipt.run_id, receipt.sequence
            )));
        }
        precheck_fenced_input_updates(inner.input_states.get(&rid), &input_updates)?;
        let prepared_input_mutations = prepare_memory_input_state_mutations(
            &inner,
            &rid,
            input_updates
                .into_iter()
                .map(|(bundle, _expected)| MemoryInputStateMutation::Upsert(bundle))
                .collect(),
        )?;
        if let Some(expected) = &lifecycle_expected {
            let existing = inner.runtime_lifecycle.get(&rid);
            let matches = match expected {
                MachineLifecycleExpectedVersion::Missing => existing.is_none(),
                MachineLifecycleExpectedVersion::Version(version) => {
                    existing.is_some_and(|bytes| {
                        super::MachineLifecycleObservationVersion::from_raw_record(bytes)
                            == *version
                    })
                }
            };
            if !matches {
                return Err(RuntimeStoreError::MachineLifecycleVersionConflict { runtime_id: rid });
            }
        }
        let committed = promote_whole_blob_provisional_locked(
            &mut inner,
            runtime_id,
            &authority,
            &receipt,
            &checkpoint_conversation_digest,
            checkpoint_message_count,
            Some(runtime_state),
        )?;
        inner
            .runtime_lifecycle
            .insert(rid.clone(), machine_lifecycle_record);
        inner.receipts.insert(key, receipt);
        apply_prepared_memory_input_state_mutations(&mut inner, &rid, prepared_input_mutations);
        Ok(committed)
    }

    // RuntimeStore's sealed recovery verb intentionally carries each fenced
    // boundary component as a separate typed argument.
    #[allow(clippy::too_many_arguments)]
    async fn atomic_recover_whole_blob(
        &self,
        runtime_id: &LogicalRuntimeId,
        promotion: super::PreparedWholeBlobRecoveryPromotion,
        evidence: super::PreparedRecoveryEvidence,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<PreparedRuntimeSessionCommitResult, RuntimeStoreError> {
        let (expected, repaired_snapshot) = promotion.into_parts();
        if expected.session_id() != &session_store_key {
            return Err(RuntimeStoreError::SessionKeyMismatch {
                expected: expected.session_id().clone(),
                actual: session_store_key,
            });
        }
        evidence.verify_input_updates(&input_updates)?;
        evidence.verify_request_effects(&receipt, &machine_lifecycle)?;
        let recovery = super::CommittedRecoveryBoundary::from_prepared(&evidence, &receipt);
        let receipt_key = ReceiptKey {
            runtime_id: runtime_id.0.clone(),
            run_id: receipt.run_id.clone(),
            sequence: receipt.sequence,
        };
        let lifecycle_target = machine_lifecycle.store_record().encode()?;
        let lifecycle_expected =
            machine_lifecycle
                .expected_version()
                .cloned()
                .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: runtime_id.to_string(),
                    detail: "WholeBlob recovery lifecycle has no exact predecessor fence"
                        .to_string(),
                })?;
        let runtime_state = machine_lifecycle.runtime_state();
        let input_updates = input_updates
            .into_iter()
            .map(InputStatePersistenceRecord::into_stored_and_expected)
            .collect::<Vec<_>>();
        let mut inner = self.inner.lock().await;

        let recovery_key = (runtime_id.0.clone(), evidence.candidate_id().to_string());
        if let Some(stored) = inner.recovery_boundaries.get(&recovery_key) {
            if stored != &recovery {
                return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: runtime_id.to_string(),
                    detail: "a divergent recovery boundary already exists for this candidate"
                        .to_string(),
                });
            }
            let (_, _, _, _, recovered_blob_sha256) = evidence
                .whole_blob_authority_transition()
                .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: runtime_id.to_string(),
                    detail: "committed WholeBlob recovery lost its authority transition"
                        .to_string(),
                })?;
            let expected_current = WholeBlobStoreAuthority::issued(
                evidence.session_id().clone(),
                expected
                    .base_store_revision()
                    .checked_add(1)
                    .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                        runtime_id: runtime_id.to_string(),
                        detail: "committed WholeBlob recovery revision overflow".to_string(),
                    })?,
                recovered_blob_sha256.to_string(),
            )?;
            if inner.session_authorities.get(&runtime_id.0) != Some(&expected_current)
                || inner
                    .whole_blob_provisional_tails
                    .contains_key(&runtime_id.0)
                || inner.runtime_lifecycle.get(&runtime_id.0) != Some(&lifecycle_target)
                || inner.receipts.get(&receipt_key) != Some(&receipt)
            {
                return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: runtime_id.to_string(),
                    detail: "committed WholeBlob recovery effects were superseded".to_string(),
                });
            }
            for (target, _) in &input_updates {
                let current = inner
                    .input_states
                    .get(&runtime_id.0)
                    .and_then(|states| states.get(&target.state.input_id));
                let current_digest = current.map(memory_input_row_version_digest).transpose()?;
                let target_digest = memory_input_row_version_digest(target)?;
                if current_digest.as_deref() != Some(target_digest.as_str()) {
                    return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                        runtime_id: runtime_id.to_string(),
                        detail: format!(
                            "committed recovery input {} was superseded",
                            target.state.input_id
                        ),
                    });
                }
            }
            for enrichment in evidence.receipt_digest_enrichments() {
                let enriched = enrichment.enriched_receipt();
                let key = ReceiptKey {
                    runtime_id: runtime_id.0.clone(),
                    run_id: enriched.run_id.clone(),
                    sequence: enriched.sequence,
                };
                if inner.receipts.get(&key) != Some(&enriched) {
                    return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                        runtime_id: runtime_id.to_string(),
                        detail: format!(
                            "committed recovery receipt enrichment {}:{} was superseded",
                            enriched.run_id, enriched.sequence
                        ),
                    });
                }
            }
            return Ok(PreparedRuntimeSessionCommitResult::recovery(
                super::RuntimeSessionAuthority::WholeBlob(expected_current),
                super::RecoveryCommitStatus::AlreadyCommittedExact,
            ));
        }

        let input_snapshot = prepared_memory_recovery_input_snapshot(&inner, runtime_id)?;
        if input_snapshot.input_set_revision()
            != evidence.predecessor_nonterminal_input_set_revision()
            || input_snapshot.exact_set_token()
                != evidence.predecessor_nonterminal_input_set_token()
        {
            return Err(RuntimeStoreError::RecoveryInputSetConflict {
                runtime_id: runtime_id.to_string(),
            });
        }
        input_snapshot.verify_requeue_receipt_absence(&input_updates, |run| {
            Ok(inner
                .receipts
                .keys()
                .any(|key| key.runtime_id == runtime_id.0 && &key.run_id == run))
        })?;
        let current = inner
            .session_authorities
            .get(&runtime_id.0)
            .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob recovery has no committed base authority".to_string(),
            })?;
        let stored = inner
            .whole_blob_provisional_tails
            .get(&runtime_id.0)
            .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob recovery has no provisional candidate".to_string(),
            })?;
        if current.session_id() != expected.session_id()
            || current.store_revision() != expected.base_store_revision()
            || current.blob_sha256() != expected.base_blob_sha256()
            || stored.authority != expected
            || expected.run_id() != &receipt.run_id
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob recovery does not exactly match stored base/run/candidate"
                    .to_string(),
            });
        }
        let (_, _, candidate_blob_sha256, _, recovered_blob_sha256) = evidence
            .whole_blob_authority_transition()
            .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob recovery evidence has no WholeBlob transition".to_string(),
            })?;
        if candidate_blob_sha256 != expected.candidate_blob_sha256() {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob recovery candidate digest changed after classification"
                    .to_string(),
            });
        }
        if inner.receipts.contains_key(&receipt_key) {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob recovery receipt identity already exists".to_string(),
            });
        }
        let lifecycle_matches = match &lifecycle_expected {
            MachineLifecycleExpectedVersion::Missing => {
                !inner.runtime_lifecycle.contains_key(&runtime_id.0)
            }
            MachineLifecycleExpectedVersion::Version(version) => inner
                .runtime_lifecycle
                .get(&runtime_id.0)
                .is_some_and(|bytes| {
                    super::MachineLifecycleObservationVersion::from_raw_record(bytes) == *version
                }),
        };
        if !lifecycle_matches {
            return Err(RuntimeStoreError::MachineLifecycleVersionConflict {
                runtime_id: runtime_id.to_string(),
            });
        }
        precheck_fenced_input_updates(inner.input_states.get(&runtime_id.0), &input_updates)?;
        let prepared_input_mutations = prepare_memory_input_state_mutations(
            &inner,
            &runtime_id.0,
            input_updates
                .iter()
                .map(|(target, _)| MemoryInputStateMutation::Upsert(target.clone()))
                .collect(),
        )?;
        let mut enriched_receipts = Vec::new();
        for enrichment in evidence.receipt_digest_enrichments() {
            let original = enrichment.original_receipt();
            let key = ReceiptKey {
                runtime_id: runtime_id.0.clone(),
                run_id: original.run_id.clone(),
                sequence: original.sequence,
            };
            let current = inner.receipts.get(&key).ok_or_else(|| {
                RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: runtime_id.to_string(),
                    detail: format!(
                        "recovery receipt enrichment source {}:{} is absent",
                        original.run_id, original.sequence
                    ),
                }
            })?;
            let current_bytes = serde_json::to_vec(current)
                .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
            let source = super::PreparedRecoveryReceiptSource::from_serialized_row(&current_bytes)?;
            if source.receipt() != original
                || source.exact_row_token() != enrichment.original_exact_row_token()
            {
                return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: runtime_id.to_string(),
                    detail: format!(
                        "recovery receipt enrichment source {}:{} changed after classification",
                        original.run_id, original.sequence
                    ),
                });
            }
            enriched_receipts.push((key, enrichment.enriched_receipt()));
        }

        let (promoted_bytes, mut catalog_entry, compaction_intents) =
            if let Some(repaired_snapshot) = repaired_snapshot {
                let (session, serialized, blob_sha256) = repaired_snapshot.into_parts();
                if session.id() != expected.session_id() || blob_sha256 != recovered_blob_sha256 {
                    return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                        runtime_id: runtime_id.to_string(),
                        detail: "WholeBlob repaired body differs from recovery evidence"
                            .to_string(),
                    });
                }
                let catalog_entry = super::RuntimeSessionCatalogEntry::from_session(
                    session.as_ref(),
                    RuntimeSessionPersistenceProfile::WholeBlobV1,
                    Some(runtime_state),
                )?;
                let intents = super::validated_compaction_projection_intents(session.as_ref())?;
                (serialized.session_snapshot, catalog_entry, intents)
            } else {
                if recovered_blob_sha256 != expected.candidate_blob_sha256()
                    || receipt.conversation_digest.as_deref()
                        != Some(stored.conversation_digest.as_str())
                    || u64::try_from(receipt.message_count).ok() != Some(stored.message_count)
                {
                    return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                        runtime_id: runtime_id.to_string(),
                        detail:
                            "completed WholeBlob recovery does not bind the stored candidate facts"
                                .to_string(),
                    });
                }
                (
                    Arc::clone(&stored.candidate_bytes),
                    stored.catalog_entry.clone(),
                    stored.compaction_projection_intents.clone(),
                )
            };
        if let Some(existing) = inner.compaction_projection_outbox.get(&runtime_id.0) {
            for intent in &compaction_intents {
                if let Some(entry) = existing.get(&intent.projection)
                    && (entry.finalized || entry.intent != *intent)
                {
                    return Err(RuntimeStoreError::WriteFailed(format!(
                        "WholeBlob recovery conflicts with compaction rewrite {}",
                        intent.projection.revision()
                    )));
                }
            }
        }
        let next = WholeBlobStoreAuthority::issued(
            expected.session_id().clone(),
            current.store_revision().checked_add(1).ok_or_else(|| {
                RuntimeStoreError::WriteFailed(format!(
                    "WholeBlob store revision exhausted for runtime {runtime_id}"
                ))
            })?,
            recovered_blob_sha256.to_string(),
        )?;
        catalog_entry.set_runtime_state(Some(runtime_state));

        inner.sessions.insert(runtime_id.0.clone(), promoted_bytes);
        inner
            .session_authorities
            .insert(runtime_id.0.clone(), next.clone());
        inner
            .session_catalog
            .insert(runtime_id.0.clone(), catalog_entry);
        let outbox = inner
            .compaction_projection_outbox
            .entry(runtime_id.0.clone())
            .or_default();
        for intent in compaction_intents {
            outbox
                .entry(intent.projection.clone())
                .or_insert(CompactionOutboxEntry {
                    intent,
                    finalized: false,
                });
        }
        inner.whole_blob_provisional_tails.remove(&runtime_id.0);
        inner.projection_quarantine.remove(&runtime_id.0);
        inner
            .runtime_lifecycle
            .insert(runtime_id.0.clone(), lifecycle_target);
        for (key, enriched) in enriched_receipts {
            inner.receipts.insert(key, enriched);
        }
        inner.receipts.insert(receipt_key, receipt);
        apply_prepared_memory_input_state_mutations(
            &mut inner,
            &runtime_id.0,
            prepared_input_mutations,
        );
        inner.recovery_boundaries.insert(recovery_key, recovery);
        Ok(PreparedRuntimeSessionCommitResult::recovery(
            super::RuntimeSessionAuthority::WholeBlob(next),
            super::RecoveryCommitStatus::Committed,
        ))
    }
}

impl Default for InMemoryRuntimeStore {
    fn default() -> Self {
        Self::new()
    }
}

fn issue_whole_blob_store_authority(
    current: Option<&WholeBlobStoreAuthority>,
    session_id: &meerkat_core::types::SessionId,
    blob_sha256: &str,
) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
    if let Some(current) = current
        && current.session_id() == session_id
        && current.blob_sha256() == blob_sha256
    {
        return Ok(current.clone());
    }
    let next_revision = current
        .map(WholeBlobStoreAuthority::store_revision)
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| {
            RuntimeStoreError::WriteFailed(format!(
                "WholeBlob store revision exhausted for session {session_id}"
            ))
        })?;
    WholeBlobStoreAuthority::issued(session_id.clone(), next_revision, blob_sha256.to_string())
}

fn whole_blob_body_sha256(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    format!("row-sha256:{:x}", sha2::Sha256::digest(bytes))
}

fn promote_whole_blob_provisional_locked(
    inner: &mut Inner,
    runtime_id: &LogicalRuntimeId,
    expected: &WholeBlobProvisionalTailAuthority,
    receipt: &RunBoundaryReceipt,
    checkpoint_conversation_digest: &str,
    checkpoint_message_count: u64,
    runtime_state: Option<crate::runtime_state::RuntimeState>,
) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
    let stored = inner
        .whole_blob_provisional_tails
        .get(&runtime_id.0)
        .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: runtime_id.to_string(),
            detail: "WholeBlob provisional promotion candidate is absent".to_string(),
        })?;
    let current = inner
        .session_authorities
        .get(&runtime_id.0)
        .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: runtime_id.to_string(),
            detail: "WholeBlob provisional promotion has no committed base".to_string(),
        })?;
    if &stored.authority != expected
        || expected.run_id() != &receipt.run_id
        || current.session_id() != expected.session_id()
        || current.store_revision() != expected.base_store_revision()
        || current.blob_sha256() != expected.base_blob_sha256()
    {
        return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: runtime_id.to_string(),
            detail:
                "WholeBlob provisional promotion does not exactly match stored base/run/candidate"
                    .to_string(),
        });
    }
    if stored.conversation_digest != checkpoint_conversation_digest
        || stored.message_count != checkpoint_message_count
        || receipt.conversation_digest.as_deref() != Some(stored.conversation_digest.as_str())
        || u64::try_from(receipt.message_count).ok() != Some(stored.message_count)
    {
        return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: runtime_id.to_string(),
            detail: "WholeBlob final receipt does not bind the stored checkpoint count/digest"
                .to_string(),
        });
    }
    if let Some(existing) = inner.compaction_projection_outbox.get(&runtime_id.0) {
        for intent in &stored.compaction_projection_intents {
            if let Some(entry) = existing.get(&intent.projection)
                && (entry.finalized || entry.intent != *intent)
            {
                return Err(RuntimeStoreError::WriteFailed(format!(
                    "WholeBlob provisional promotion conflicts with compaction rewrite {}",
                    intent.projection.revision()
                )));
            }
        }
    }
    let next = WholeBlobStoreAuthority::issued(
        expected.session_id().clone(),
        current.store_revision().checked_add(1).ok_or_else(|| {
            RuntimeStoreError::WriteFailed(format!(
                "WholeBlob store revision exhausted for runtime {runtime_id}"
            ))
        })?,
        expected.candidate_blob_sha256().to_string(),
    )?;
    // The candidate Arc is the sole body allocation. Promotion only moves the
    // small authority pointer and reuses that exact store-owned allocation.
    let promoted_bytes = Arc::clone(&stored.candidate_bytes);
    let mut catalog_entry = stored.catalog_entry.clone();
    if let Some(runtime_state) = runtime_state {
        catalog_entry.set_runtime_state(Some(runtime_state));
    } else if let Some(existing) = inner.session_catalog.get(&runtime_id.0) {
        catalog_entry.set_runtime_state(existing.runtime_state());
    }
    let compaction_projection_intents = stored.compaction_projection_intents.clone();
    inner.sessions.insert(runtime_id.0.clone(), promoted_bytes);
    inner
        .session_authorities
        .insert(runtime_id.0.clone(), next.clone());
    inner
        .session_catalog
        .insert(runtime_id.0.clone(), catalog_entry);
    let outbox = inner
        .compaction_projection_outbox
        .entry(runtime_id.0.clone())
        .or_default();
    for intent in compaction_projection_intents {
        outbox
            .entry(intent.projection.clone())
            .or_insert(CompactionOutboxEntry {
                intent,
                finalized: false,
            });
    }
    inner.whole_blob_provisional_tails.remove(&runtime_id.0);
    inner.projection_quarantine.remove(&runtime_id.0);
    Ok(next)
}

/// A receipt-only boundary carries no session document that binds the
/// runtime, so the session key it names must own the runtime, as the SQLite
/// store requires of the same request. Refused before anything is written.
fn require_receipt_only_session_key_owns_runtime(
    runtime_id: &LogicalRuntimeId,
    session_store_key: Option<&meerkat_core::types::SessionId>,
) -> Result<(), RuntimeStoreError> {
    if let Some(session_store_key) = session_store_key
        && &LogicalRuntimeId::for_session(session_store_key) != runtime_id
    {
        return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: runtime_id.to_string(),
            detail: format!(
                "receipt-only WholeBlob session key {session_store_key} does not own this runtime"
            ),
        });
    }
    Ok(())
}

// A provisional tail pins its exact committed base. Only an atomic run
// rebase can move that base and carry the tail forward with it.
fn ensure_whole_blob_cas_has_no_provisional_tail(
    inner: &Inner,
    runtime_id: &LogicalRuntimeId,
) -> Result<(), RuntimeStoreError> {
    if inner
        .whole_blob_provisional_tails
        .contains_key(&runtime_id.0)
    {
        return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: runtime_id.to_string(),
            detail: "snapshot CAS cannot bypass a store-owned WholeBlob provisional candidate"
                .to_string(),
        });
    }
    Ok(())
}

fn commit_prepared_whole_blob_snapshot_locked(
    inner: &mut Inner,
    runtime_id: &LogicalRuntimeId,
    prepared: PreparedWholeBlobSnapshot,
) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
    let (session, serialized, candidate_blob_sha256) = prepared.into_parts();
    if inner
        .whole_blob_provisional_tails
        .contains_key(&runtime_id.0)
    {
        return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: runtime_id.to_string(),
            detail: "ordinary WholeBlob write cannot bypass or re-encode a store-owned provisional candidate; use exact metadata-only promotion".to_string(),
        });
    }
    let next = issue_whole_blob_store_authority(
        inner.session_authorities.get(&runtime_id.0),
        session.id(),
        &candidate_blob_sha256,
    )?;
    let catalog_entry = super::RuntimeSessionCatalogEntry::from_session(
        session.as_ref(),
        super::RuntimeSessionPersistenceProfile::WholeBlobV1,
        inner
            .session_catalog
            .get(&runtime_id.0)
            .and_then(super::RuntimeSessionCatalogEntry::runtime_state),
    )?;
    inner
        .sessions
        .insert(runtime_id.0.clone(), serialized.session_snapshot);
    inner
        .session_authorities
        .insert(runtime_id.0.clone(), next.clone());
    inner
        .session_catalog
        .insert(runtime_id.0.clone(), catalog_entry);
    inner.projection_quarantine.remove(&runtime_id.0);
    Ok(next)
}

/// Exact target-local compare token for one stored input bundle. The memory
/// store's canonical row bytes are the bundle's serialized form (the same
/// encoding the SQLite backend persists), so both backends report and
/// enforce the same digests.
fn memory_input_row_version_digest(bundle: &StoredInputState) -> Result<String, RuntimeStoreError> {
    use sha2::Digest as _;
    let bytes = serde_json::to_vec(bundle)
        .map_err(|err| RuntimeStoreError::Internal(format!("input row encode failed: {err}")))?;
    Ok(format!("sha256:{:x}", sha2::Sha256::digest(&bytes)))
}

fn prepared_memory_recovery_input_snapshot(
    inner: &Inner,
    runtime_id: &LogicalRuntimeId,
) -> Result<PreparedRecoveryInputSnapshot, RuntimeStoreError> {
    let states = inner.input_states.get(&runtime_id.0);
    let revision = RecoveryInputSetRevision::from_store_generation(
        inner
            .recovery_input_set_revisions
            .get(&runtime_id.0)
            .copied()
            .unwrap_or(0),
    );
    let rows = inner
        .recovery_nonterminal_inputs
        .get(&runtime_id.0)
        .into_iter()
        .flatten()
        .map(|input_id| {
            let bundle = states
                .and_then(|states| states.get(&InputId::from_uuid(*input_id)))
                .cloned()
                .ok_or_else(|| {
                    RuntimeStoreError::ReadFailed(format!(
                        "recovery nonterminal index for runtime {runtime_id} names missing input {input_id}"
                    ))
                })?;
            let digest = memory_input_row_version_digest(&bundle)?;
            Ok((bundle, digest))
        })
        .collect::<Result<Vec<_>, _>>()?;
    PreparedRecoveryInputSnapshot::from_exact_nonterminal_rows(runtime_id.clone(), revision, rows)
}

/// Pre-validate every fenced input update against the current rows. Must run
/// BEFORE any mutation so a stale fence leaves the whole boundary untouched
/// (the SQLite backend gets this from its transaction).
fn precheck_fenced_input_updates(
    states: Option<&IndexMap<meerkat_core::lifecycle::InputId, StoredInputState>>,
    input_updates: &[(StoredInputState, Option<String>)],
) -> Result<(), RuntimeStoreError> {
    for (bundle, expected) in input_updates {
        let Some(expected) = expected else { continue };
        let current = states.and_then(|map| map.get(&bundle.state.input_id));
        let matches = match current {
            Some(current) => memory_input_row_version_digest(current)? == *expected,
            None => false,
        };
        if !matches {
            return Err(RuntimeStoreError::InputRowVersionConflict {
                input_id: bundle.state.input_id.0.to_string(),
            });
        }
    }
    Ok(())
}

/// Deserialize a persisted session-snapshot blob through typed serde, matching
/// the SQLite runtime store read path. `Session::deserialize` validates the
/// mandatory envelope version against the generated persistence version
/// authority, so a missing or non-current (v0/v1) row fails closed instead of
/// silently defaulting or upgrading on read.
fn deserialize_persisted_session(bytes: &[u8]) -> Result<meerkat_core::Session, RuntimeStoreError> {
    serde_json::from_slice(bytes).map_err(|err| RuntimeStoreError::ReadFailed(err.to_string()))
}

/// The prepared snapshot of a fenced commit was taken by an attempt that did
/// not commit it.
fn prepared_snapshot_taken(runtime_id: &LogicalRuntimeId) -> RuntimeStoreError {
    RuntimeStoreError::Internal(format!(
        "the prepared snapshot of runtime {runtime_id} was taken by an attempt that did not commit it"
    ))
}

fn ensure_compaction_intents_already_outboxed(
    inner: &Inner,
    runtime_id: &LogicalRuntimeId,
    session: &meerkat_core::Session,
) -> Result<(), RuntimeStoreError> {
    let intents = super::validated_compaction_projection_intents(session)?;
    ensure_compaction_intents_already_outboxed_list(inner, runtime_id, &intents)
}

fn ensure_compaction_intents_already_outboxed_list(
    inner: &Inner,
    runtime_id: &LogicalRuntimeId,
    intents: &[meerkat_core::CompactionProjectionIntent],
) -> Result<(), RuntimeStoreError> {
    let existing = inner.compaction_projection_outbox.get(&runtime_id.0);
    for intent in intents {
        match existing.and_then(|entries| entries.get(&intent.projection)) {
            Some(entry) if entry.finalized => {
                return Err(RuntimeStoreError::WriteFailed(format!(
                    "non-boundary snapshot replays finalized compaction intent {}",
                    intent.projection.revision()
                )));
            }
            Some(entry) if entry.intent == *intent => {}
            Some(_) => {
                return Err(RuntimeStoreError::WriteFailed(format!(
                    "non-boundary snapshot conflicts with compaction outbox rewrite {}",
                    intent.projection.revision()
                )));
            }
            None => {
                return Err(RuntimeStoreError::WriteFailed(format!(
                    "non-boundary snapshot introduces compaction intent {} without atomic outbox authority",
                    intent.projection.revision()
                )));
            }
        }
    }
    Ok(())
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl super::RuntimeSessionAuthorityOps for InMemoryRuntimeStore {
    /// Its commits wait on no I/O and on no lock another process holds.
    fn commit_outcome_deadline(&self) -> Option<std::time::Duration> {
        None
    }

    fn execution_custody(&self) -> Option<&super::RuntimeStoreExecutionCustody> {
        Some(&self.execution_custody)
    }

    fn try_controller_mutation_custody<'a>(
        &'a self,
        claim: &'a super::RuntimeStoreExecutionClaim,
    ) -> Result<Box<dyn super::RuntimeStoreControllerCustody + 'a>, RuntimeStoreError> {
        if !self.execution_custody.owns_governed_claim(claim) {
            return Err(RuntimeStoreError::Unsupported(
                "controller administration requires this backend's governed execution claim".into(),
            ));
        }
        let inner = self.inner.try_custody().ok_or_else(|| {
            RuntimeStoreError::WriteFailed("controller administration memory writer is busy".into())
        })?;
        Ok(Box::new(MemoryControllerCustody { inner }))
    }

    fn session_persistence_profile(&self) -> super::RuntimeSessionPersistenceProfile {
        super::RuntimeSessionPersistenceProfile::WholeBlobV1
    }

    fn session_boundary_authority_read_cost(&self) -> RuntimeSessionAuthorityReadCost {
        RuntimeSessionAuthorityReadCost::Bounded
    }

    async fn activate_head_canonical_runtime_authority(
        &self,
        authority: meerkat_core::VerifiedHeadCanonicalAuthority,
    ) -> Result<super::HeadCanonicalRuntimeAuthorityActivation, RuntimeStoreError> {
        Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
            runtime_id: LogicalRuntimeId::for_session(&authority.head().id).to_string(),
            detail: "HeadCanonical activation cannot enter a WholeBlob runtime store".to_string(),
        })
    }

    async fn write_prepared_head_canonical_provisional_tail(
        &self,
        _runtime_id: &LogicalRuntimeId,
        _prepared: super::PreparedHeadCanonicalProvisionalTail,
    ) -> Result<meerkat_core::HeadCanonicalProvisionalTailAuthority, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "HeadCanonical provisional-tail writes".to_string(),
        ))
    }

    async fn load_head_canonical_provisional_tail(
        &self,
        _runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<meerkat_core::HeadCanonicalProvisionalTailAuthority>, RuntimeStoreError>
    {
        Err(RuntimeStoreError::Unsupported(
            "HeadCanonical provisional-tail observation".to_string(),
        ))
    }

    async fn discard_head_canonical_provisional_tail(
        &self,
        _runtime_id: &LogicalRuntimeId,
        _expected: &meerkat_core::HeadCanonicalProvisionalTailAuthority,
    ) -> Result<bool, RuntimeStoreError> {
        Err(RuntimeStoreError::Unsupported(
            "HeadCanonical provisional-tail discard".to_string(),
        ))
    }

    async fn load_durable_tail_recovery_source(
        &self,
        _runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<super::PreparedDurableTailRecoverySource>, RuntimeStoreError> {
        Err(
            RuntimeStoreError::PreparedRecoveryRequiresAtomicPhysicalHeadCas {
                profile: super::RuntimeSessionPersistenceProfile::WholeBlobV1,
            },
        )
    }

    async fn commit_prepared_session_boundary_execution(
        &self,
        runtime_id: &LogicalRuntimeId,
        execution: super::PreparedRuntimeSessionCommitExecution,
    ) -> Result<super::PreparedRuntimeSessionCommitResult, RuntimeStoreError> {
        use super::{
            PreparedRuntimeSessionCommitPayload, PreparedRuntimeSessionCommitResult,
            RuntimeSessionAuthority, RuntimeSessionPersistenceProfile,
        };

        let (payload, write_fence) = execution.into_payload_and_write_fence();
        let authority = match payload {
            PreparedRuntimeSessionCommitPayload::SnapshotOnly { session } => {
                let prepared = super::prepared_whole_blob_snapshot(&session)?;
                if &LogicalRuntimeId::for_session(prepared.session().id()) != runtime_id {
                    return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                        runtime_id: runtime_id.to_string(),
                        detail: format!(
                            "WholeBlob payload session {} does not bind this runtime",
                            prepared.session().id()
                        ),
                    });
                }
                // A fence that answers Backoff is tried again with the
                // store lock released between attempts; the prepared
                // snapshot stays here until an attempt commits it.
                let mut pending = Some(prepared);
                let mut retry = super::FenceBackoffRetry::for_fence(write_fence.as_deref());
                loop {
                    let committed = {
                        let mut inner = self.inner.lock().await;
                        let session = pending
                            .as_ref()
                            .map(|prepared| prepared.session())
                            .ok_or_else(|| prepared_snapshot_taken(runtime_id))?;
                        ensure_compaction_intents_already_outboxed(&inner, runtime_id, session)?;
                        super::execute_optional_runtime_store_target_write(
                            write_fence.as_deref(),
                            || {
                                let prepared = pending
                                    .take()
                                    .ok_or_else(|| prepared_snapshot_taken(runtime_id))?;
                                commit_prepared_whole_blob_snapshot_locked(
                                    &mut inner, runtime_id, prepared,
                                )
                            },
                        )
                    };
                    match committed {
                        Err(RuntimeStoreError::WriteFenceBackoff { reason })
                            if pending.is_some() =>
                        {
                            if !retry.pause().await {
                                return Err(RuntimeStoreError::WriteFenceBackoff { reason });
                            }
                        }
                        committed => break Some(committed?),
                    }
                }
            }
            PreparedRuntimeSessionCommitPayload::Success {
                session,
                receipt,
                input_updates,
                session_store_key,
            } => {
                let prepared = session
                    .as_ref()
                    .map(super::prepared_whole_blob_snapshot)
                    .transpose()?;
                if prepared.is_none() {
                    require_receipt_only_session_key_owns_runtime(
                        runtime_id,
                        session_store_key.as_ref(),
                    )?;
                }
                self.atomic_apply_prepared_whole_blob(
                    runtime_id,
                    prepared,
                    receipt,
                    input_updates,
                    session_store_key,
                    super::ReceiptOnlyTailAdmission::NoTail,
                )
                .await?
            }
            PreparedRuntimeSessionCommitPayload::RunCheckpoint {
                receipt,
                input_updates,
                session_store_key,
            } => {
                require_receipt_only_session_key_owns_runtime(
                    runtime_id,
                    Some(&session_store_key),
                )?;
                self.atomic_apply_prepared_whole_blob(
                    runtime_id,
                    None,
                    receipt,
                    input_updates,
                    Some(session_store_key),
                    super::ReceiptOnlyTailAdmission::OwnRunTail,
                )
                .await?
            }
            PreparedRuntimeSessionCommitPayload::PromoteWholeBlobSuccess {
                promotion,
                receipt,
                input_updates,
                session_store_key,
            } => Some(
                self.atomic_promote_whole_blob(
                    runtime_id,
                    promotion,
                    receipt,
                    input_updates,
                    session_store_key,
                )
                .await?,
            ),
            PreparedRuntimeSessionCommitPayload::ServiceTurnTerminal {
                session,
                receipt,
                machine_lifecycle,
                session_store_key,
            } => Some(
                self.atomic_apply_prepared_whole_blob_with_machine_lifecycle(
                    runtime_id,
                    super::prepared_whole_blob_snapshot(&session)?,
                    receipt,
                    machine_lifecycle,
                    Vec::new(),
                    session_store_key,
                )
                .await?,
            ),
            PreparedRuntimeSessionCommitPayload::PromoteWholeBlobServiceTurnTerminal {
                promotion,
                receipt,
                machine_lifecycle,
                session_store_key,
            } => Some(
                self.atomic_promote_whole_blob_with_machine_lifecycle(
                    runtime_id,
                    promotion,
                    receipt,
                    machine_lifecycle,
                    Vec::new(),
                    session_store_key,
                )
                .await?,
            ),
            PreparedRuntimeSessionCommitPayload::MachineTerminal {
                session,
                receipt,
                machine_lifecycle,
                input_updates,
                session_store_key,
            } => Some(
                self.atomic_apply_prepared_whole_blob_with_machine_lifecycle(
                    runtime_id,
                    super::prepared_whole_blob_snapshot(&session)?,
                    receipt,
                    machine_lifecycle,
                    input_updates,
                    session_store_key,
                )
                .await?,
            ),
            PreparedRuntimeSessionCommitPayload::PromoteWholeBlobMachineTerminal {
                promotion,
                receipt,
                machine_lifecycle,
                input_updates,
                session_store_key,
            } => Some(
                self.atomic_promote_whole_blob_with_machine_lifecycle(
                    runtime_id,
                    promotion,
                    receipt,
                    machine_lifecycle,
                    input_updates,
                    session_store_key,
                )
                .await?,
            ),
            PreparedRuntimeSessionCommitPayload::PromoteWholeBlobRecovery {
                promotion,
                evidence,
                receipt,
                machine_lifecycle,
                input_updates,
                session_store_key,
            } => {
                return self
                    .atomic_recover_whole_blob(
                        runtime_id,
                        promotion,
                        evidence,
                        receipt,
                        machine_lifecycle,
                        input_updates,
                        session_store_key,
                    )
                    .await;
            }
            PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalSuccess { .. }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalServiceTurnTerminal {
                ..
            }
            | PreparedRuntimeSessionCommitPayload::PromoteHeadCanonicalMachineTerminal { .. } => {
                return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: runtime_id.to_string(),
                    detail:
                        "HeadCanonical provisional promotion cannot commit through a WholeBlob store"
                            .to_string(),
                });
            }
            PreparedRuntimeSessionCommitPayload::Recovery { .. } => {
                return Err(
                    RuntimeStoreError::PreparedRecoveryRequiresAtomicPhysicalHeadCas {
                        profile: RuntimeSessionPersistenceProfile::WholeBlobV1,
                    },
                );
            }
        };
        Ok(match authority {
            Some(authority) => PreparedRuntimeSessionCommitResult::committed(
                RuntimeSessionAuthority::WholeBlob(authority),
            ),
            None => PreparedRuntimeSessionCommitResult::receipt_only(
                RuntimeSessionPersistenceProfile::WholeBlobV1,
            ),
        })
    }

    async fn load_durable_tail_recovery_receipts(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
    ) -> Result<Vec<super::PreparedRecoveryReceiptSource>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let mut receipts = inner
            .receipts
            .iter()
            .filter(|(key, _)| key.runtime_id == runtime_id.0 && key.run_id == *run_id)
            .map(|(_, receipt)| {
                serde_json::to_vec(receipt)
                    .map_err(|error| RuntimeStoreError::ReadFailed(error.to_string()))
                    .and_then(|bytes| {
                        super::PreparedRecoveryReceiptSource::from_serialized_row(&bytes)
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        receipts.sort_by_key(|source| source.receipt().sequence);
        Ok(receipts)
    }

    async fn load_committed_recovery_boundary(
        &self,
        runtime_id: &LogicalRuntimeId,
        candidate_id: &str,
    ) -> Result<Option<super::CommittedRecoveryBoundary>, RuntimeStoreError> {
        Ok(self
            .inner
            .lock()
            .await
            .recovery_boundaries
            .get(&(runtime_id.0.clone(), candidate_id.to_string()))
            .cloned())
    }

    async fn load_whole_blob_store_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<WholeBlobStoreAuthority>, RuntimeStoreError> {
        Ok(self
            .inner
            .lock()
            .await
            .session_authorities
            .get(&runtime_id.0)
            .cloned())
    }

    async fn load_session_boundary_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<RuntimeSessionAuthority>, RuntimeStoreError> {
        super::RuntimeSessionAuthorityOps::load_whole_blob_store_authority(self, runtime_id)
            .await
            .map(|authority| authority.map(RuntimeSessionAuthority::WholeBlob))
    }

    async fn load_session_resume_observation(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<RuntimeSessionResumeObservation, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let session_authority = inner
            .session_authorities
            .get(&runtime_id.0)
            .cloned()
            .map(RuntimeSessionAuthority::WholeBlob);
        let catalog_entry = inner.session_catalog.get(&runtime_id.0).cloned();
        let lifecycle = inner
            .runtime_lifecycle
            .get(&runtime_id.0)
            .map_or(MachineLifecycleObservation::Missing, |bytes| {
                classify_machine_lifecycle_record(bytes)
            });
        Ok(RuntimeSessionResumeObservation::new(
            runtime_id.clone(),
            session_authority,
            catalog_entry,
            lifecycle,
        ))
    }

    async fn delete_runtime_session_catalog_entry(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        self.inner
            .lock()
            .await
            .session_catalog
            .remove(&runtime_id.0);
        Ok(())
    }

    async fn load_runtime_session_catalog_entry(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<super::RuntimeSessionCatalogEntry>, RuntimeStoreError> {
        Ok(self
            .inner
            .lock()
            .await
            .session_catalog
            .get(&runtime_id.0)
            .cloned())
    }

    async fn list_runtime_session_catalog_entries(
        &self,
        filter: meerkat_core::SessionFilter,
    ) -> Result<Vec<super::RuntimeSessionCatalogEntry>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        Ok(select_catalog_page(inner.session_catalog.values(), filter))
    }

    async fn load_committed_whole_blob_bytes(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<(Arc<Vec<u8>>, WholeBlobStoreAuthority)>, RuntimeStoreError> {
        #[cfg(test)]
        {
            if self
                .committed_whole_blob_bytes_unsupported
                .load(Ordering::Acquire)
            {
                return Err(RuntimeStoreError::Unsupported(
                    "test store reports raw committed WholeBlob bytes as unsupported".to_string(),
                ));
            }
            self.committed_whole_blob_bytes_loads
                .fetch_add(1, Ordering::AcqRel);
        }
        let inner = self.inner.lock().await;
        let Some(bytes) = inner.sessions.get(&runtime_id.0) else {
            return Ok(None);
        };
        let authority = inner
            .session_authorities
            .get(&runtime_id.0)
            .cloned()
            .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.0.clone(),
                detail: "WholeBlob body has no paired store authority".to_string(),
            })?;
        Ok(Some((Arc::clone(bytes), authority)))
    }

    async fn load_committed_whole_blob_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobSnapshot>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        match (
            inner.sessions.get(&runtime_id.0),
            inner.session_authorities.get(&runtime_id.0),
        ) {
            (None, None) => Ok(None),
            (Some(bytes), Some(authority)) => Ok(Some(CommittedWholeBlobSnapshot::new(
                Arc::clone(bytes),
                authority.clone(),
            )?)),
            _ => Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob body and store authority ledger disagree on row presence"
                    .to_string(),
            }),
        }
    }

    async fn commit_prepared_whole_blob_snapshot_cas(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobSnapshotCas,
    ) -> Result<WholeBlobSnapshotCasOutcome, RuntimeStoreError> {
        let (expected, candidate_session, candidate_bytes, candidate_blob_sha256) =
            prepared.into_parts();
        if &LogicalRuntimeId::for_session(candidate_session.id()) != runtime_id
            || candidate_session.id() != expected.session_id()
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "prepared WholeBlob snapshot CAS does not bind this runtime/session"
                    .to_string(),
            });
        }
        let compaction_projection_intents =
            super::validated_compaction_projection_intents(candidate_session.as_ref())?;
        let mut inner = self.inner.lock().await;
        let Some(current) = inner.session_authorities.get(&runtime_id.0) else {
            return Ok(WholeBlobSnapshotCasOutcome::Conflict);
        };
        if current != &expected {
            return Ok(WholeBlobSnapshotCasOutcome::Conflict);
        }
        if current.blob_sha256() == candidate_blob_sha256 {
            return Ok(WholeBlobSnapshotCasOutcome::Committed(current.clone()));
        }
        ensure_whole_blob_cas_has_no_provisional_tail(&inner, runtime_id)?;
        ensure_compaction_intents_already_outboxed_list(
            &inner,
            runtime_id,
            &compaction_projection_intents,
        )?;
        let runtime_state = inner
            .session_catalog
            .get(&runtime_id.0)
            .and_then(super::RuntimeSessionCatalogEntry::runtime_state);
        let catalog_entry = super::RuntimeSessionCatalogEntry::from_session(
            candidate_session.as_ref(),
            super::RuntimeSessionPersistenceProfile::WholeBlobV1,
            runtime_state,
        )?;
        let authority = issue_whole_blob_store_authority(
            Some(&expected),
            candidate_session.id(),
            &candidate_blob_sha256,
        )?;
        inner.sessions.insert(runtime_id.0.clone(), candidate_bytes);
        inner
            .session_authorities
            .insert(runtime_id.0.clone(), authority.clone());
        inner
            .session_catalog
            .insert(runtime_id.0.clone(), catalog_entry);
        inner.projection_quarantine.remove(&runtime_id.0);
        Ok(WholeBlobSnapshotCasOutcome::Committed(authority))
    }

    async fn write_prepared_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        prepared: PreparedWholeBlobProvisionalTail,
    ) -> Result<WholeBlobProvisionalTailAuthority, RuntimeStoreError> {
        let (
            authority,
            candidate_artifact,
            conversation_digest,
            message_count,
            catalog_entry,
            compaction_projection_intents,
        ) = prepared.into_parts();
        let candidate_bytes = candidate_artifact.bytes_arc();
        if &LogicalRuntimeId::for_session(authority.session_id()) != runtime_id
            || catalog_entry.session_id() != authority.session_id()
            || catalog_entry.persistence_profile()
                != super::RuntimeSessionPersistenceProfile::WholeBlobV1
            || u64::try_from(catalog_entry.message_count()).ok() != Some(message_count)
            || candidate_artifact.row_sha256_token() != authority.candidate_blob_sha256()
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob provisional artifact/catalog does not bind this runtime/session authority"
                    .to_string(),
            });
        }
        let mut inner = self.inner.lock().await;
        let current = inner
            .session_authorities
            .get(&runtime_id.0)
            .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob provisional candidate has no committed base".to_string(),
            })?;
        if current.session_id() != authority.session_id()
            || current.store_revision() != authority.base_store_revision()
            || current.blob_sha256() != authority.base_blob_sha256()
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob provisional candidate base is stale".to_string(),
            });
        }
        if let Some(existing) = inner.whole_blob_provisional_tails.get(&runtime_id.0) {
            if existing.authority == authority {
                if existing.conversation_digest != conversation_digest
                    || existing.message_count != message_count
                {
                    return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                        runtime_id: runtime_id.to_string(),
                        detail: "WholeBlob provisional retry changes bounded candidate facts"
                            .to_string(),
                    });
                }
                return Ok(existing.authority.clone());
            }
            let required_sequence = existing
                .authority
                .candidate_sequence()
                .checked_add(1)
                .ok_or_else(|| {
                    RuntimeStoreError::WriteFailed(
                        "WholeBlob provisional candidate sequence exhausted".to_string(),
                    )
                })?;
            if existing.authority.session_id() != authority.session_id()
                || existing.authority.base_store_revision() != authority.base_store_revision()
                || existing.authority.base_blob_sha256() != authority.base_blob_sha256()
                || existing.authority.run_id() != authority.run_id()
                || authority.candidate_sequence() != required_sequence
            {
                return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                    runtime_id: runtime_id.to_string(),
                    detail: "WholeBlob provisional replacement is stale or skips sequence"
                        .to_string(),
                });
            }
        } else if authority.candidate_sequence() != 1 {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "first WholeBlob provisional candidate sequence must be one".to_string(),
            });
        }
        inner.whole_blob_provisional_tails.insert(
            runtime_id.0.clone(),
            StoredWholeBlobProvisionalTail {
                authority: authority.clone(),
                candidate_bytes,
                conversation_digest,
                message_count,
                catalog_entry,
                compaction_projection_intents,
            },
        );
        Ok(authority)
    }

    async fn load_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<CommittedWholeBlobProvisionalTail>, RuntimeStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if self
            .whole_blob_provisional_tail_reads_refused
            .load(Ordering::SeqCst)
        {
            return Err(RuntimeStoreError::ReadFailed(
                "a row refused the read of the WholeBlob provisional tail".to_string(),
            ));
        }
        let inner = self.inner.lock().await;
        let Some(stored) = inner.whole_blob_provisional_tails.get(&runtime_id.0) else {
            return Ok(None);
        };
        if whole_blob_body_sha256(stored.candidate_bytes.as_ref())
            != stored.authority.candidate_blob_sha256()
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "WholeBlob provisional body digest differs from store authority"
                    .to_string(),
            });
        }
        Ok(Some(CommittedWholeBlobProvisionalTail::new(
            stored.authority.clone(),
            Arc::clone(&stored.candidate_bytes),
        )))
    }

    async fn discard_whole_blob_provisional_tail(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &WholeBlobProvisionalTailAuthority,
    ) -> Result<bool, RuntimeStoreError> {
        let mut inner = self.inner.lock().await;
        if inner
            .whole_blob_provisional_tails
            .get(&runtime_id.0)
            .is_some_and(|stored| &stored.authority == expected)
        {
            inner.whole_blob_provisional_tails.remove(&runtime_id.0);
            return Ok(true);
        }
        Ok(false)
    }
}

/// The delivery-authority compare-and-swap, with the store's state lock held.
fn compare_and_swap_runtime_delivery_authority_locked(
    inner: &mut Inner,
    runtime_id: &LogicalRuntimeId,
    expected_revision: Option<u64>,
    replacement: RuntimeDeliveryAuthorityRecord,
    inserted_delivery: Option<RuntimeDeliveryStoreRecord>,
) -> Result<RuntimeDeliveryAuthorityCasOutcome, RuntimeStoreError> {
    let current = inner.runtime_delivery_authority.get(&runtime_id.0).cloned();
    if current
        .as_ref()
        .map(RuntimeDeliveryAuthorityRecord::revision)
        != expected_revision
    {
        return Ok(RuntimeDeliveryAuthorityCasOutcome::Conflict(current));
    }
    let required_revision = expected_revision
        .map_or(Some(1), |revision| revision.checked_add(1))
        .ok_or_else(|| {
            RuntimeStoreError::WriteFailed(
                "runtime delivery authority revision exhausted u64".into(),
            )
        })?;
    if replacement.revision() != required_revision {
        return Err(RuntimeStoreError::WriteFailed(format!(
            "runtime delivery replacement revision {} is not required successor {required_revision}",
            replacement.revision()
        )));
    }
    if let Some(record) = inserted_delivery.as_ref()
        && let Some(records) = inner.runtime_delivery_records.get(&runtime_id.0)
        && (records.contains_key(&record.sequence())
            || records
                .values()
                .any(|existing| existing.delivery_id() == record.delivery_id()))
    {
        return Err(RuntimeStoreError::WriteFailed(format!(
            "runtime delivery row {} / sequence {} already exists",
            record.delivery_id(),
            record.sequence()
        )));
    }

    inner
        .runtime_delivery_authority
        .insert(runtime_id.0.clone(), replacement.clone());
    if let Some(record) = inserted_delivery {
        // The journal records the one delivery row this adds.
        let _narrow = Narrow::begin(&[Group::DeliveryRecords]);
        touch_runtime_entry(&runtime_id.0, Group::DeliveryRecords, || {
            record.sequence().to_string()
        });
        inner
            .runtime_delivery_records
            .entry(runtime_id.0.clone())
            .or_default()
            .insert(record.sequence(), record);
    }
    Ok(RuntimeDeliveryAuthorityCasOutcome::Applied(replacement))
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl RuntimeStore for InMemoryRuntimeStore {
    fn session_authority_ops(&self) -> &dyn super::RuntimeSessionAuthorityOps {
        self
    }

    /// Test support: the self-fence a row set
    /// ([`InMemoryRuntimeStore::set_self_fence_for_test`]); none otherwise,
    /// as the trait's default.
    #[cfg(any(test, feature = "test-support"))]
    fn self_fence(&self) -> Option<Arc<dyn meerkat_core::host_store::SelfFence>> {
        self.self_fence_for_test
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// No other process can open an in-memory store: this process is the
    /// only possible host of its sessions.
    fn hosting_capability(&self) -> crate::session_hosting::HostingCapability {
        crate::session_hosting::HostingCapability::ProcessLocal
    }

    async fn commit_prepared_session_boundary_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        request: super::PreparedRuntimeSessionCommit,
        write_fence: Arc<dyn super::RuntimeStoreWriteFence>,
    ) -> Result<super::FencedPreparedRuntimeSessionCommitOutcome, RuntimeStoreError> {
        let execution = super::PreparedRuntimeSessionCommitExecution::fenced(request, write_fence)?;
        match super::RuntimeSessionAuthorityOps::commit_prepared_session_boundary_execution(
            self, runtime_id, execution,
        )
        .await
        {
            Ok(result) => Ok(super::FencedPreparedRuntimeSessionCommitOutcome::Applied(
                result,
            )),
            Err(RuntimeStoreError::WriteFenceConflict { reason }) => {
                Ok(super::FencedPreparedRuntimeSessionCommitOutcome::FenceConflict { reason })
            }
            Err(RuntimeStoreError::WriteFenceBackoff { reason }) => {
                Ok(super::FencedPreparedRuntimeSessionCommitOutcome::FenceBackoff { reason })
            }
            Err(error) => Err(error),
        }
    }

    fn supports_compaction_projection_outbox(&self) -> bool {
        true
    }

    fn input_state_batch_cas_implementation_profile(
        &self,
    ) -> InputStateBatchCasImplementationProfile {
        InputStateBatchCasImplementationProfile::MultiWriter
    }

    async fn load_runtime_delivery_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<RuntimeDeliveryAuthorityRecord>, RuntimeStoreError> {
        Ok(self
            .inner
            .lock()
            .await
            .runtime_delivery_authority
            .get(&runtime_id.0)
            .cloned())
    }

    async fn load_runtime_delivery_record(
        &self,
        runtime_id: &LogicalRuntimeId,
        delivery_id: &str,
    ) -> Result<Option<RuntimeDeliveryStoreRecord>, RuntimeStoreError> {
        Ok(self
            .inner
            .lock()
            .await
            .runtime_delivery_records
            .get(&runtime_id.0)
            .and_then(|records| {
                records
                    .values()
                    .find(|record| record.delivery_id() == delivery_id)
            })
            .cloned())
    }

    async fn compare_and_swap_runtime_delivery_authority(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: Option<u64>,
        replacement: RuntimeDeliveryAuthorityRecord,
        inserted_delivery: Option<RuntimeDeliveryStoreRecord>,
    ) -> Result<RuntimeDeliveryAuthorityCasOutcome, RuntimeStoreError> {
        let mut inner = self.inner.lock().await;
        compare_and_swap_runtime_delivery_authority_locked(
            &mut inner,
            runtime_id,
            expected_revision,
            replacement,
            inserted_delivery,
        )
    }

    async fn append_service_call_audit(
        &self,
        batch: super::ServiceCallAuditBatch,
    ) -> Result<(), RuntimeStoreError> {
        if batch.observations.is_empty() {
            return Ok(());
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some((entered, release)) = self.take_service_call_audit_block(&batch.key) {
            entered.notify_one();
            release.notified().await;
        }
        #[cfg(any(test, feature = "test-support"))]
        self.scripted_service_call_audit_append(&batch)?;
        let mut log = self.service_call_audit.lock().map_err(|_| {
            RuntimeStoreError::WriteFailed("service call audit log poisoned".into())
        })?;
        let rows = log.entry(batch.key).or_default();
        rows.try_reserve(batch.observations.len())
            .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
        rows.extend(batch.observations);
        Ok(())
    }

    async fn read_service_call_audit(
        &self,
        key: &super::ServiceCallAuditKey,
    ) -> Result<Vec<super::ServiceCallAuditRecord>, RuntimeStoreError> {
        let log = self
            .service_call_audit
            .lock()
            .map_err(|_| RuntimeStoreError::ReadFailed("service call audit log poisoned".into()))?;
        Ok(log
            .get(key)
            .map(|rows| {
                rows.iter()
                    .zip(0_u64..)
                    .map(|(observation, sequence)| {
                        super::ServiceCallAuditRecord::new(sequence, observation.clone())
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn load_tool_grant(&self, grant_id: &str) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        let tables = self.lock_tool_grants(false)?;
        Ok(tables
            .grants
            .get(grant_id)
            .map(|(_, record)| record.clone()))
    }

    async fn list_tool_grants(
        &self,
        subject_key: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, RuntimeStoreError> {
        self.tool_grant_subject_failure(subject_key, false)?;
        let tables = self.lock_tool_grants(false)?;
        Ok(tables
            .grants
            .iter()
            .filter(|(_, (subject, _))| subject == subject_key)
            .map(|(grant_id, (_, record))| (grant_id.clone(), record.clone()))
            .collect())
    }

    async fn fence_tool_grants(
        &self,
        subjects: &[String],
    ) -> Result<super::FencedToolGrants, RuntimeStoreError> {
        let guard = self.tool_grant_writers.clone().write_owned().await;
        let mut rows = std::collections::BTreeMap::new();
        for subject in subjects {
            rows.insert(subject.clone(), self.list_tool_grants(subject).await?);
        }
        Ok(super::FencedToolGrants {
            rows,
            guard: Box::new(guard),
        })
    }

    async fn put_tool_grant_if_absent(
        &self,
        grant_id: &str,
        subject_key: &str,
        record_json: &[u8],
        audit_rows: &[Vec<u8>],
    ) -> Result<bool, RuntimeStoreError> {
        self.tool_grant_subject_failure(subject_key, true)?;
        let _writer = self.tool_grant_writers.read().await;
        let mut tables = self.lock_tool_grants(true)?;
        if tables.grants.contains_key(grant_id) {
            return Ok(false);
        }
        tables.append_audit(subject_key, audit_rows)?;
        tables.grants.insert(
            grant_id.to_string(),
            (subject_key.to_string(), record_json.to_vec()),
        );
        #[cfg(any(test, feature = "test-support"))]
        if std::mem::take(&mut tables.lose_insert_ack) {
            return Err(RuntimeStoreError::WriteFailed(
                "lost tool grant insert acknowledgement".into(),
            ));
        }
        Ok(true)
    }

    async fn compare_and_put_tool_grant(
        &self,
        grant_id: &str,
        subject_key: &str,
        expected_json: &[u8],
        next_json: &[u8],
        audit_rows: &[Vec<u8>],
    ) -> Result<bool, RuntimeStoreError> {
        self.tool_grant_subject_failure(subject_key, true)?;
        let _writer = self.tool_grant_writers.read().await;
        let mut tables = self.lock_tool_grants(true)?;
        if self.take_tool_grant_conflict()? {
            return Ok(false);
        }
        let matches = tables
            .grants
            .get(grant_id)
            .is_some_and(|(subject, record)| {
                subject == subject_key && record.as_slice() == expected_json
            });
        if !matches {
            return Ok(false);
        }
        tables.append_audit(subject_key, audit_rows)?;
        tables.grants.insert(
            grant_id.to_string(),
            (subject_key.to_string(), next_json.to_vec()),
        );
        Ok(true)
    }

    async fn append_tool_grant_audit(
        &self,
        subject_key: &str,
        audit_rows: &[Vec<u8>],
    ) -> Result<(), RuntimeStoreError> {
        self.tool_grant_subject_failure(subject_key, true)?;
        let mut tables = self.lock_tool_grants(true)?;
        tables.append_audit(subject_key, audit_rows)
    }

    async fn read_tool_grant_audit(
        &self,
        subject_key: &str,
        after: Option<u64>,
        limit: usize,
    ) -> Result<Vec<(u64, Vec<u8>)>, RuntimeStoreError> {
        self.tool_grant_subject_failure(subject_key, false)?;
        let tables = self.lock_tool_grants(false)?;
        let first = after.map_or(0, |after| after.saturating_add(1));
        Ok(tables
            .audit
            .get(subject_key)
            .map(|rows| {
                rows.iter()
                    .zip(0_u64..)
                    .filter(|(_, sequence)| *sequence >= first)
                    .take(limit)
                    .map(|(row, sequence)| (sequence, row.clone()))
                    .collect()
            })
            .unwrap_or_default())
    }

    async fn load_continuation_key_binding(
        &self,
        owner: &str,
        key: &str,
    ) -> Result<Option<ContinuationKeyBinding>, RuntimeStoreError> {
        Ok(self
            .inner
            .lock()
            .await
            .continuation_key_bindings
            .get(&(owner.to_string(), key.to_string()))
            .cloned())
    }

    async fn load_continuation_admission(
        &self,
        address: &LogicalRuntimeId,
        delivery_id: &str,
    ) -> Result<Option<ContinuationAdmission>, RuntimeStoreError> {
        Ok(self
            .inner
            .lock()
            .await
            .continuation_admissions
            .get(&(address.0.clone(), delivery_id.to_string()))
            .cloned())
    }

    async fn transition_continuation_admission(
        &self,
        address: &LogicalRuntimeId,
        delivery_id: &str,
        transition: ContinuationAdmissionTransition,
    ) -> Result<ContinuationAdmissionOutcome, RuntimeStoreError> {
        let mut inner = self.inner.lock().await;
        let entry_key = (address.0.clone(), delivery_id.to_string());
        let current = inner.continuation_admissions.get(&entry_key).cloned();
        let Some(next) = transition.next(current.as_ref()) else {
            return Ok(ContinuationAdmissionOutcome::Rejected { current });
        };
        match next {
            ContinuationAdmissionEntry::Holds(next) => {
                inner
                    .continuation_admissions
                    .insert(entry_key, next.clone());
                Ok(ContinuationAdmissionOutcome::Transitioned(next))
            }
            ContinuationAdmissionEntry::Released => {
                inner.continuation_admissions.remove(&entry_key);
                Ok(ContinuationAdmissionOutcome::Released)
            }
        }
    }

    async fn compare_and_swap_runtime_delivery_authority_with_key_binding(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: Option<u64>,
        replacement: RuntimeDeliveryAuthorityRecord,
        inserted_delivery: RuntimeDeliveryStoreRecord,
        binding: ContinuationKeyBinding,
    ) -> Result<KeyedRuntimeDeliveryCasOutcome, RuntimeStoreError> {
        let mut inner = self.inner.lock().await;
        let pair = (binding.owner.clone(), binding.key.clone());
        if let Some(existing) = inner.continuation_key_bindings.get(&pair) {
            return Ok(KeyedRuntimeDeliveryCasOutcome::KeyAlreadyBound(
                existing.clone(),
            ));
        }
        match compare_and_swap_runtime_delivery_authority_locked(
            &mut inner,
            runtime_id,
            expected_revision,
            replacement,
            Some(inserted_delivery),
        )? {
            RuntimeDeliveryAuthorityCasOutcome::Applied(record) => {
                inner.continuation_key_bindings.insert(pair, binding);
                Ok(KeyedRuntimeDeliveryCasOutcome::Applied(record))
            }
            RuntimeDeliveryAuthorityCasOutcome::Conflict(current) => {
                Ok(KeyedRuntimeDeliveryCasOutcome::Conflict(current))
            }
        }
    }

    async fn list_runtime_delivery_authorities(
        &self,
    ) -> Result<Vec<(LogicalRuntimeId, RuntimeDeliveryAuthorityRecord)>, RuntimeStoreError> {
        Ok(self
            .inner
            .lock()
            .await
            .runtime_delivery_authority
            .iter()
            .map(|(runtime_id, record)| (LogicalRuntimeId::new(runtime_id.clone()), record.clone()))
            .collect())
    }

    /// The facts of every runtime the store holds, read under its locks:
    /// `inner`, then the ops lifecycle state.
    async fn list_runtimes_with_recovery_work(
        &self,
    ) -> Result<Vec<LogicalRuntimeId>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let ops = self
            .ops_lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(runtimes_with_recovery_work(&inner, &ops))
    }

    /// One runtime's facts, read under the same locks as the scan.
    async fn runtime_holds_recovery_work(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<bool, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let ops = self
            .ops_lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(runtime_holds_recovery_work_in(&inner, &ops, &runtime_id.0))
    }

    async fn list_runtime_delivery_records(
        &self,
        runtime_id: &LogicalRuntimeId,
        after_sequence: u64,
        limit: usize,
    ) -> Result<Vec<RuntimeDeliveryStoreRecord>, RuntimeStoreError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        Ok(self
            .inner
            .lock()
            .await
            .runtime_delivery_records
            .get(&runtime_id.0)
            .into_iter()
            .flat_map(|records| {
                records
                    .range((
                        std::ops::Bound::Excluded(after_sequence),
                        std::ops::Bound::Unbounded,
                    ))
                    .take(limit)
                    .map(|(_, record)| record.clone())
            })
            .collect())
    }

    fn persist_auth_oauth_flow_snapshot(
        &self,
        snapshot_json: &[u8],
    ) -> Result<(), RuntimeStoreError> {
        #[cfg(test)]
        self.auth_oauth_flow_store_calls
            .fetch_add(1, Ordering::AcqRel);
        *self
            .auth_oauth_flow_snapshot
            .lock()
            .map_err(|err| RuntimeStoreError::WriteFailed(err.to_string()))? =
            Some(snapshot_json.to_vec());
        Ok(())
    }

    fn load_auth_oauth_flow_snapshot(&self) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        #[cfg(test)]
        self.auth_oauth_flow_store_calls
            .fetch_add(1, Ordering::AcqRel);
        self.auth_oauth_flow_snapshot
            .lock()
            .map(|snapshot| snapshot.clone())
            .map_err(|err| RuntimeStoreError::ReadFailed(err.to_string()))
    }

    fn update_auth_oauth_flow_snapshot(
        &self,
        update: &mut AuthOAuthFlowSnapshotUpdate<'_>,
    ) -> Result<(), RuntimeStoreError> {
        #[cfg(test)]
        self.auth_oauth_flow_store_calls
            .fetch_add(1, Ordering::AcqRel);
        let mut snapshot = self
            .auth_oauth_flow_snapshot
            .lock()
            .map_err(|err| RuntimeStoreError::WriteFailed(err.to_string()))?;
        let next = update(snapshot.as_deref())?;
        *snapshot = Some(next);
        Ok(())
    }

    async fn commit_session_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_delta: SerializedSessionSnapshot,
    ) -> Result<(), RuntimeStoreError> {
        let prepared = parsed_whole_blob_snapshot(session_delta)?;
        self.commit_session_snapshot_inner(runtime_id, prepared)
            .await
            .map(|_| ())
    }

    /// Create-only: the document, its authority, its catalog entry and its
    /// pending intents' outbox rows land under one lock acquisition, after
    /// every check that can refuse.
    async fn import_whole_blob_session(
        &self,
        runtime_id: &LogicalRuntimeId,
        snapshot: SerializedSessionSnapshot,
    ) -> Result<super::WholeBlobSessionImport, RuntimeStoreError> {
        let prepared = parsed_whole_blob_snapshot(snapshot)?;
        if &LogicalRuntimeId::for_session(prepared.session().id()) != runtime_id {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: format!(
                    "imported WholeBlob session {} does not bind this runtime",
                    prepared.session().id()
                ),
            });
        }
        let intents = super::validated_compaction_projection_intents(prepared.session())?;
        let mut inner = self.inner.lock().await;
        if let Some(current) = inner.session_authorities.get(&runtime_id.0) {
            if current.session_id() == prepared.session().id()
                && current.blob_sha256() == prepared.blob_sha256()
            {
                return Ok(super::WholeBlobSessionImport::AlreadyCurrent(
                    current.clone(),
                ));
            }
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: format!(
                    "the runtime already has another committed session document (store \
                     revision {}, {}); an import never overwrites it",
                    current.store_revision(),
                    current.blob_sha256()
                ),
            });
        }
        if let Some(existing) = inner.compaction_projection_outbox.get(&runtime_id.0) {
            for intent in &intents {
                if let Some(entry) = existing.get(&intent.projection) {
                    if entry.finalized {
                        return Err(RuntimeStoreError::WriteFailed(format!(
                            "imported session replays finalized compaction intent {}",
                            intent.projection.revision()
                        )));
                    }
                    if entry.intent != *intent {
                        return Err(RuntimeStoreError::WriteFailed(format!(
                            "conflicting compaction outbox intent for rewrite {}",
                            intent.projection.revision()
                        )));
                    }
                }
            }
        }
        // The document write is the last step that can refuse; the outbox
        // rows below land with it under this lock.
        let authority =
            commit_prepared_whole_blob_snapshot_locked(&mut inner, runtime_id, prepared)?;
        if !intents.is_empty() {
            let outbox = inner
                .compaction_projection_outbox
                .entry(runtime_id.0.clone())
                .or_default();
            for intent in intents {
                outbox
                    .entry(intent.projection.clone())
                    .or_insert(CompactionOutboxEntry {
                        intent,
                        finalized: false,
                    });
            }
        }
        Ok(super::WholeBlobSessionImport::Created(authority))
    }

    async fn commit_prepared_whole_blob_rewrite_boundary(
        &self,
        runtime_id: &LogicalRuntimeId,
        boundary: PreparedWholeBlobRewriteStoreParts,
    ) -> Result<WholeBlobStoreAuthority, RuntimeStoreError> {
        let (
            expected,
            successor_session_id,
            successor_blob_sha256,
            successor_bytes,
            mut successor_catalog_entry,
            compaction_projection_intents,
        ) = boundary.into_tuple();
        if expected.session_id() != &successor_session_id
            || &LogicalRuntimeId::for_session(&successor_session_id) != runtime_id
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "prepared WholeBlob rewrite authorities do not bind this runtime/session"
                    .to_string(),
            });
        }
        let mut inner = self.inner.lock().await;
        let current = inner
            .session_authorities
            .get(&runtime_id.0)
            .ok_or_else(|| RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "prepared WholeBlob predecessor authority is absent".to_string(),
            })?;
        ensure_compaction_intents_already_outboxed_list(
            &inner,
            runtime_id,
            &compaction_projection_intents,
        )?;
        let successor_revision = expected.store_revision().checked_add(1).ok_or_else(|| {
            RuntimeStoreError::WriteFailed(format!(
                "WholeBlob store revision exhausted for runtime {runtime_id}"
            ))
        })?;
        let exact_idempotent_successor = current.session_id() == &successor_session_id
            && current.blob_sha256() == successor_blob_sha256
            && ((current == &expected && expected.blob_sha256() == successor_blob_sha256)
                || current.store_revision() == successor_revision);
        if exact_idempotent_successor {
            return Ok(current.clone());
        }
        if current != &expected {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail:
                    "prepared WholeBlob predecessor revision/token does not match current authority"
                        .to_string(),
            });
        }
        ensure_whole_blob_cas_has_no_provisional_tail(&inner, runtime_id)?;
        // `PreparedWholeBlobRewriteStoreParts` is non-constructible outside the
        // core preparation module: its successor token was derived from these
        // exact shared bytes once before the CAS. Re-hashing the complete
        // successor here would turn the single prepared final-document hash
        // into a second O(document) pass without adding store-local authority.
        successor_catalog_entry.set_runtime_state(
            inner
                .session_catalog
                .get(&runtime_id.0)
                .and_then(super::RuntimeSessionCatalogEntry::runtime_state),
        );
        inner.sessions.insert(runtime_id.0.clone(), successor_bytes);
        let successor = WholeBlobStoreAuthority::issued(
            successor_session_id,
            successor_revision,
            successor_blob_sha256,
        )?;
        inner
            .session_authorities
            .insert(runtime_id.0.clone(), successor.clone());
        inner
            .session_catalog
            .insert(runtime_id.0.clone(), successor_catalog_entry);
        inner.projection_quarantine.remove(&runtime_id.0);
        Ok(successor)
    }

    fn supports_whole_blob_run_rebase(&self) -> bool {
        true
    }

    async fn commit_prepared_whole_blob_run_rebase(
        &self,
        runtime_id: &LogicalRuntimeId,
        rebase: super::PreparedWholeBlobRunRebaseStoreParts,
    ) -> Result<super::WholeBlobRunRebaseOutcome, RuntimeStoreError> {
        let (issued_committed, issued_tail) = rebase.issued_authorities()?;
        let (
            rewrite,
            expected_tail,
            _run_id,
            _candidate_blob_sha256,
            candidate_bytes,
            conversation_digest,
            message_count,
            candidate_catalog_entry,
            candidate_compaction_intents,
        ) = rebase.into_parts();
        let (
            expected,
            successor_session_id,
            _successor_blob_sha256,
            successor_bytes,
            mut successor_catalog_entry,
            compaction_projection_intents,
        ) = rewrite.into_tuple();
        if expected.session_id() != &successor_session_id
            || &LogicalRuntimeId::for_session(&successor_session_id) != runtime_id
            || candidate_catalog_entry.session_id() != &successor_session_id
            || candidate_catalog_entry.persistence_profile()
                != super::RuntimeSessionPersistenceProfile::WholeBlobV1
            || u64::try_from(candidate_catalog_entry.message_count()).ok() != Some(message_count)
        {
            return Err(RuntimeStoreError::SessionPersistenceAuthorityConflict {
                runtime_id: runtime_id.to_string(),
                detail: "prepared WholeBlob re-base does not bind this runtime/session".to_string(),
            });
        }
        let mut inner = self.inner.lock().await;
        let current = inner.session_authorities.get(&runtime_id.0).cloned();
        let current_tail = inner
            .whole_blob_provisional_tails
            .get(&runtime_id.0)
            .map(|tail| tail.authority.clone());
        if current.as_ref() == Some(&issued_committed)
            && current_tail.as_ref() == Some(&issued_tail)
        {
            return Ok(super::WholeBlobRunRebaseOutcome::Applied {
                committed: issued_committed,
                tail: issued_tail,
            });
        }
        if current.as_ref() != Some(&expected) || current_tail != expected_tail {
            return Ok(super::WholeBlobRunRebaseOutcome::Stale);
        }
        // The re-base is the compaction's boundary: its intents enter the
        // outbox here, unless the outbox already finalized one or holds it
        // with other content.
        if let Some(existing) = inner.compaction_projection_outbox.get(&runtime_id.0) {
            for intent in &*compaction_projection_intents {
                if let Some(entry) = existing.get(&intent.projection) {
                    if entry.finalized {
                        return Err(RuntimeStoreError::WriteFailed(format!(
                            "WholeBlob re-base replays finalized compaction intent {}",
                            intent.projection.revision()
                        )));
                    }
                    if entry.intent != *intent {
                        return Err(RuntimeStoreError::WriteFailed(format!(
                            "conflicting compaction outbox intent for rewrite {}",
                            intent.projection.revision()
                        )));
                    }
                }
            }
        }
        // Everything below is infallible under this lock: the successor, its
        // outbox rows and the new tail land together or not at all.
        successor_catalog_entry.set_runtime_state(
            inner
                .session_catalog
                .get(&runtime_id.0)
                .and_then(super::RuntimeSessionCatalogEntry::runtime_state),
        );
        inner.sessions.insert(runtime_id.0.clone(), successor_bytes);
        inner
            .session_authorities
            .insert(runtime_id.0.clone(), issued_committed.clone());
        inner
            .session_catalog
            .insert(runtime_id.0.clone(), successor_catalog_entry);
        inner.projection_quarantine.remove(&runtime_id.0);
        let outbox = inner
            .compaction_projection_outbox
            .entry(runtime_id.0.clone())
            .or_default();
        for intent in &*compaction_projection_intents {
            outbox
                .entry(intent.projection.clone())
                .or_insert(CompactionOutboxEntry {
                    intent: intent.clone(),
                    finalized: false,
                });
        }
        inner.whole_blob_provisional_tails.insert(
            runtime_id.0.clone(),
            StoredWholeBlobProvisionalTail {
                authority: issued_tail.clone(),
                candidate_bytes,
                conversation_digest,
                message_count,
                catalog_entry: candidate_catalog_entry,
                compaction_projection_intents: candidate_compaction_intents,
            },
        );
        Ok(super::WholeBlobRunRebaseOutcome::Applied {
            committed: issued_committed,
            tail: issued_tail,
        })
    }

    async fn atomic_apply(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_delta: Option<SerializedSessionSnapshot>,
        receipt: RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: Option<meerkat_core::types::SessionId>,
    ) -> Result<(), RuntimeStoreError> {
        let prepared = session_delta.map(parsed_whole_blob_snapshot).transpose()?;
        self.atomic_apply_prepared_whole_blob(
            runtime_id,
            prepared,
            receipt,
            input_updates,
            session_store_key,
            super::ReceiptOnlyTailAdmission::NoTail,
        )
        .await
        .map(|_| ())
    }

    async fn load_pending_compaction_projections(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Vec<meerkat_core::CompactionProjectionIntent>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let mut pending = inner
            .compaction_projection_outbox
            .get(&runtime_id.0)
            .into_iter()
            .flat_map(HashMap::values)
            .filter(|entry| !entry.finalized)
            .map(|entry| entry.intent.clone())
            .collect::<Vec<_>>();
        pending.sort_by(|left, right| {
            left.projection
                .session_id()
                .to_string()
                .cmp(&right.projection.session_id().to_string())
                .then_with(|| {
                    left.projection
                        .parent_revision()
                        .cmp(right.projection.parent_revision())
                })
                .then_with(|| left.projection.revision().cmp(right.projection.revision()))
                .then_with(|| {
                    left.projection
                        .commit_fingerprint()
                        .cmp(right.projection.commit_fingerprint())
                })
        });
        Ok(pending)
    }

    async fn mark_compaction_projection_finalized(
        &self,
        runtime_id: &LogicalRuntimeId,
        projection: &meerkat_core::CompactionProjectionId,
    ) -> Result<(), RuntimeStoreError> {
        let mut inner = self.inner.lock().await;
        let outbox_exists = inner
            .compaction_projection_outbox
            .get(&runtime_id.0)
            .is_some_and(|entries| entries.contains_key(projection));
        if !outbox_exists {
            return Err(RuntimeStoreError::NotFound(format!(
                "compaction outbox rewrite {}",
                projection.revision()
            )));
        }
        let cleaned_snapshot = inner
            .sessions
            .get(&runtime_id.0)
            .map(|snapshot| {
                let mut session = deserialize_persisted_session(snapshot)?;
                complete_compaction_projection_intent(&mut session, projection)?;
                let artifact = session
                    .to_persisted_artifact()
                    .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
                let authority = issue_whole_blob_store_authority(
                    inner.session_authorities.get(&runtime_id.0),
                    session.id(),
                    artifact.row_sha256_token(),
                )?;
                Ok((artifact.bytes_arc(), authority))
            })
            .transpose()?;
        let entry = inner
            .compaction_projection_outbox
            .get_mut(&runtime_id.0)
            .and_then(|entries| entries.get_mut(projection))
            .ok_or_else(|| {
                RuntimeStoreError::NotFound(format!(
                    "compaction outbox rewrite {}",
                    projection.revision()
                ))
            })?;
        entry.finalized = true;
        if let Some((cleaned_snapshot, authority)) = cleaned_snapshot {
            inner
                .sessions
                .insert(runtime_id.0.clone(), cleaned_snapshot);
            inner
                .session_authorities
                .insert(runtime_id.0.clone(), authority);
        }
        Ok(())
    }

    async fn atomic_apply_with_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        session_delta: SerializedSessionSnapshot,
        receipt: RunBoundaryReceipt,
        machine_lifecycle: MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<(), RuntimeStoreError> {
        let prepared = parsed_whole_blob_snapshot(session_delta)?;
        self.atomic_apply_prepared_whole_blob_with_machine_lifecycle(
            runtime_id,
            prepared,
            receipt,
            machine_lifecycle,
            input_updates,
            session_store_key,
        )
        .await
        .map(|_| ())
    }

    async fn load_input_states(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Vec<InputStateRow>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let states = inner
            .input_states
            .get(&runtime_id.0)
            .map(|m| {
                m.values()
                    .cloned()
                    .map(|state| InputStateRow::Decoded(Box::new(state)))
                    .collect()
            })
            .unwrap_or_default();
        Ok(states)
    }

    async fn load_boundary_receipt(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
        sequence: u64,
    ) -> Result<Option<RunBoundaryReceipt>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let key = ReceiptKey {
            runtime_id: runtime_id.0.clone(),
            run_id: run_id.clone(),
            sequence,
        };
        Ok(inner.receipts.get(&key).cloned())
    }

    async fn load_committed_boundary_receipts(
        &self,
        runtime_id: &LogicalRuntimeId,
        run_id: &RunId,
    ) -> Result<Vec<RunBoundaryReceipt>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let mut receipts = inner
            .receipts
            .iter()
            .filter(|(key, _)| key.runtime_id == runtime_id.0 && key.run_id == *run_id)
            .map(|(_, receipt)| receipt.clone())
            .collect::<Vec<_>>();
        receipts.sort_by_key(|receipt| receipt.sequence);
        Ok(receipts)
    }

    async fn load_input_states_with_versions(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<PreparedRecoveryInputSnapshot, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        prepared_memory_recovery_input_snapshot(&inner, runtime_id)
    }

    async fn load_session_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<Arc<Vec<u8>>>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        Ok(inner.sessions.get(&runtime_id.0).cloned())
    }

    async fn clear_session_snapshot(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        let mut inner = self.inner.lock().await;
        inner.sessions.remove(&runtime_id.0);
        inner.session_authorities.remove(&runtime_id.0);
        inner.session_catalog.remove(&runtime_id.0);
        inner.whole_blob_provisional_tails.remove(&runtime_id.0);
        Ok(())
    }

    async fn replace_session_snapshot_if_current(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_current: &[u8],
        replacement: Vec<u8>,
    ) -> Result<bool, RuntimeStoreError> {
        let replacement = parsed_whole_blob_snapshot(SerializedSessionSnapshot {
            session_snapshot: Arc::new(replacement),
        })?;
        let (replacement_session, replacement, blob_sha256) = replacement.into_parts();
        let mut inner = self.inner.lock().await;
        let Some(current) = inner.sessions.get(&runtime_id.0) else {
            return Ok(false);
        };
        if current.as_ref() != expected_current {
            return Ok(false);
        }
        ensure_compaction_intents_already_outboxed(
            &inner,
            runtime_id,
            replacement_session.as_ref(),
        )?;
        let authority = issue_whole_blob_store_authority(
            inner.session_authorities.get(&runtime_id.0),
            replacement_session.id(),
            &blob_sha256,
        )?;
        inner
            .sessions
            .insert(runtime_id.0.clone(), replacement.session_snapshot);
        inner
            .session_authorities
            .insert(runtime_id.0.clone(), authority);
        inner.projection_quarantine.remove(&runtime_id.0);
        Ok(true)
    }

    async fn clear_session_snapshot_if_current(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_current: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        let mut inner = self.inner.lock().await;
        let Some(current) = inner.sessions.get(&runtime_id.0) else {
            return Ok(false);
        };
        if current.as_ref() != expected_current {
            return Ok(false);
        }
        inner.sessions.remove(&runtime_id.0);
        inner.session_authorities.remove(&runtime_id.0);
        inner.session_catalog.remove(&runtime_id.0);
        inner.whole_blob_provisional_tails.remove(&runtime_id.0);
        // Record the in-memory quarantine marker atomically with the snapshot
        // removal, mirroring the durable SQLite path.
        inner.projection_quarantine.insert(runtime_id.0.clone());
        Ok(true)
    }

    async fn is_runtime_projection_quarantined(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<bool, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        Ok(inner.projection_quarantine.contains(&runtime_id.0))
    }

    async fn persist_input_state(
        &self,
        runtime_id: &LogicalRuntimeId,
        state: &InputStatePersistenceRecord,
    ) -> Result<(), RuntimeStoreError> {
        let mut inner = self.inner.lock().await;
        let update = (
            state.clone_stored(),
            state.expected_row_digest().map(str::to_owned),
        );
        precheck_fenced_input_updates(
            inner.input_states.get(&runtime_id.0),
            std::slice::from_ref(&update),
        )?;
        let (bundle, _expected) = update;
        store_input_state(&mut inner, &runtime_id.0, bundle)
    }

    async fn persist_input_states_atomically(
        &self,
        runtime_id: &LogicalRuntimeId,
        records: &[InputStatePersistenceRecord],
    ) -> Result<(), RuntimeStoreError> {
        #[cfg(test)]
        {
            let refusal = self
                .atomic_input_persist_refusals
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .pop_front();
            {
                let mut counted = self
                    .counted_atomic_input_write
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if counted.counting {
                    counted.attempts += 1;
                    // The attempt the store takes ends the counted write.
                    counted.counting = refusal.is_some();
                }
            }
            if let Some((wait, refusal)) = refusal {
                if !wait.is_zero() {
                    crate::tokio::time::sleep(wait).await;
                }
                return Err(refusal);
            }
        }
        #[cfg(test)]
        {
            let gate = self
                .atomic_input_persist_before
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((entered, release)) = gate {
                // Register before signalling: a test may release with notify_waiters().
                let released = release.notified();
                entered.notify_one();
                released.await;
            }
        }
        let mut inner = self.inner.lock().await;
        let updates = records
            .iter()
            .map(|record| {
                (
                    record.clone_stored(),
                    record.expected_row_digest().map(str::to_owned),
                )
            })
            .collect::<Vec<_>>();
        precheck_fenced_input_updates(inner.input_states.get(&runtime_id.0), &updates)?;
        let prepared = prepare_memory_input_state_mutations(
            &inner,
            &runtime_id.0,
            updates
                .into_iter()
                .map(|(bundle, _expected)| MemoryInputStateMutation::Upsert(bundle))
                .collect(),
        )?;
        apply_prepared_memory_input_state_mutations(&mut inner, &runtime_id.0, prepared);
        #[cfg(test)]
        if self
            .atomic_input_persist_ack_loss
            .swap(false, Ordering::AcqRel)
        {
            return Err(RuntimeStoreError::WriteFailed(
                "scripted atomic input persistence acknowledgement lost after commit".into(),
            ));
        }
        Ok(())
    }

    async fn compare_and_swap_input_states_atomically(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &[StoredInputState],
        replacements: &[InputStatePersistenceRecord],
    ) -> Result<InputStateBatchCasOutcome, RuntimeStoreError> {
        // Serialize and validate the full request before taking the mutation
        // lock, so no fallible request preparation can occur after writes.
        let prepared = prepare_input_state_batch_cas(expected, replacements)?;
        if prepared.is_empty() {
            return Ok(InputStateBatchCasOutcome::Swapped);
        }

        #[cfg(test)]
        let before_block = {
            self.input_state_batch_cas_before
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        };
        #[cfg(test)]
        if let Some((entered, release)) = before_block {
            // Register before signalling: a test may release with notify_waiters().
            let released = release.notified();
            entered.notify_one();
            released.await;
        }

        {
            let mut inner = self.inner.lock().await;
            let Some(states) = inner.input_states.get(&runtime_id.0) else {
                return Ok(InputStateBatchCasOutcome::Stale);
            };
            let mut all_expected = true;
            let mut all_replacements = true;
            for row in &prepared {
                let Some(current) = states.get(&row.input_id) else {
                    return Ok(InputStateBatchCasOutcome::Stale);
                };
                let current_json = serde_json::to_vec(current)
                    .map_err(|error| RuntimeStoreError::ReadFailed(error.to_string()))?;
                if current_json != row.expected_json {
                    all_expected = false;
                }
                if current_json != row.replacement_json {
                    all_replacements = false;
                }
            }
            if all_replacements {
                return Ok(InputStateBatchCasOutcome::Swapped);
            }
            if !all_expected {
                return Ok(InputStateBatchCasOutcome::Stale);
            }
            let _ = states;
            let prepared = prepare_memory_input_state_mutations(
                &inner,
                &runtime_id.0,
                prepared
                    .into_iter()
                    .map(|row| MemoryInputStateMutation::Upsert(row.replacement))
                    .collect(),
            )?;
            apply_prepared_memory_input_state_mutations(&mut inner, &runtime_id.0, prepared);
        }

        #[cfg(test)]
        let after_commit_block = {
            self.input_state_batch_cas_after_commit
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
        };
        #[cfg(test)]
        if let Some((entered, release)) = after_commit_block {
            // Register before signalling: a test may release with notify_waiters().
            let released = release.notified();
            entered.notify_one();
            released.await;
        }
        Ok(InputStateBatchCasOutcome::Swapped)
    }

    async fn compare_and_swap_input_states_atomically_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: &[StoredInputState],
        replacements: &[InputStatePersistenceRecord],
        write_fence: Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedInputStateBatchCasOutcome, RuntimeStoreError> {
        // A fence that answers Backoff is tried again with the store lock
        // released between attempts; each attempt re-reads the rows.
        let mut retry = super::FenceBackoffRetry::for_fence(Some(write_fence.as_ref()));
        loop {
            let prepared = prepare_input_state_batch_cas(expected, replacements)?;
            if prepared.is_empty() {
                return Ok(FencedInputStateBatchCasOutcome::Swapped);
            }

            let fence_outcome = {
                let mut inner = self.inner.lock().await;
                let Some(states) = inner.input_states.get(&runtime_id.0) else {
                    return Ok(FencedInputStateBatchCasOutcome::Stale);
                };
                let mut all_expected = true;
                let mut all_replacements = true;
                for row in &prepared {
                    let Some(current) = states.get(&row.input_id) else {
                        return Ok(FencedInputStateBatchCasOutcome::Stale);
                    };
                    let current_json = serde_json::to_vec(current)
                        .map_err(|error| RuntimeStoreError::ReadFailed(error.to_string()))?;
                    if current_json != row.expected_json {
                        all_expected = false;
                    }
                    if current_json != row.replacement_json {
                        all_replacements = false;
                    }
                }
                if !all_replacements && !all_expected {
                    return Ok(FencedInputStateBatchCasOutcome::Stale);
                }

                let _ = states;
                let prepared = if all_replacements {
                    Vec::new()
                } else {
                    prepare_memory_input_state_mutations(
                        &inner,
                        &runtime_id.0,
                        prepared
                            .into_iter()
                            .map(|row| MemoryInputStateMutation::Upsert(row.replacement))
                            .collect(),
                    )?
                };
                execute_runtime_store_write_fence(write_fence.as_ref(), || {
                    apply_prepared_memory_input_state_mutations(
                        &mut inner,
                        &runtime_id.0,
                        prepared,
                    );
                    Ok(())
                })?
            };
            match fence_outcome {
                RuntimeStoreWriteFenceOutcome::Applied => {
                    return Ok(FencedInputStateBatchCasOutcome::Swapped);
                }
                RuntimeStoreWriteFenceOutcome::Conflict { reason } => {
                    return Ok(FencedInputStateBatchCasOutcome::FenceConflict { reason });
                }
                RuntimeStoreWriteFenceOutcome::Backoff { reason } => {
                    if !retry.pause().await {
                        return Ok(FencedInputStateBatchCasOutcome::FenceBackoff { reason });
                    }
                }
            }
        }
    }

    async fn compare_and_swap_recovery_input_states_atomically(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: RecoveryInputSetRevision,
        mutations: &[RecoveryInputStateMutation],
    ) -> Result<InputStateBatchCasOutcome, RuntimeStoreError> {
        let prepared = prepare_recovery_input_state_mutations(mutations)?;
        let mut inner = self.inner.lock().await;
        let current_revision = inner
            .recovery_input_set_revisions
            .get(&runtime_id.0)
            .copied()
            .unwrap_or(0);
        if current_revision != expected_revision.store_generation() {
            return Ok(InputStateBatchCasOutcome::Stale);
        }

        let states = inner.input_states.get(&runtime_id.0);
        let mut changed = Vec::new();
        for mutation in prepared {
            let Some(current) = states.and_then(|states| states.get(mutation.input_id())) else {
                return Ok(InputStateBatchCasOutcome::Stale);
            };
            if memory_input_row_version_digest(current)? != mutation.expected_row_digest() {
                return Ok(InputStateBatchCasOutcome::Stale);
            }
            match &mutation {
                PreparedRecoveryInputStateMutation::Upsert { replacement, .. } => {
                    let current_bytes = serde_json::to_vec(current)
                        .map_err(|error| RuntimeStoreError::ReadFailed(error.to_string()))?;
                    let replacement_bytes = serde_json::to_vec(replacement)
                        .map_err(|error| RuntimeStoreError::WriteFailed(error.to_string()))?;
                    if current_bytes != replacement_bytes {
                        changed.push(mutation);
                    }
                }
                PreparedRecoveryInputStateMutation::Delete { .. } => {
                    super::refuse_recovery_delete_of_a_kept_input_row(runtime_id, current)?;
                    changed.push(mutation);
                }
            }
        }
        let prepared = prepare_memory_input_state_mutations(
            &inner,
            &runtime_id.0,
            changed
                .into_iter()
                .map(|mutation| match mutation {
                    PreparedRecoveryInputStateMutation::Upsert { replacement, .. } => {
                        MemoryInputStateMutation::Upsert(replacement)
                    }
                    PreparedRecoveryInputStateMutation::Delete { input_id, .. } => {
                        MemoryInputStateMutation::Delete(input_id)
                    }
                })
                .collect(),
        )?;
        apply_prepared_memory_input_state_mutations(&mut inner, &runtime_id.0, prepared);
        Ok(InputStateBatchCasOutcome::Swapped)
    }

    async fn compare_and_swap_recovery_input_states_atomically_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected_revision: RecoveryInputSetRevision,
        mutations: &[RecoveryInputStateMutation],
        write_fence: Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedInputStateBatchCasOutcome, RuntimeStoreError> {
        // A fence that answers Backoff is tried again with the store lock
        // released between attempts; each attempt re-reads the rows.
        let mut retry = super::FenceBackoffRetry::for_fence(Some(write_fence.as_ref()));
        loop {
            let prepared = prepare_recovery_input_state_mutations(mutations)?;
            let fence_outcome = {
                let mut inner = self.inner.lock().await;
                let current_revision = inner
                    .recovery_input_set_revisions
                    .get(&runtime_id.0)
                    .copied()
                    .unwrap_or(0);
                if current_revision != expected_revision.store_generation() {
                    return Ok(FencedInputStateBatchCasOutcome::Stale);
                }

                let states = inner.input_states.get(&runtime_id.0);
                let mut changed = Vec::new();
                for mutation in prepared {
                    let Some(current) = states.and_then(|states| states.get(mutation.input_id()))
                    else {
                        return Ok(FencedInputStateBatchCasOutcome::Stale);
                    };
                    if memory_input_row_version_digest(current)? != mutation.expected_row_digest() {
                        return Ok(FencedInputStateBatchCasOutcome::Stale);
                    }
                    match &mutation {
                        PreparedRecoveryInputStateMutation::Upsert { replacement, .. } => {
                            let current_bytes = serde_json::to_vec(current).map_err(|error| {
                                RuntimeStoreError::ReadFailed(error.to_string())
                            })?;
                            let replacement_bytes =
                                serde_json::to_vec(replacement).map_err(|error| {
                                    RuntimeStoreError::WriteFailed(error.to_string())
                                })?;
                            if current_bytes != replacement_bytes {
                                changed.push(mutation);
                            }
                        }
                        PreparedRecoveryInputStateMutation::Delete { .. } => {
                            super::refuse_recovery_delete_of_a_kept_input_row(runtime_id, current)?;
                            changed.push(mutation);
                        }
                    }
                }
                let prepared = prepare_memory_input_state_mutations(
                    &inner,
                    &runtime_id.0,
                    changed
                        .into_iter()
                        .map(|mutation| match mutation {
                            PreparedRecoveryInputStateMutation::Upsert { replacement, .. } => {
                                MemoryInputStateMutation::Upsert(replacement)
                            }
                            PreparedRecoveryInputStateMutation::Delete { input_id, .. } => {
                                MemoryInputStateMutation::Delete(input_id)
                            }
                        })
                        .collect(),
                )?;

                execute_runtime_store_write_fence(write_fence.as_ref(), || {
                    apply_prepared_memory_input_state_mutations(
                        &mut inner,
                        &runtime_id.0,
                        prepared,
                    );
                    Ok(())
                })?
            };
            match fence_outcome {
                RuntimeStoreWriteFenceOutcome::Applied => {
                    return Ok(FencedInputStateBatchCasOutcome::Swapped);
                }
                RuntimeStoreWriteFenceOutcome::Conflict { reason } => {
                    return Ok(FencedInputStateBatchCasOutcome::FenceConflict { reason });
                }
                RuntimeStoreWriteFenceOutcome::Backoff { reason } => {
                    if !retry.pause().await {
                        return Ok(FencedInputStateBatchCasOutcome::FenceBackoff { reason });
                    }
                }
            }
        }
    }

    async fn load_input_state(
        &self,
        runtime_id: &LogicalRuntimeId,
        input_id: &InputId,
    ) -> Result<Option<StoredInputState>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let state = inner
            .input_states
            .get(&runtime_id.0)
            .and_then(|m| m.get(input_id).cloned());
        Ok(state)
    }

    async fn load_input_state_by_idempotency_key(
        &self,
        runtime_id: &LogicalRuntimeId,
        key: &IdempotencyKey,
    ) -> Result<Option<ExactInputStateObservation>, RuntimeStoreError> {
        let inner = self.inner.lock().await;
        let uncertain = |evidence_input_id: String, reason: String| {
            RuntimeStoreError::InputIdempotencyIndexUncertain {
                runtime_id: runtime_id.to_string(),
                key: key.to_string(),
                evidence_input_id,
                reason,
            }
        };
        let Some(input_id) = inner
            .input_idempotency_index
            .get(&runtime_id.0)
            .and_then(|index| index.get(&key.0))
        else {
            return Ok(None);
        };
        let state = inner
            .input_states
            .get(&runtime_id.0)
            .and_then(|states| states.get(input_id))
            .cloned()
            .ok_or_else(|| {
                uncertain(
                    input_id.to_string(),
                    "index names a missing source input row".to_string(),
                )
            })?;
        if &state.state.input_id != input_id || state.state.idempotency_key.as_ref() != Some(key) {
            return Err(uncertain(
                input_id.to_string(),
                format!(
                    "index owner differs from source identity/key (decoded input {}, decoded key \
                     {:?})",
                    state.state.input_id, state.state.idempotency_key
                ),
            ));
        }
        crate::meerkat_machine::authorize_stored_input_state_seed(
            &state.state.input_id,
            &state.seed,
        )
        .map_err(|error| {
            uncertain(
                input_id.to_string(),
                format!("indexed source input row has a non-authoritative machine seed: {error}"),
            )
        })?;
        let exact_row_digest = memory_input_row_version_digest(&state).map_err(|error| {
            uncertain(
                input_id.to_string(),
                format!("indexed source input row could not be encoded exactly: {error}"),
            )
        })?;
        ExactInputStateObservation::from_exact_stored_row(state, exact_row_digest)
            .map(Some)
            .map_err(|error| {
                uncertain(
                    input_id.to_string(),
                    format!("indexed source row could not produce an exact observation: {error}"),
                )
            })
    }

    async fn load_input_states_by_ids(
        &self,
        runtime_id: &LogicalRuntimeId,
        input_ids: &[InputId],
    ) -> Result<Vec<Option<StoredInputState>>, RuntimeStoreError> {
        validate_input_state_batch_read_ids(input_ids)?;
        let inner = self.inner.lock().await;
        let states = inner.input_states.get(&runtime_id.0);
        Ok(input_ids
            .iter()
            .map(|input_id| states.and_then(|rows| rows.get(input_id).cloned()))
            .collect())
    }

    async fn load_pending_terminal_owner_ids_page(
        &self,
        runtime_id: &LogicalRuntimeId,
        after: Option<&InputId>,
        limit: usize,
    ) -> Result<Vec<InputId>, RuntimeStoreError> {
        super::validate_pending_terminal_owner_page(after, limit, &[])?;
        let inner = self.inner.lock().await;
        let Some(owners) = inner.pending_terminal_owners.get(&runtime_id.0) else {
            return Ok(Vec::new());
        };
        let lower = after
            .map(|input_id| std::ops::Bound::Excluded(input_id.0))
            .unwrap_or(std::ops::Bound::Unbounded);
        let owner_input_ids = owners
            .range((lower, std::ops::Bound::Unbounded))
            .take(limit)
            .copied()
            .map(InputId::from_uuid)
            .collect::<Vec<_>>();
        super::validate_pending_terminal_owner_page(after, limit, &owner_input_ids)?;
        Ok(owner_input_ids)
    }

    async fn observe_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<MachineLifecycleObservation, RuntimeStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if self
            .machine_lifecycle_observe_errors_remaining
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                remaining.checked_sub(1)
            })
            .is_ok()
        {
            return Err(RuntimeStoreError::ReadFailed(
                "synthetic machine lifecycle transport failure".to_string(),
            ));
        }
        let inner = self.inner.lock().await;
        Ok(inner
            .runtime_lifecycle
            .get(&runtime_id.0)
            .map_or(MachineLifecycleObservation::Missing, |bytes| {
                classify_machine_lifecycle_record(bytes)
            }))
    }

    async fn compare_and_swap_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: MachineLifecycleExpectedVersion,
        replacement: MachineLifecycleCommit,
    ) -> Result<MachineLifecycleCasOutcome, RuntimeStoreError> {
        let replacement = prepare_machine_lifecycle_replacement(replacement)?;
        let mut inner = self.inner.lock().await;
        let current_raw = inner.runtime_lifecycle.get(&runtime_id.0).cloned();
        let current = current_raw.as_deref().map_or(
            MachineLifecycleObservation::Missing,
            classify_machine_lifecycle_record,
        );
        #[cfg(test)]
        if self
            .machine_lifecycle_cas_conflicts_remaining
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                remaining.checked_sub(1)
            })
            .is_ok()
        {
            return Ok(MachineLifecycleCasOutcome::Conflict { current });
        }
        let matches = match (&expected, &current) {
            (MachineLifecycleExpectedVersion::Missing, MachineLifecycleObservation::Missing) => {
                true
            }
            (MachineLifecycleExpectedVersion::Version(expected), current) => {
                current.version().is_some_and(|actual| actual == expected)
            }
            _ => false,
        };
        if !matches {
            return Ok(MachineLifecycleCasOutcome::Conflict { current });
        }
        let replacement = replacement.preserve_observed_custody(&current)?;
        validate_machine_lifecycle_replacement(
            &current,
            current_raw.as_deref(),
            &replacement.snapshot,
        )?;
        let runtime_state = replacement.snapshot.runtime_state();
        inner
            .runtime_lifecycle
            .insert(runtime_id.0.clone(), replacement.bytes);
        sync_runtime_session_catalog_lifecycle(&mut inner, &runtime_id.0, runtime_state);
        Ok(MachineLifecycleCasOutcome::Applied {
            version: replacement.version,
        })
    }

    async fn compare_and_swap_machine_lifecycle_with_fence(
        &self,
        runtime_id: &LogicalRuntimeId,
        expected: MachineLifecycleExpectedVersion,
        replacement: MachineLifecycleCommit,
        write_fence: Arc<dyn RuntimeStoreWriteFence>,
    ) -> Result<FencedMachineLifecycleCasOutcome, RuntimeStoreError> {
        #[cfg(test)]
        self.machine_lifecycle_fenced_cas_calls
            .fetch_add(1, Ordering::AcqRel);
        // A fence that answers Backoff is tried again with the store lock
        // released between attempts; each attempt re-reads the row.
        let mut retry = super::FenceBackoffRetry::for_fence(Some(write_fence.as_ref()));
        loop {
            let replacement = prepare_machine_lifecycle_replacement(replacement.clone())?;
            let (fence_outcome, already_exact, record, version) = {
                let mut inner = self.inner.lock().await;
                let current_raw = inner.runtime_lifecycle.get(&runtime_id.0).cloned();
                let current = current_raw.as_deref().map_or(
                    MachineLifecycleObservation::Missing,
                    classify_machine_lifecycle_record,
                );
                let matches = match (&expected, &current) {
                    (
                        MachineLifecycleExpectedVersion::Missing,
                        MachineLifecycleObservation::Missing,
                    ) => true,
                    (MachineLifecycleExpectedVersion::Version(expected), current) => {
                        current.version().is_some_and(|actual| actual == expected)
                    }
                    _ => false,
                };
                if !matches {
                    return Ok(FencedMachineLifecycleCasOutcome::Conflict { current });
                }
                let replacement = replacement.preserve_observed_custody(&current)?;
                validate_machine_lifecycle_replacement(
                    &current,
                    current_raw.as_deref(),
                    &replacement.snapshot,
                )?;
                let already_exact = current_raw.as_deref() == Some(replacement.bytes.as_slice());
                let record = decoded_prepared_machine_lifecycle_replacement(&replacement)?;
                let version = replacement.version.clone();
                let runtime_state = replacement.snapshot.runtime_state();
                let fence_outcome =
                    execute_runtime_store_write_fence(write_fence.as_ref(), || {
                        if !already_exact {
                            inner
                                .runtime_lifecycle
                                .insert(runtime_id.0.clone(), replacement.bytes.clone());
                        }
                        sync_runtime_session_catalog_lifecycle(
                            &mut inner,
                            &runtime_id.0,
                            runtime_state,
                        );
                        Ok(())
                    })?;
                (fence_outcome, already_exact, record, version)
            };
            match fence_outcome {
                RuntimeStoreWriteFenceOutcome::Applied if already_exact => {
                    return Ok(FencedMachineLifecycleCasOutcome::AlreadyExact { record, version });
                }
                RuntimeStoreWriteFenceOutcome::Applied => {
                    return Ok(FencedMachineLifecycleCasOutcome::Applied { record, version });
                }
                RuntimeStoreWriteFenceOutcome::Conflict { reason } => {
                    return Ok(FencedMachineLifecycleCasOutcome::FenceConflict { reason });
                }
                RuntimeStoreWriteFenceOutcome::Backoff { reason } => {
                    if !retry.pause().await {
                        return Ok(FencedMachineLifecycleCasOutcome::FenceBackoff { reason });
                    }
                }
            }
        }
    }

    async fn load_machine_lifecycle_record(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        #[cfg(test)]
        self.machine_lifecycle_load_calls
            .fetch_add(1, Ordering::AcqRel);
        #[cfg(test)]
        if self
            .machine_lifecycle_load_panics_remaining
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |remaining| {
                remaining.checked_sub(1)
            })
            .is_ok()
        {
            panic!("synthetic machine lifecycle load panic");
        }
        #[cfg(test)]
        let before_block = self
            .machine_lifecycle_load_before
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        #[cfg(test)]
        if let Some((entered, release)) = before_block {
            // Register before signalling: a test may release with notify_waiters().
            let released = release.notified();
            entered.notify_one();
            released.await;
        }
        let inner = self.inner.lock().await;
        Ok(inner.runtime_lifecycle.get(&runtime_id.0).cloned())
    }

    async fn commit_machine_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        commit: MachineLifecycleCommit,
        input_states: &[InputStatePersistenceRecord],
    ) -> Result<(), RuntimeStoreError> {
        #[cfg(test)]
        {
            let held = self
                .machine_lifecycle_commit_hold
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(held) = held {
                held.reached.add_permits(1);
                if let Ok(permit) = held.release.acquire().await {
                    permit.forget();
                }
            }
            let fails_now = {
                let mut fail_after = self
                    .machine_lifecycle_commit_fail_after
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match *fail_after {
                    Some(0) => {
                        *fail_after = None;
                        true
                    }
                    Some(landing) => {
                        *fail_after = Some(landing - 1);
                        false
                    }
                    None => false,
                }
            };
            if fails_now {
                return Err(RuntimeStoreError::WriteFailed(
                    "synthetic machine lifecycle commit failure".to_string(),
                ));
            }
        }
        #[cfg(any(test, feature = "test-support"))]
        if self
            .machine_lifecycle_commit_errors_remaining
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                remaining.checked_sub(1)
            })
            .is_ok()
        {
            return Err(RuntimeStoreError::WriteFailed(
                "synthetic machine lifecycle commit failure".to_string(),
            ));
        }
        let runtime_state = commit.runtime_state();
        let record = commit.store_record().encode()?;
        let rid = runtime_id.0.clone();
        {
            let mut inner = self.inner.lock().await;
            let prepared_input_mutations = prepare_memory_input_state_mutations(
                &inner,
                &rid,
                input_states
                    .iter()
                    .map(|record| MemoryInputStateMutation::Upsert(record.clone_stored()))
                    .collect(),
            )?;

            // Single lock acquisition - atomic for in-memory
            inner.runtime_lifecycle.insert(rid.clone(), record);
            sync_runtime_session_catalog_lifecycle(&mut inner, &rid, runtime_state);
            apply_prepared_memory_input_state_mutations(&mut inner, &rid, prepared_input_mutations);
        }

        #[cfg(test)]
        {
            let after_commit_block = self
                .machine_lifecycle_commit_after_commit
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((entered, release)) = after_commit_block {
                // Register before signalling: a test may release with notify_waiters().
                let released = release.notified();
                entered.notify_one();
                released.await;
            }
        }

        #[cfg(test)]
        if self
            .machine_lifecycle_commit_ack_losses_remaining
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| {
                remaining.checked_sub(1)
            })
            .is_ok()
        {
            return Err(RuntimeStoreError::WriteFailed(
                "synthetic machine lifecycle commit acknowledgement loss".to_string(),
            ));
        }

        Ok(())
    }

    async fn commit_unregister_finalization(
        &self,
        runtime_id: &LogicalRuntimeId,
        finalization: crate::store::UnregisterFinalizationCommit,
    ) -> Result<(), RuntimeStoreError> {
        #[cfg(test)]
        if self
            .unregister_finalization_outcome_unknown
            .swap(false, Ordering::AcqRel)
        {
            return Err(RuntimeStoreError::UnregisterFinalizationOutcomeUnknown(
                "injected unknown unregister finalization outcome".to_string(),
            ));
        }
        let (snapshot, input_states, retired_ops_epoch) = finalization.into_parts();
        let runtime_state = snapshot.runtime_state();
        let lifecycle_record = MachineLifecycleStoreRecord::from_snapshot(&snapshot).encode()?;
        let mut inner = self.inner.lock().await;
        let rid = runtime_id.0.clone();
        let prepared_input_mutations = prepare_memory_input_state_mutations(
            &inner,
            &rid,
            input_states
                .into_iter()
                .map(|record| MemoryInputStateMutation::Upsert(record.clone_stored()))
                .collect(),
        )?;

        // One lock acquisition is the in-memory transaction boundary. The
        // finalization token prepared every owned value before this method, so
        // no fallible request preparation remains after the first mutation.
        inner
            .runtime_lifecycle
            .insert(rid.clone(), lifecycle_record);
        sync_runtime_session_catalog_lifecycle(&mut inner, &rid, runtime_state);
        apply_prepared_memory_input_state_mutations(&mut inner, &rid, prepared_input_mutations);
        // Lock order: `inner` (held above), then the ops lifecycle state. The
        // ops lock never waits on `inner`, so the persistence worker, which
        // takes only the ops lock, can always finish (#1654). Taking it while
        // `inner` is still held keeps this finalization one transaction.
        let mut ops = self
            .ops_lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if ops
            .snapshots
            .get(&rid)
            .is_some_and(|snapshot| snapshot.epoch_id == retired_ops_epoch)
        {
            ops.snapshots.remove(&rid);
        }
        ops.retired_epochs.insert((rid, retired_ops_epoch));
        Ok(())
    }

    async fn persist_ops_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
        snapshot: &PersistedOpsSnapshot,
    ) -> Result<(), RuntimeStoreError> {
        #[cfg(test)]
        {
            let gate = self
                .ops_lifecycle_persist_before
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some((entered, release)) = gate {
                // Register before signalling: a test may release with notify_waiters().
                let released = release.notified();
                entered.notify_one();
                released.await;
            }
        }
        let mut ops = self
            .ops_lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if ops
            .retired_epochs
            .contains(&(runtime_id.0.clone(), snapshot.epoch_id.clone()))
        {
            return Err(RuntimeStoreError::OpsLifecycleEpochRetired {
                runtime_id: runtime_id.0.clone(),
                epoch_id: snapshot.epoch_id.clone(),
            });
        }
        ops.snapshots.insert(runtime_id.0.clone(), snapshot.clone());
        Ok(())
    }

    async fn initialize_ops_lifecycle_if_absent(
        &self,
        runtime_id: &LogicalRuntimeId,
        candidate: &PersistedOpsSnapshot,
    ) -> Result<PersistedOpsSnapshot, RuntimeStoreError> {
        let mut ops = self
            .ops_lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = runtime_id.0.clone();
        if ops
            .retired_epochs
            .contains(&(key.clone(), candidate.epoch_id.clone()))
        {
            return Err(RuntimeStoreError::OpsLifecycleEpochRetired {
                runtime_id: key,
                epoch_id: candidate.epoch_id.clone(),
            });
        }
        let canonical = ops
            .snapshots
            .entry(key)
            .or_insert_with(|| candidate.clone())
            .clone();
        if ops
            .retired_epochs
            .contains(&(runtime_id.0.clone(), canonical.epoch_id.clone()))
        {
            return Err(RuntimeStoreError::OpsLifecycleEpochRetired {
                runtime_id: runtime_id.0.clone(),
                epoch_id: canonical.epoch_id,
            });
        }
        Ok(canonical)
    }

    async fn load_ops_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<PersistedOpsSnapshot>, RuntimeStoreError> {
        let ops = self
            .ops_lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(ops.snapshots.get(&runtime_id.0).cloned())
    }

    async fn delete_ops_lifecycle(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        self.ops_lifecycle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .snapshots
            .remove(&runtime_id.0);
        Ok(())
    }

    async fn admit_direct_member_incarnation_high_water(
        &self,
        member_session_id: &str,
        candidate: &meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation,
    ) -> Result<
        meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation,
        RuntimeStoreError,
    > {
        super::validate_direct_member_high_water_candidate(member_session_id, candidate)?;
        #[cfg(any(test, feature = "test-support"))]
        let test_block = self
            .direct_member_high_water_before
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        #[cfg(any(test, feature = "test-support"))]
        if let Some((entered, release)) = test_block {
            // Register before signalling: a test may release with notify_waiters().
            let released = release.notified();
            entered.notify_one();
            released.await;
        }
        let mut inner = self.inner.lock().await;
        let current = inner
            .direct_member_incarnation_high_waters
            .get(member_session_id)
            .cloned();
        match current {
            Some(current) if !super::direct_member_high_water_accepts(&current, candidate) => {
                Ok(current)
            }
            Some(current) if current == *candidate => Ok(current),
            _ => {
                inner
                    .direct_member_incarnation_high_waters
                    .insert(member_session_id.to_string(), candidate.clone());
                Ok(candidate.clone())
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use crate::RuntimeState;
    use crate::store::MachineLifecycleBindingFacts;
    use meerkat_core::lifecycle::run_primitive::RunApplyBoundary;

    #[test]
    fn catalog_startup_probe_matches_the_first_filtered_entry() {
        use crate::store::RuntimeSessionCatalogEntry;
        use meerkat_core::SessionFilter;

        let entry = |id: &str, created: u64, updated: u64, state: &str| {
            serde_json::from_value::<RuntimeSessionCatalogEntry>(serde_json::json!({
                "session_id": id,
                "persistence_profile": "whole_blob_v1",
                "created_at": {"secs_since_epoch": created, "nanos_since_epoch": 0},
                "updated_at": {"secs_since_epoch": updated, "nanos_since_epoch": 0},
                "message_count": 3, "total_tokens": 5,
                "labels": {"id": id}, "lifecycle_terminal": null, "runtime_state": state
            }))
            .unwrap()
        };
        let tied = entry("f0000000-0000-4000-8000-000000000000", 3, 4, "idle");
        let first = entry("90000000-0000-4000-8000-000000000000", 2, 4, "retired");
        let older = entry("10000000-0000-4000-8000-000000000000", 1, 3, "idle");
        let rows = [&tied, &older, &first];
        let page = |created_after, updated_after, offset| {
            select_catalog_page(
                rows.into_iter(),
                SessionFilter {
                    created_after,
                    updated_after,
                    offset,
                    limit: Some(1),
                },
            )
        };
        assert_eq!(
            page(None, Some(first.updated_at()), None),
            std::slice::from_ref(&first)
        );
        assert_eq!(
            page(Some(tied.created_at()), None, Some(0)),
            std::slice::from_ref(&tied)
        );
        assert_eq!(page(None, None, Some(1)), std::slice::from_ref(&tied));
        assert!(page(Some(first.updated_at()), None, None).is_empty());
        assert!(page(None, None, Some(usize::MAX)).is_empty());
    }

    #[tokio::test]
    async fn pending_page_keeps_its_boundary_across_an_append_and_rejects_orphans() {
        use crate::{
            RuntimeDeliveryError, RuntimeDeliveryId, RuntimeDeliveryInbox, RuntimeDeliveryKind,
            RuntimeDeliverySubmission,
        };
        use futures::poll;
        use std::pin::pin;

        let store = Arc::new(InMemoryRuntimeStore::new());
        let inbox = RuntimeDeliveryInbox::new(store.clone());
        let address = LogicalRuntimeId::new("rt:session:pages");
        for (index, id) in ["first", "second"].into_iter().enumerate() {
            // Read the authority and stop before fetching the rows. Only
            // polling this future again can resume it.
            let mut page = pin!(inbox.list_pending(&address, usize::MAX));
            store.inner.allow_steps_for_test(1);
            assert!(poll!(page.as_mut()).is_pending());
            store.inner.allow_every_step_for_test();

            let row = RuntimeDeliverySubmission::new(
                RuntimeDeliveryId::new(id).expect("id"),
                RuntimeDeliveryKind::JobTerminal,
                id,
                1,
                "work",
                b"done".to_vec(),
            )
            .expect("row");
            inbox.submit(&address, row).await.expect("append");

            let observed = page.await.expect("consistent pending page");
            let next = inbox
                .list_pending(&address, usize::MAX)
                .await
                .expect("next page");
            assert_eq!(next.len(), index + 1);
            assert_eq!(observed, next[..index]);
        }

        // Limiting the rows query to the first observed count would hide
        // an orphan forever. Leave both rows but remove their authority.
        store
            .inner
            .lock()
            .await
            .runtime_delivery_authority
            .remove(&address.0);
        assert!(matches!(
            inbox.list_pending(&address, usize::MAX).await,
            Err(RuntimeDeliveryError::Corrupt(_))
        ));
    }

    #[tokio::test]
    async fn same_id_claim_after_a_key_miss_returns_the_concurrent_winners_binding() {
        use crate::{
            ContinuationKeyClaim, KeyedSubmitOutcome, RuntimeDeliveryId, RuntimeDeliveryInbox,
            RuntimeDeliveryKind, RuntimeDeliverySubmission,
        };
        use futures::{FutureExt as _, poll};
        use std::pin::pin;

        let store = Arc::new(InMemoryRuntimeStore::new());
        let inbox = RuntimeDeliveryInbox::new(store.clone());
        let address = LogicalRuntimeId::new("rt:session:member");
        let row = RuntimeDeliverySubmission::new(
            RuntimeDeliveryId::new("continuation:work").expect("id"),
            RuntimeDeliveryKind::Continuation,
            "host",
            1,
            "work",
            b"payload".to_vec(),
        )
        .expect("row");
        let submit = |committed_at_ms| {
            inbox.submit_with_key_claim(
                &address,
                row.clone(),
                ContinuationKeyClaim {
                    owner: "member".into(),
                    key: "work".into(),
                    submission_digest: "digest".into(),
                    committed_at_ms,
                },
            )
        };
        let mut first = pin!(submit(10));
        let mut second = pin!(submit(20));

        // The two claims take the image a step at a time, each store call
        // one step. Neither future runs unless polled here.
        store.inner.allow_steps_for_test(0);
        assert!(poll!(first.as_mut()).is_pending());
        // First misses the key and reads empty authority.
        store.inner.allow_steps_for_test(2);
        assert!(poll!(first.as_mut()).is_pending());
        // Second misses the key.
        store.inner.allow_steps_for_test(1);
        assert!(poll!(second.as_mut()).is_pending());

        // First commits both facts. Second now reads authority containing
        // that same ID.
        store.inner.allow_steps_for_test(1);
        let KeyedSubmitOutcome::Committed { binding, .. } = first
            .now_or_never()
            .expect("the first claim can commit")
            .expect("first claim")
        else {
            panic!("the first claim must bind the key");
        };
        store.inner.allow_every_step_for_test();
        let replay = second
            .now_or_never()
            .expect("no writer is holding the store")
            .expect("the concurrent binding is not corruption");
        assert_eq!(replay, KeyedSubmitOutcome::AlreadyBound(binding));
        assert_eq!(
            inbox
                .list_pending(&address, 2)
                .await
                .expect("pending")
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn direct_member_high_water_rejects_delayed_predecessor() {
        let store = InMemoryRuntimeStore::new();
        let predecessor =
            meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation {
                mob_id: "mob-high-water".to_string(),
                agent_identity: "worker-high-water".to_string(),
                generation: 1,
                fence_token: 1,
            };
        let successor = meerkat_contracts::wire::supervisor_bridge::BridgeDirectMemberIncarnation {
            generation: 2,
            fence_token: 2,
            ..predecessor.clone()
        };
        assert_eq!(
            store
                .admit_direct_member_incarnation_high_water("session-high-water", &predecessor)
                .await
                .unwrap(),
            predecessor
        );
        assert_eq!(
            store
                .admit_direct_member_incarnation_high_water("session-high-water", &successor)
                .await
                .unwrap(),
            successor
        );
        assert_eq!(
            store
                .admit_direct_member_incarnation_high_water("session-high-water", &predecessor)
                .await
                .unwrap(),
            successor,
            "delayed predecessor must observe, not replace, durable successor authority"
        );
    }

    #[tokio::test]
    async fn pending_terminal_owner_index_satisfies_store_contract() {
        crate::store::assert_pending_terminal_owner_index_contract(&InMemoryRuntimeStore::new())
            .await;
    }

    #[tokio::test]
    async fn boot_obligation_scan_memory_store_lists_exactly_the_runtimes_with_recovery_work() {
        use crate::store::recovery_obligation::scan_contract;
        let store = InMemoryRuntimeStore::new();
        let fixture = scan_contract::seed(&store).await;
        scan_contract::assert_lists_exactly(&store, &fixture).await;
    }

    /// The per-runtime read answers each runtime as the scan lists it.
    /// RED before: no per-runtime read.
    #[tokio::test]
    async fn boot_obligation_scan_memory_store_answers_each_runtime_as_the_scan() {
        use crate::store::recovery_obligation::scan_contract;
        let store = InMemoryRuntimeStore::new();
        let fixture = scan_contract::seed(&store).await;
        scan_contract::assert_answers_each_runtime(&store, &fixture).await;
    }

    fn make_receipt(run_id: RunId, seq: u64) -> RunBoundaryReceipt {
        RunBoundaryReceipt {
            run_id,
            boundary: RunApplyBoundary::RunStart,
            contributing_input_ids: vec![],
            conversation_digest: None,
            message_count: 0,
            sequence: seq,
            owner_contributions: Vec::new(),
        }
    }

    fn lifecycle_commit(
        runtime_id: &LogicalRuntimeId,
        state: RuntimeState,
        fence_token: u64,
        runtime_generation: u64,
    ) -> MachineLifecycleCommit {
        MachineLifecycleCommit::new_with_binding(
            state,
            MachineLifecycleBindingFacts::new(
                Some(runtime_id.0.clone()),
                Some(fence_token),
                Some(runtime_generation),
                Some(format!("epoch-{runtime_generation}")),
            ),
            crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
        )
    }

    #[tokio::test]
    async fn controller_admin_custody_retains_memory_writer_and_exact_claim() {
        let store = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("memory-controller-admin");
        store
            .commit_machine_lifecycle(
                &runtime_id,
                lifecycle_commit(&runtime_id, RuntimeState::Idle, 1, 1),
                &[],
            )
            .await
            .unwrap();
        let shared = store.execution_custody.try_acquire_shared().unwrap();
        assert!(store.try_controller_mutation_custody(&shared).is_err());
        drop(shared);
        let foreign = InMemoryRuntimeStore::new();
        let foreign_claim = foreign.execution_custody.try_acquire_governed().unwrap();
        assert!(
            store
                .try_controller_mutation_custody(&foreign_claim)
                .is_err()
        );
        let claim = store.execution_custody.try_acquire_governed().unwrap();
        let held = store.inner.lock().await;
        assert!(store.try_controller_mutation_custody(&claim).is_err());
        drop(held);
        let clone = store.clone();
        let guard = clone.try_controller_mutation_custody(&claim).unwrap();
        assert!(store.inner.in_custody(), "actual writer remains held");
        let mut visited = 0;
        assert!(!guard.visit_runtimes(&mut |owner| {
            assert_eq!(owner.runtime_id(), &runtime_id);
            assert!(matches!(owner.lifecycle(), MachineLifecycleObservation::Decoded { record, .. }
                if record.runtime_state() == Some(RuntimeState::Idle)));
            assert!(owner.input_states().is_empty());
            visited += 1;
            false
        }).unwrap());
        assert_eq!(visited, 1);
        drop(guard);
        assert!(!store.inner.in_custody());
    }

    #[tokio::test]
    async fn controller_admin_memory_inventory_admits_a_session_runtime_bound_to_its_mob_runtime() {
        let store = InMemoryRuntimeStore::new();
        // A mob member runs on its session's runtime, whose lifecycle binding
        // names the mob runtime it serves: a different id by design.
        let session_runtime = LogicalRuntimeId::for_session(&meerkat_core::SessionId::new());
        let bound = MachineLifecycleCommit::new_with_binding(
            RuntimeState::Idle,
            MachineLifecycleBindingFacts::new(
                Some("mob-member-runtime:1".to_string()),
                Some(1),
                Some(1),
                Some("epoch-1".to_string()),
            ),
            crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
        );
        store
            .commit_machine_lifecycle(&session_runtime, bound, &[])
            .await
            .unwrap();
        let claim = store.execution_custody.try_acquire_governed().unwrap();
        let guard = store.try_controller_mutation_custody(&claim).unwrap();
        let mut visited = 0;
        assert!(
            !guard
                .visit_runtimes(&mut |owner| {
                    assert_eq!(owner.runtime_id(), &session_runtime);
                    assert!(matches!(
                        owner.lifecycle(),
                        MachineLifecycleObservation::Decoded { record, .. }
                            if record.binding().agent_runtime_id() == Some("mob-member-runtime:1")
                    ));
                    visited += 1;
                    false
                })
                .expect("a session runtime bound to its mob runtime is not misbound")
        );
        assert_eq!(visited, 1);
        drop(guard);

        // Any other runtime must still name itself.
        let placed_runtime = LogicalRuntimeId::new("placed-member-runtime:1");
        store
            .commit_machine_lifecycle(
                &placed_runtime,
                MachineLifecycleCommit::new_with_binding(
                    RuntimeState::Idle,
                    MachineLifecycleBindingFacts::new(
                        Some("placed-member-runtime:2".to_string()),
                        Some(1),
                        Some(1),
                        Some("epoch-1".to_string()),
                    ),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                &[],
            )
            .await
            .unwrap();
        let guard = store.try_controller_mutation_custody(&claim).unwrap();
        assert!(
            guard.visit_runtimes(&mut |_| false).is_err(),
            "a non-session runtime bound to another runtime stays misbound"
        );
    }

    #[tokio::test]
    async fn controller_admin_memory_inventory_keeps_terminal_current_run_originals() {
        let store = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("memory-controller-originals");
        let run = RunId::new();
        let mut original = StoredInputState::new_accepted(InputId::new());
        original.seed.phase = crate::input_state::InputLifecycleState::Consumed;
        original.seed.last_run_id = Some(run.clone());
        original.seed.terminal_outcome = Some(crate::input_state::InputTerminalOutcome::Consumed);
        let pending = StoredInputState::new_accepted(InputId::new());
        let mut history = StoredInputState::new_accepted(InputId::new());
        history.seed.phase = crate::input_state::InputLifecycleState::Consumed;
        history.seed.last_run_id = Some(RunId::new());
        history.seed.terminal_outcome = Some(crate::input_state::InputTerminalOutcome::Consumed);
        store
            .commit_machine_lifecycle(
                &runtime_id,
                MachineLifecycleCommit::new_with_binding_run_and_unregister_progress(
                    RuntimeState::Running,
                    MachineLifecycleBindingFacts::new(
                        Some(runtime_id.0.clone()),
                        Some(1),
                        Some(1),
                        Some("epoch-1".into()),
                    ),
                    super::super::MachineLifecycleRunFacts::new(
                        Some(run),
                        Some(super::super::MachineLifecyclePreRunPhase::Idle),
                    ),
                    super::super::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                    None,
                ),
                &[
                    persistable(original.clone()),
                    persistable(pending.clone()),
                    persistable(history),
                ],
            )
            .await
            .unwrap();
        let before = store.inner.lock().await.runtime_lifecycle[&runtime_id.0].clone();
        let claim = store.execution_custody.try_acquire_governed().unwrap();
        let guard = store.try_controller_mutation_custody(&claim).unwrap();
        let mut visited = 0;
        assert!(
            !guard
                .visit_runtimes(&mut |owner| {
                    assert_eq!(
                        owner
                            .input_states()
                            .iter()
                            .map(|row| (row.state.input_id.clone(), row.seed.clone()))
                            .collect::<Vec<_>>(),
                        vec![
                            (original.state.input_id.clone(), original.seed.clone()),
                            (pending.state.input_id.clone(), pending.seed.clone())
                        ]
                    );
                    visited += 1;
                    false
                })
                .unwrap()
        );
        assert_eq!(visited, 1);
        drop(guard);
        let after = store.inner.lock().await;
        assert_eq!(after.runtime_lifecycle[&runtime_id.0], before);
        assert_eq!(after.input_states[&runtime_id.0].len(), 3);
    }

    #[tokio::test]
    async fn controller_admin_memory_inventory_exposes_orphans_and_refuses_corruption() {
        let store = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("memory-controller-orphan");
        let input = StoredInputState::new_accepted(InputId::new());
        store
            .persist_input_state(&runtime_id, &persistable(input.clone()))
            .await
            .unwrap();
        let claim = store.execution_custody.try_acquire_governed().unwrap();
        let guard = store.try_controller_mutation_custody(&claim).unwrap();
        assert!(
            guard
                .visit_runtimes(&mut |owner| {
                    assert_eq!(owner.runtime_id(), &runtime_id);
                    assert_eq!(owner.lifecycle(), &MachineLifecycleObservation::Missing);
                    assert_eq!(owner.input_states().len(), 1);
                    assert_eq!(owner.input_states()[0].state.input_id, input.state.input_id);
                    assert_eq!(owner.input_states()[0].seed, input.seed);
                    true
                })
                .unwrap(),
            "an orphan is observed, not treated as empty custody"
        );
        drop(guard);
        store
            .inner
            .lock()
            .await
            .runtime_lifecycle
            .insert(runtime_id.0.clone(), b"broken-lifecycle".to_vec());
        let guard = store.try_controller_mutation_custody(&claim).unwrap();
        assert!(guard.visit_runtimes(&mut |_| false).is_err());
        drop(guard);
        assert_eq!(
            store.inner.lock().await.runtime_lifecycle[&runtime_id.0],
            b"broken-lifecycle"
        );

        store
            .inner
            .lock()
            .await
            .runtime_lifecycle
            .remove(&runtime_id.0);
        // Simulate a torn physical key while retaining otherwise valid typed bytes.
        let wrong_id = InputId::new();
        store
            .inner
            .lock()
            .await
            .input_states
            .get_mut(&runtime_id.0)
            .unwrap()
            .insert(wrong_id, input);
        let guard = store.try_controller_mutation_custody(&claim).unwrap();
        assert!(guard.visit_runtimes(&mut |_| false).is_err());
    }

    /// Answers Backoff to its first `backoffs` calls and admits the next, as
    /// an identity fence does while a status commit holds its database's write
    /// lock. Records when each call started and counts the calls that
    /// returned.
    struct BackoffThenAdmit {
        backoffs: usize,
        call_starts: std::sync::Mutex<Vec<std::time::Instant>>,
        returned: tokio::sync::watch::Sender<usize>,
    }

    impl BackoffThenAdmit {
        fn new(backoffs: usize) -> Arc<Self> {
            Arc::new(Self {
                backoffs,
                call_starts: std::sync::Mutex::new(Vec::new()),
                returned: tokio::sync::watch::Sender::new(0),
            })
        }

        /// Runs `read` on a task of its own once `after` calls have returned,
        /// and resolves to when the read finished.
        fn read_after(
            &self,
            after: usize,
            read: impl std::future::Future<Output = ()> + Send + 'static,
        ) -> tokio::task::JoinHandle<std::time::Instant> {
            let mut returned = self.returned.subscribe();
            tokio::spawn(async move {
                returned
                    .wait_for(|returned| *returned >= after)
                    .await
                    .unwrap();
                read.await;
                std::time::Instant::now()
            })
        }

        /// The read finished well before the writer's next attempt: the
        /// writer released the store lock for its pause.
        fn assert_read_ran_in_the_pause(&self, read_at: std::time::Instant) {
            let starts = self.call_starts.lock().unwrap().clone();
            assert_eq!(
                starts.len(),
                self.backoffs + 1,
                "every refused attempt was retried, then admitted"
            );
            let margin = starts[READ_AFTER_BACKOFFS].saturating_duration_since(read_at);
            assert!(
                margin >= std::time::Duration::from_millis(10),
                "the read finished {margin:?} before the next attempt; a writer that keeps \
                 its lock across the pause lets it run only just before that attempt"
            );
        }
    }

    impl RuntimeStoreWriteFence for BackoffThenAdmit {
        fn execute_if_current(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            let call = {
                let mut starts = self.call_starts.lock().unwrap();
                starts.push(std::time::Instant::now());
                starts.len()
            };
            let outcome = if call <= self.backoffs {
                Ok(RuntimeStoreWriteFenceOutcome::Backoff {
                    reason: "identity authority busy".to_string(),
                })
            } else {
                operation().map(|()| RuntimeStoreWriteFenceOutcome::Applied)
            };
            self.returned.send_modify(|returned| *returned += 1);
            outcome
        }
    }

    /// Five Backoffs before the admitted attempt: the writer pauses 5, 10, 20,
    /// 40 and 50 ms between them.
    const BACKOFFS: usize = 5;
    /// A read issued after the fourth Backoff runs in the 40 ms pause.
    const READ_AFTER_BACKOFFS: usize = 4;

    #[tokio::test]
    async fn a_fenced_lifecycle_cas_retries_a_backoff_with_the_store_lock_released() {
        let store = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("fenced-lifecycle-retry");
        let fence = BackoffThenAdmit::new(BACKOFFS);
        let reader = fence.read_after(READ_AFTER_BACKOFFS, {
            let store = store.clone();
            let runtime_id = runtime_id.clone();
            async move {
                store
                    .load_machine_lifecycle_record(&runtime_id)
                    .await
                    .unwrap();
            }
        });
        let outcome = store
            .compare_and_swap_machine_lifecycle_with_fence(
                &runtime_id,
                MachineLifecycleExpectedVersion::Missing,
                lifecycle_commit(&runtime_id, RuntimeState::Idle, 1, 1),
                fence.clone(),
            )
            .await
            .unwrap();
        assert!(
            matches!(outcome, FencedMachineLifecycleCasOutcome::Applied { .. }),
            "{outcome:?}"
        );
        fence.assert_read_ran_in_the_pause(reader.await.unwrap());
        assert!(
            store
                .load_machine_lifecycle_record(&runtime_id)
                .await
                .unwrap()
                .is_some()
        );
    }

    /// Answers Backoff until `busy_for` has passed since its first call, as a
    /// host store identity fence does while a slow host commit holds the
    /// identity scope, and declares `bound` as its Backoff retry bound.
    struct SlowCommitFence {
        busy_until: std::sync::Mutex<Option<tokio::time::Instant>>,
        busy_for: std::time::Duration,
        bound: std::time::Duration,
    }

    impl RuntimeStoreWriteFence for SlowCommitFence {
        fn execute_if_current(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            let now = tokio::time::Instant::now();
            let busy_until = *self
                .busy_until
                .lock()
                .unwrap()
                .get_or_insert(now + self.busy_for);
            if now < busy_until {
                return Ok(RuntimeStoreWriteFenceOutcome::Backoff {
                    reason: "a host store commit is in flight".to_string(),
                });
            }
            operation().map(|()| RuntimeStoreWriteFenceOutcome::Applied)
        }

        fn backoff_retry_bound(&self) -> std::time::Duration {
            self.bound
        }
    }

    // Unrun until the candidate's validation. A fenced write waits out a
    // host commit slower than the default bound when the fence declares a
    // longer one (a host store's declared longest commit), and backs off
    // under the default.
    #[tokio::test(start_paused = true)]
    async fn a_fenced_write_waits_out_a_slow_commit_under_its_declared_bound() {
        for (bound, admitted) in [
            (std::time::Duration::from_secs(10), true),
            (crate::store::FENCE_BACKOFF_RETRY_BOUND, false),
        ] {
            let store = InMemoryRuntimeStore::new();
            let runtime_id = LogicalRuntimeId::new("fenced-slow-commit");
            let fence = Arc::new(SlowCommitFence {
                busy_until: std::sync::Mutex::new(None),
                busy_for: std::time::Duration::from_secs(3),
                bound,
            });
            let outcome = store
                .compare_and_swap_machine_lifecycle_with_fence(
                    &runtime_id,
                    MachineLifecycleExpectedVersion::Missing,
                    lifecycle_commit(&runtime_id, RuntimeState::Idle, 1, 1),
                    fence,
                )
                .await
                .unwrap();
            if admitted {
                assert!(
                    matches!(outcome, FencedMachineLifecycleCasOutcome::Applied { .. }),
                    "{outcome:?}"
                );
            } else {
                assert!(
                    matches!(
                        outcome,
                        FencedMachineLifecycleCasOutcome::FenceBackoff { .. }
                    ),
                    "{outcome:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_fenced_input_state_cas_retries_a_backoff_with_the_store_lock_released() {
        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("fenced-input-cas-retry");
        let expected: Vec<_> = (0..2)
            .map(|_| StoredInputState::new_accepted(InputId::new()))
            .collect();
        let initial: Vec<_> = expected.iter().cloned().map(persistable).collect();
        store
            .persist_input_states_atomically(&rid, &initial)
            .await
            .unwrap();
        let fence = BackoffThenAdmit::new(BACKOFFS);
        let reader = fence.read_after(READ_AFTER_BACKOFFS, {
            let store = store.clone();
            let rid = rid.clone();
            async move {
                store.load_input_states_strict(&rid).await.unwrap();
            }
        });
        let outcome = store
            .compare_and_swap_input_states_atomically_with_fence(
                &rid,
                &expected,
                &replacement_records(&expected, 1),
                fence.clone(),
            )
            .await
            .unwrap();
        assert_eq!(outcome, FencedInputStateBatchCasOutcome::Swapped);
        fence.assert_read_ran_in_the_pause(reader.await.unwrap());
        let rows = store.load_input_states_strict(&rid).await.unwrap();
        assert!(rows.iter().all(|row| row.state.recovery_count == 1));
    }

    #[tokio::test]
    async fn a_fenced_recovery_cas_retries_a_backoff_with_the_store_lock_released() {
        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("fenced-recovery-cas-retry");
        // The one row a recovery deletes: unfinished ephemeral work.
        let mut input = StoredInputState::new_accepted(InputId::new());
        input.state.durability = Some(crate::input::InputDurability::Ephemeral);
        let input_id = input.state.input_id.clone();
        store
            .persist_input_states_atomically(&rid, &[persistable(input)])
            .await
            .unwrap();
        let (revision, digest) = {
            let inner = store.inner.lock().await;
            let revision = RecoveryInputSetRevision::from_store_generation(
                inner
                    .recovery_input_set_revisions
                    .get(&rid.0)
                    .copied()
                    .unwrap_or(0),
            );
            let current = &inner.input_states[&rid.0][&input_id];
            (revision, memory_input_row_version_digest(current).unwrap())
        };
        let mutations = [RecoveryInputStateMutation::delete(input_id.clone(), digest).unwrap()];
        let fence = BackoffThenAdmit::new(BACKOFFS);
        let reader = fence.read_after(READ_AFTER_BACKOFFS, {
            let store = store.clone();
            let rid = rid.clone();
            async move {
                store.load_input_states_strict(&rid).await.unwrap();
            }
        });
        let outcome = store
            .compare_and_swap_recovery_input_states_atomically_with_fence(
                &rid,
                revision,
                &mutations,
                fence.clone(),
            )
            .await
            .unwrap();
        assert_eq!(outcome, FencedInputStateBatchCasOutcome::Swapped);
        fence.assert_read_ran_in_the_pause(reader.await.unwrap());
        assert!(
            store
                .load_input_state(&rid, &input_id)
                .await
                .unwrap()
                .is_none()
        );
    }

    /// The fenced recovery write applies the store's rule for a delete as
    /// the unfenced one does: a durable unfinished row is kept, with the
    /// typed refusal, and the fence is never asked.
    #[tokio::test]
    async fn a_fenced_recovery_delete_of_a_kept_input_row_is_refused() {
        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("fenced-recovery-delete-refused");
        let mut input = StoredInputState::new_accepted(InputId::new());
        input.state.durability = Some(crate::input::InputDurability::Durable);
        let input_id = input.state.input_id.clone();
        store
            .persist_input_states_atomically(&rid, &[persistable(input)])
            .await
            .unwrap();
        let (revision, digest) = {
            let inner = store.inner.lock().await;
            let revision = RecoveryInputSetRevision::from_store_generation(
                inner
                    .recovery_input_set_revisions
                    .get(&rid.0)
                    .copied()
                    .unwrap_or(0),
            );
            let current = &inner.input_states[&rid.0][&input_id];
            (revision, memory_input_row_version_digest(current).unwrap())
        };
        let mutations = [RecoveryInputStateMutation::delete(input_id.clone(), digest).unwrap()];
        let fence = BackoffThenAdmit::new(0);
        let answer = store
            .compare_and_swap_recovery_input_states_atomically_with_fence(
                &rid,
                revision,
                &mutations,
                fence.clone(),
            )
            .await;
        assert!(
            matches!(
                &answer,
                Err(RuntimeStoreError::RecoveryInputDeleteRefused {
                    refusal: crate::store::RecoveryInputDeleteRefusal::NotEphemeral,
                    ..
                })
            ),
            "{answer:?}"
        );
        assert!(
            fence.call_starts.lock().unwrap().is_empty(),
            "a refused delete never reaches the write fence"
        );
        assert!(
            store
                .load_input_state(&rid, &input_id)
                .await
                .unwrap()
                .is_some()
        );
    }

    #[tokio::test]
    async fn a_fenced_session_boundary_retries_a_backoff_with_the_store_lock_released() {
        let store = InMemoryRuntimeStore::new();
        let session = session_with_user("fenced boundary retry");
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        let request = crate::store::PreparedRuntimeSessionCommit::snapshot_only(
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(
                session.clone(),
            ))
            .unwrap(),
        );
        let fence = BackoffThenAdmit::new(BACKOFFS);
        let reader = fence.read_after(READ_AFTER_BACKOFFS, {
            let store = store.clone();
            let runtime_id = runtime_id.clone();
            async move {
                store.load_session_snapshot(&runtime_id).await.unwrap();
            }
        });
        let outcome = RuntimeStore::commit_prepared_session_boundary_with_fence(
            &store,
            &runtime_id,
            request,
            fence.clone(),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                outcome,
                crate::store::FencedPreparedRuntimeSessionCommitOutcome::Applied(_)
            ),
            "{outcome:?}"
        );
        fence.assert_read_ran_in_the_pause(reader.await.unwrap());
        assert!(
            store
                .load_session_snapshot(&runtime_id)
                .await
                .unwrap()
                .is_some()
        );
    }

    struct AppliedWriteFence;

    impl RuntimeStoreWriteFence for AppliedWriteFence {
        fn execute_if_current(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            operation()?;
            Ok(RuntimeStoreWriteFenceOutcome::Applied)
        }
    }

    #[derive(Clone, Copy)]
    enum SessionBoundaryFenceDecision {
        Applied,
        Conflict,
        Backoff,
    }

    struct InMemorySessionBoundaryFence {
        store: InMemoryRuntimeStore,
        decision: SessionBoundaryFenceDecision,
    }

    impl RuntimeStoreWriteFence for InMemorySessionBoundaryFence {
        fn execute_if_current(
            &self,
            operation: Box<dyn FnOnce() -> Result<(), RuntimeStoreError> + '_>,
        ) -> Result<RuntimeStoreWriteFenceOutcome, RuntimeStoreError> {
            assert!(
                self.store.inner.in_step(),
                "session write fence must execute while the target store lock is held"
            );
            match self.decision {
                SessionBoundaryFenceDecision::Applied => {
                    operation()?;
                    Ok(RuntimeStoreWriteFenceOutcome::Applied)
                }
                SessionBoundaryFenceDecision::Conflict => {
                    Ok(RuntimeStoreWriteFenceOutcome::Conflict {
                        reason: "superseded identity generation".to_string(),
                    })
                }
                SessionBoundaryFenceDecision::Backoff => {
                    Ok(RuntimeStoreWriteFenceOutcome::Backoff {
                        reason: "identity authority busy".to_string(),
                    })
                }
            }
        }
    }

    fn persistable(bundle: StoredInputState) -> InputStatePersistenceRecord {
        InputStatePersistenceRecord::from_machine_snapshot(bundle).unwrap()
    }

    fn session_with_user(content: &str) -> meerkat_core::Session {
        let mut session = meerkat_core::Session::new();
        session.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text(content.to_string()),
        ));
        session
    }

    #[tokio::test]
    async fn fenced_session_boundary_is_decided_inside_target_store_lock() {
        let store = InMemoryRuntimeStore::new();
        let session = session_with_user("fenced activation");
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        let request = || {
            crate::store::PreparedRuntimeSessionCommit::snapshot_only(
                meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(
                    session.clone(),
                ))
                .unwrap(),
            )
        };
        let fence = |decision| {
            Arc::new(InMemorySessionBoundaryFence {
                store: store.clone(),
                decision,
            }) as Arc<dyn RuntimeStoreWriteFence>
        };

        let conflict = RuntimeStore::commit_prepared_session_boundary_with_fence(
            &store,
            &runtime_id,
            request(),
            fence(SessionBoundaryFenceDecision::Conflict),
        )
        .await
        .unwrap();
        assert!(matches!(
            conflict,
            crate::store::FencedPreparedRuntimeSessionCommitOutcome::FenceConflict { .. }
        ));
        assert!(
            store
                .load_session_snapshot(&runtime_id)
                .await
                .unwrap()
                .is_none()
        );

        let backoff = RuntimeStore::commit_prepared_session_boundary_with_fence(
            &store,
            &runtime_id,
            request(),
            fence(SessionBoundaryFenceDecision::Backoff),
        )
        .await
        .unwrap();
        assert!(matches!(
            backoff,
            crate::store::FencedPreparedRuntimeSessionCommitOutcome::FenceBackoff { .. }
        ));
        assert!(
            store
                .load_session_snapshot(&runtime_id)
                .await
                .unwrap()
                .is_none()
        );

        let applied = RuntimeStore::commit_prepared_session_boundary_with_fence(
            &store,
            &runtime_id,
            request(),
            fence(SessionBoundaryFenceDecision::Applied),
        )
        .await
        .unwrap();
        assert!(matches!(
            applied,
            crate::store::FencedPreparedRuntimeSessionCommitOutcome::Applied(_)
        ));
        let committed = store
            .load_session_snapshot(&runtime_id)
            .await
            .unwrap()
            .expect("applied fence commits target snapshot");
        let committed: meerkat_core::Session =
            serde_json::from_slice(committed.as_ref().as_slice()).unwrap();
        assert_eq!(committed.messages(), session.messages());
    }

    #[tokio::test]
    async fn session_resume_observation_is_body_free_and_single_lock_owned() {
        let store = InMemoryRuntimeStore::new();
        let session = session_with_user("resume observation");
        let runtime_id = LogicalRuntimeId::for_session(session.id());

        let absent = store
            .load_session_resume_observation(&runtime_id)
            .await
            .unwrap();
        assert_eq!(absent.runtime_id(), &runtime_id);
        assert!(absent.session_authority().is_none());
        assert!(absent.catalog_entry().is_none());
        assert_eq!(absent.lifecycle(), &MachineLifecycleObservation::Missing);

        store
            .commit_session_snapshot(
                &runtime_id,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&session).unwrap().into(),
                },
            )
            .await
            .unwrap();
        store
            .compare_and_swap_machine_lifecycle(
                &runtime_id,
                MachineLifecycleExpectedVersion::Missing,
                lifecycle_commit(&runtime_id, RuntimeState::Idle, 9, 7),
            )
            .await
            .unwrap();

        let observed = store
            .load_session_resume_observation(&runtime_id)
            .await
            .unwrap();
        assert_eq!(observed.session_store_revision(), Some(1));
        assert_eq!(
            observed.catalog_entry().map(|entry| entry.session_id()),
            Some(session.id())
        );
        assert!(observed.lifecycle_row_version().is_some());
        assert_eq!(observed.runtime_generation(), Some(7));
        assert_eq!(observed.runtime_epoch_id(), Some("epoch-7"));
    }

    fn encode_as_released_0810_compaction_fixture(
        session: &meerkat_core::Session,
    ) -> serde_json::Value {
        let history = session
            .validated_transcript_history_state()
            .unwrap()
            .expect("fixture rewrite graph exists");
        assert_eq!(
            history.digest_format(),
            3,
            "fixture source must exercise the current transcript format"
        );
        assert_eq!(history.commit_count(), 1, "fixture has one rewrite");
        let commit = history.last_commit().expect("fixture rewrite commit");
        let (start, end) = commit.selection.bounds();
        let mut released_commit = serde_json::to_value(commit).unwrap();
        released_commit
            .as_object_mut()
            .unwrap()
            .remove("rewrite_generation");
        released_commit["selection"] = serde_json::json!({
            "type": "compaction_message_range",
            "range": { "start": start, "end": end }
        });
        let released_graph = serde_json::json!({
            "head": history.head(),
            "commits": [released_commit],
            "revisions": [
                history.materialize_revision(&commit.parent_revision).unwrap(),
                history.materialize_revision(&commit.revision).unwrap(),
            ],
            "digest_format": 2,
        });
        let mut encoded = serde_json::to_value(session).unwrap();
        encoded["version"] = serde_json::json!(2);
        encoded["metadata"][meerkat_core::SESSION_TRANSCRIPT_HISTORY_STATE_KEY] = released_graph;
        encoded["metadata"]
            .as_object_mut()
            .unwrap()
            .remove(meerkat_core::SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY);
        encoded
    }

    fn compaction_commit_fingerprint(commit: &meerkat_core::TranscriptRewriteCommit) -> String {
        use sha2::{Digest as _, Sha256};

        #[derive(serde::Serialize)]
        struct Fingerprint<'a> {
            selection: &'a meerkat_core::TranscriptRewriteSelection,
            original_span_digest: &'a str,
            replacement_digest: &'a str,
            messages_before: usize,
            messages_after: usize,
            actor: &'a Option<String>,
        }

        let canonical = serde_json::to_vec(&Fingerprint {
            selection: &commit.selection,
            original_span_digest: &commit.original_span_digest,
            replacement_digest: &commit.replacement_digest,
            messages_before: commit.messages_before,
            messages_after: commit.messages_after,
            actor: &commit.actor,
        })
        .unwrap();
        format!("sha256:{:x}", Sha256::digest(canonical))
    }

    /// A session whose document carries one pending compaction projection
    /// intent, and that intent. The host store adapter's rows use it too.
    pub(crate) fn session_with_compaction_intent() -> (
        meerkat_core::Session,
        meerkat_core::CompactionProjectionIntent,
    ) {
        let mut session = session_with_user("verbose context one");
        session.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("verbose context two"),
        ));
        let parent = session.transcript_revision().unwrap();
        session
            .commit_transcript_rewrite(
                meerkat_core::TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                vec![meerkat_core::types::Message::User(
                    meerkat_core::types::UserMessage::compaction_summary("compacted context"),
                )],
                meerkat_core::TranscriptRewriteReason::new("compaction"),
                Some("runtime-store-test".to_string()),
                Some(parent),
            )
            .unwrap();
        let encoded = encode_as_released_0810_compaction_fixture(&session);
        let encoded = serde_json::to_vec(&encoded).unwrap();
        let (mut session, _import_receipt) = meerkat_core::import_released_0810_session(&encoded)
            .unwrap()
            .into_parts();
        let commit = session
            .validated_transcript_history_state()
            .unwrap()
            .unwrap()
            .last_commit()
            .unwrap()
            .clone();
        let commit_fingerprint = compaction_commit_fingerprint(&commit);
        let intent = meerkat_core::CompactionProjectionIntent {
            projection: serde_json::from_value(serde_json::json!({
                "session_id": session.id(),
                "parent_revision": &commit.parent_revision,
                "revision": &commit.revision,
                "commit_fingerprint": commit_fingerprint,
            }))
            .unwrap(),
            summary_tokens: 5,
            messages_before: 2,
            messages_after: 1,
            summary_source: None,
            estimated_history_tokens_after: None,
            instruction_snapshot: None,
        };
        session
            .add_compaction_projection_intent(intent.clone())
            .unwrap();
        (session, intent)
    }

    fn snapshot_with_raw_intents(
        session: &meerkat_core::Session,
        intents: &[meerkat_core::CompactionProjectionIntent],
    ) -> Vec<u8> {
        let mut value = serde_json::to_value(session).unwrap();
        value["metadata"][meerkat_core::memory::SESSION_COMPACTION_PROJECTION_INTENTS_KEY] =
            serde_json::to_value(intents).unwrap();
        serde_json::to_vec(&value).unwrap()
    }

    fn unbacked_intent(
        session_id: &meerkat_core::types::SessionId,
    ) -> meerkat_core::CompactionProjectionIntent {
        meerkat_core::CompactionProjectionIntent {
            projection: serde_json::from_value(serde_json::json!({
                "session_id": session_id,
                "parent_revision": "missing-parent",
                "revision": "missing-revision",
                "commit_fingerprint": "sha256:unbacked-persisted-fixture",
            }))
            .unwrap(),
            summary_tokens: 1,
            messages_before: 2,
            messages_after: 1,
            summary_source: None,
            estimated_history_tokens_after: None,
            instruction_snapshot: None,
        }
    }

    #[tokio::test]
    async fn atomic_apply_commits_rewrite_and_compaction_outbox_as_one_boundary() {
        let store = InMemoryRuntimeStore::new();
        let (session, intent) = session_with_compaction_intent();
        let rid = LogicalRuntimeId::for_session(session.id());
        let snapshot = serde_json::to_vec(&session).unwrap();
        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: snapshot.clone().into(),
                }),
                make_receipt(RunId::new(), 1),
                vec![],
                Some(session.id().clone()),
            )
            .await
            .unwrap();
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(snapshot))
        );
        assert_eq!(
            store
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap(),
            vec![intent.clone()]
        );
        store
            .mark_compaction_projection_finalized(&rid, &intent.projection)
            .await
            .unwrap();
        store
            .mark_compaction_projection_finalized(&rid, &intent.projection)
            .await
            .unwrap();
        assert!(
            store
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap()
                .is_empty()
        );
        let persisted: meerkat_core::Session =
            serde_json::from_slice(&store.load_session_snapshot(&rid).await.unwrap().unwrap())
                .unwrap();
        assert!(
            persisted
                .compaction_projection_intents()
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn finalized_outbox_tombstone_rejects_atomic_and_non_boundary_snapshot_replay() {
        let store = InMemoryRuntimeStore::new();
        let (session, intent) = session_with_compaction_intent();
        let rid = LogicalRuntimeId::for_session(session.id());
        let replay_snapshot = serde_json::to_vec(&session).unwrap();
        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: replay_snapshot.clone().into(),
                }),
                make_receipt(RunId::new(), 1),
                vec![],
                Some(session.id().clone()),
            )
            .await
            .unwrap();
        store
            .mark_compaction_projection_finalized(&rid, &intent.projection)
            .await
            .unwrap();
        let cleaned_snapshot = store.load_session_snapshot(&rid).await.unwrap().unwrap();

        let replay_run_id = RunId::new();
        let error = store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: replay_snapshot.clone().into(),
                }),
                make_receipt(replay_run_id.clone(), 2),
                vec![],
                Some(session.id().clone()),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("finalized compaction intent"));
        assert!(
            store
                .load_boundary_receipt(&rid, &replay_run_id, 2)
                .await
                .unwrap()
                .is_none(),
            "finalized replay rejection must roll back the whole atomic boundary"
        );

        let error = store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: replay_snapshot.clone().into(),
                },
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("finalized compaction intent"));
        let error = store
            .replace_session_snapshot_if_current(&rid, &cleaned_snapshot, replay_snapshot)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("finalized compaction intent"));

        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(cleaned_snapshot)
        );
        assert!(
            store
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap()
                .is_empty(),
            "a finalized tombstone must never be silently revived or left untracked"
        );
    }

    #[tokio::test]
    async fn invalid_compaction_intent_leaves_snapshot_and_outbox_unmodified() {
        let store = InMemoryRuntimeStore::new();
        let (session, mut intent) = session_with_compaction_intent();
        let rid = LogicalRuntimeId::for_session(session.id());
        intent.summary_tokens += 1;
        let conflicting = vec![
            session.compaction_projection_intents().unwrap()[0].clone(),
            intent,
        ];
        let error = store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: snapshot_with_raw_intents(&session, &conflicting).into(),
                }),
                make_receipt(RunId::new(), 2),
                vec![],
                Some(session.id().clone()),
            )
            .await
            .unwrap_err();
        assert!(matches!(error, RuntimeStoreError::WriteFailed(_)));
        assert_eq!(store.load_session_snapshot(&rid).await.unwrap(), None);
        assert!(
            store
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap()
                .is_empty()
        );

        let foreign = session_with_compaction_intent().1;
        for (sequence, invalid) in [foreign, unbacked_intent(session.id())]
            .into_iter()
            .enumerate()
        {
            let error = store
                .atomic_apply(
                    &rid,
                    Some(SerializedSessionSnapshot {
                        session_snapshot: snapshot_with_raw_intents(&session, &[invalid]).into(),
                    }),
                    make_receipt(RunId::new(), 10 + sequence as u64),
                    vec![],
                    Some(session.id().clone()),
                )
                .await
                .unwrap_err();
            assert!(matches!(error, RuntimeStoreError::WriteFailed(_)));
            assert_eq!(store.load_session_snapshot(&rid).await.unwrap(), None);
            assert!(
                store
                    .load_pending_compaction_projections(&rid)
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[tokio::test]
    async fn atomic_apply_commits_compaction_target_state_and_advances_outbox() {
        let store = InMemoryRuntimeStore::new();
        let (incoming, intent) = session_with_compaction_intent();
        let rid = LogicalRuntimeId::for_session(incoming.id());
        let mut current = incoming.clone();
        current
            .complete_compaction_projection_intent(&intent.projection)
            .unwrap();
        current.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("already advanced"),
        ));
        let current_snapshot = serde_json::to_vec(&current).unwrap();
        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: current_snapshot.clone().into(),
                },
            )
            .await
            .unwrap();
        let incoming_snapshot = serde_json::to_vec(&incoming).unwrap();
        let receipt = make_receipt(RunId::new(), 3);
        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: incoming_snapshot.clone().into(),
                }),
                receipt.clone(),
                vec![],
                Some(incoming.id().clone()),
            )
            .await
            .unwrap();
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(incoming_snapshot))
        );
        assert_eq!(
            store
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap()
                .as_slice(),
            &[intent]
        );
        assert_eq!(
            store
                .load_boundary_receipt(&rid, &receipt.run_id, receipt.sequence)
                .await
                .unwrap(),
            Some(receipt)
        );
    }

    #[tokio::test]
    async fn existing_outbox_rejects_changed_intent_without_advancing_snapshot() {
        let store = InMemoryRuntimeStore::new();
        let (session, intent) = session_with_compaction_intent();
        let rid = LogicalRuntimeId::for_session(session.id());
        let original_snapshot = serde_json::to_vec(&session).unwrap();
        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: original_snapshot.clone().into(),
                }),
                make_receipt(RunId::new(), 60),
                vec![],
                Some(session.id().clone()),
            )
            .await
            .unwrap();

        let mut advanced = session.clone();
        advanced.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("later turn"),
        ));
        let mut conflicting = intent.clone();
        conflicting.summary_tokens += 1;
        let error = store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: snapshot_with_raw_intents(&advanced, &[conflicting]).into(),
                }),
                make_receipt(RunId::new(), 61),
                vec![],
                Some(session.id().clone()),
            )
            .await
            .unwrap_err();
        assert!(matches!(error, RuntimeStoreError::WriteFailed(_)));
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(original_snapshot))
        );
        assert_eq!(
            store
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap(),
            vec![intent]
        );
    }

    #[tokio::test]
    async fn non_boundary_snapshot_apis_cannot_bypass_compaction_outbox() {
        let store = InMemoryRuntimeStore::new();
        let (session, _intent) = session_with_compaction_intent();
        let rid = LogicalRuntimeId::for_session(session.id());
        let snapshot = serde_json::to_vec(&session).unwrap();
        assert!(
            store
                .commit_session_snapshot(
                    &rid,
                    SerializedSessionSnapshot {
                        session_snapshot: snapshot.clone().into(),
                    },
                )
                .await
                .is_err()
        );
        assert_eq!(store.load_session_snapshot(&rid).await.unwrap(), None);
        let clean = meerkat_core::Session::with_id(session.id().clone());
        let clean_snapshot = serde_json::to_vec(&clean).unwrap();
        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: clean_snapshot.clone().into(),
                },
            )
            .await
            .unwrap();
        assert!(
            store
                .replace_session_snapshot_if_current(&rid, &clean_snapshot, snapshot)
                .await
                .is_err()
        );
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(clean_snapshot))
        );
        assert!(
            store
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap()
                .is_empty()
        );
    }

    // An import into a store that does not hold the session creates its
    // document, store authority and catalog entry; the same bytes again
    // answer AlreadyCurrent and write nothing.
    #[tokio::test]
    async fn import_creates_a_session_once_and_the_same_bytes_are_already_current() {
        let store = InMemoryRuntimeStore::new();
        let session = session_with_user("imported");
        let rid = LogicalRuntimeId::for_session(session.id());
        let bytes = serde_json::to_vec(&session).unwrap();
        let created = store
            .import_whole_blob_session(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: bytes.clone().into(),
                },
            )
            .await
            .unwrap();
        let authority = match created {
            crate::store::WholeBlobSessionImport::Created(authority) => authority,
            other => panic!("the first import creates the session: {other:?}"),
        };
        assert_eq!(authority.store_revision(), 1);
        let committed = store
            .load_committed_whole_blob_snapshot(&rid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(committed.bytes(), bytes.as_slice());
        assert_eq!(committed.authority(), &authority);
        assert_eq!(
            store
                .load_runtime_session_catalog_entry(&rid)
                .await
                .unwrap()
                .map(|entry| entry.session_id().clone()),
            Some(session.id().clone())
        );
        assert_eq!(
            store
                .import_whole_blob_session(
                    &rid,
                    SerializedSessionSnapshot {
                        session_snapshot: bytes.into(),
                    },
                )
                .await
                .unwrap(),
            crate::store::WholeBlobSessionImport::AlreadyCurrent(authority.clone())
        );
        assert_eq!(
            store.load_whole_blob_store_authority(&rid).await.unwrap(),
            Some(authority),
            "the second import wrote nothing"
        );
    }

    // An import never overwrites: over another committed document (imported
    // or committed by the ordinary path) it refuses with a typed conflict
    // and writes nothing, and a document of another session is refused for
    // the runtime it does not bind.
    #[tokio::test]
    async fn import_refuses_other_bytes_and_writes_nothing() {
        let store = InMemoryRuntimeStore::new();
        let session = session_with_user("first");
        let rid = LogicalRuntimeId::for_session(session.id());
        let first = serde_json::to_vec(&session).unwrap();
        let crate::store::WholeBlobSessionImport::Created(authority) = store
            .import_whole_blob_session(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: first.clone().into(),
                },
            )
            .await
            .unwrap()
        else {
            panic!("the first import creates the session");
        };
        let mut later = session.clone();
        later.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("a later turn"),
        ));
        let refused = store
            .import_whole_blob_session(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&later).unwrap().into(),
                },
            )
            .await;
        assert!(
            matches!(
                refused,
                Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
            ),
            "{refused:?}"
        );
        let committed = store
            .load_committed_whole_blob_snapshot(&rid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(committed.bytes(), first.as_slice());
        assert_eq!(committed.authority(), &authority);

        // A document the ordinary path committed: the same bytes are
        // current, other bytes conflict.
        let ordinary = session_with_user("ordinary");
        let ordinary_rid = LogicalRuntimeId::for_session(ordinary.id());
        let ordinary_bytes = serde_json::to_vec(&ordinary).unwrap();
        store
            .commit_session_snapshot(
                &ordinary_rid,
                SerializedSessionSnapshot {
                    session_snapshot: ordinary_bytes.clone().into(),
                },
            )
            .await
            .unwrap();
        let current = store
            .load_whole_blob_store_authority(&ordinary_rid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .import_whole_blob_session(
                    &ordinary_rid,
                    SerializedSessionSnapshot {
                        session_snapshot: ordinary_bytes.clone().into(),
                    },
                )
                .await
                .unwrap(),
            crate::store::WholeBlobSessionImport::AlreadyCurrent(current.clone())
        );
        let mut changed = ordinary.clone();
        changed.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("changed"),
        ));
        assert!(matches!(
            store
                .import_whole_blob_session(
                    &ordinary_rid,
                    SerializedSessionSnapshot {
                        session_snapshot: serde_json::to_vec(&changed).unwrap().into(),
                    },
                )
                .await,
            Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
        ));
        assert_eq!(
            store
                .load_session_snapshot(&ordinary_rid)
                .await
                .unwrap()
                .as_deref(),
            Some(&ordinary_bytes)
        );

        // A document of another session does not bind this runtime.
        let stranger = LogicalRuntimeId::for_session(session_with_user("stranger").id());
        assert!(matches!(
            store
                .import_whole_blob_session(
                    &stranger,
                    SerializedSessionSnapshot {
                        session_snapshot: first.into(),
                    },
                )
                .await,
            Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
        ));
        assert_eq!(store.load_session_snapshot(&stranger).await.unwrap(), None);
    }

    // The ordinary snapshot commit refuses a document whose compaction
    // intents are not in the outbox; the import writes them there, pending,
    // with the document. An intent the outbox already finalized refuses the
    // import, and nothing is written.
    #[tokio::test]
    async fn import_outboxes_the_documents_pending_compaction_intents_with_it() {
        let store = InMemoryRuntimeStore::new();
        let (session, intent) = session_with_compaction_intent();
        let rid = LogicalRuntimeId::for_session(session.id());
        let bytes = serde_json::to_vec(&session).unwrap();
        assert!(
            store
                .commit_session_snapshot(
                    &rid,
                    SerializedSessionSnapshot {
                        session_snapshot: bytes.clone().into(),
                    },
                )
                .await
                .is_err()
        );
        assert!(matches!(
            store
                .import_whole_blob_session(
                    &rid,
                    SerializedSessionSnapshot {
                        session_snapshot: bytes.clone().into(),
                    },
                )
                .await
                .unwrap(),
            crate::store::WholeBlobSessionImport::Created(_)
        ));
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(bytes.clone()))
        );
        assert_eq!(
            store
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap(),
            vec![intent.clone()]
        );

        // The outbox finalized the intent and the session's document is
        // gone: importing the document again replays a finalized intent.
        let replayed = InMemoryRuntimeStore::new();
        replayed
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: bytes.clone().into(),
                }),
                make_receipt(RunId::new(), 1),
                vec![],
                Some(session.id().clone()),
            )
            .await
            .unwrap();
        replayed
            .mark_compaction_projection_finalized(&rid, &intent.projection)
            .await
            .unwrap();
        replayed.clear_session_snapshot(&rid).await.unwrap();
        let refused = replayed
            .import_whole_blob_session(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: bytes.into(),
                },
            )
            .await;
        assert!(
            matches!(
                &refused,
                Err(RuntimeStoreError::WriteFailed(detail))
                    if detail.contains("finalized compaction intent")
            ),
            "{refused:?}"
        );
        assert_eq!(replayed.load_session_snapshot(&rid).await.unwrap(), None);
        assert!(
            replayed
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn atomic_apply_roundtrip() {
        let store = InMemoryRuntimeStore::new();
        let run_id = RunId::new();
        let input_id = InputId::new();

        let bundle = StoredInputState::new_accepted(input_id.clone());
        let receipt = make_receipt(run_id.clone(), 0);

        let session = session_with_user("hello");
        let rid = LogicalRuntimeId::for_session(session.id());
        let session_snapshot = serde_json::to_vec(&session).unwrap();

        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: session_snapshot.into(),
                }),
                receipt.clone(),
                vec![persistable(bundle)],
                None,
            )
            .await
            .unwrap();

        // Load input states
        let states = store.load_input_states_strict(&rid).await.unwrap();
        assert_eq!(states.len(), 1);
        assert_eq!(states[0].state.input_id, input_id);

        // Load receipt
        let loaded = store.load_boundary_receipt(&rid, &run_id, 0).await.unwrap();
        assert!(loaded.is_some());
    }

    #[tokio::test]
    async fn machine_terminal_atomic_apply_rolls_back_all_maps_on_receipt_conflict() {
        let store = InMemoryRuntimeStore::new();
        let session = session_with_user("must roll back");
        let rid = LogicalRuntimeId::for_session(session.id());
        let receipt = make_receipt(RunId::new(), 0);
        let seeded_input = StoredInputState::new_accepted(InputId::new());
        store
            .atomic_apply(
                &rid,
                None,
                receipt.clone(),
                vec![persistable(seeded_input.clone())],
                None,
            )
            .await
            .unwrap();

        let replacement_input = StoredInputState::new_accepted(InputId::new());
        let error = store
            .atomic_apply_with_machine_lifecycle(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&session).unwrap().into(),
                },
                receipt,
                MachineLifecycleCommit::new_with_binding(
                    crate::RuntimeState::Idle,
                    crate::store::MachineLifecycleBindingFacts::default(),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                vec![persistable(replacement_input)],
                session.id().clone(),
            )
            .await
            .expect_err("duplicate receipt must reject the entire terminal transaction");
        assert!(matches!(error, RuntimeStoreError::WriteFailed(_)));
        assert!(store.load_session_snapshot(&rid).await.unwrap().is_none());
        assert_eq!(
            crate::store::load_runtime_state(&store, &rid)
                .await
                .unwrap(),
            None
        );
        let inputs = store.load_input_states_strict(&rid).await.unwrap();
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].state.input_id, seeded_input.state.input_id);
    }

    #[tokio::test]
    async fn machine_terminal_atomic_apply_tracks_and_tombstones_compaction_intents() {
        let store = InMemoryRuntimeStore::new();
        let (session, intent) = session_with_compaction_intent();
        let rid = LogicalRuntimeId::for_session(session.id());
        let encoded = serde_json::to_vec(&session).unwrap();

        store
            .atomic_apply_with_machine_lifecycle(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: encoded.clone().into(),
                },
                make_receipt(RunId::new(), 0),
                MachineLifecycleCommit::new_with_binding(
                    crate::RuntimeState::Idle,
                    crate::store::MachineLifecycleBindingFacts::default(),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                Vec::new(),
                session.id().clone(),
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .load_pending_compaction_projections(&rid)
                .await
                .unwrap(),
            vec![intent.clone()]
        );

        store
            .mark_compaction_projection_finalized(&rid, &intent.projection)
            .await
            .unwrap();
        let error = store
            .atomic_apply_with_machine_lifecycle(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: encoded.into(),
                },
                make_receipt(RunId::new(), 1),
                MachineLifecycleCommit::new_with_binding(
                    crate::RuntimeState::Idle,
                    crate::store::MachineLifecycleBindingFacts::default(),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                Vec::new(),
                session.id().clone(),
            )
            .await
            .expect_err("a finalized compaction tombstone must reject stale terminal replay");
        assert!(
            error
                .to_string()
                .contains("replays finalized compaction intent")
        );
    }

    #[tokio::test]
    async fn machine_terminal_atomic_apply_replaces_orphan_body_and_commits_all_effects() {
        let store = InMemoryRuntimeStore::new();
        let session = session_with_user("incoming terminal transcript");
        let rid = LogicalRuntimeId::for_session(session.id());
        let corrupt = b"{not-a-session".to_vec();
        store
            .inner
            .lock()
            .await
            .sessions
            .insert(rid.0.clone(), corrupt.clone().into());
        assert!(matches!(
            store.load_committed_whole_blob_snapshot(&rid).await,
            Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
        ));
        let receipt = make_receipt(RunId::new(), 0);
        let input_id = InputId::new();
        let session_snapshot = serde_json::to_vec(&session).unwrap();
        store
            .atomic_apply_with_machine_lifecycle(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: session_snapshot.clone().into(),
                },
                receipt.clone(),
                MachineLifecycleCommit::new_with_binding(
                    crate::RuntimeState::Idle,
                    crate::store::MachineLifecycleBindingFacts::default(),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                vec![persistable(StoredInputState::new_accepted(
                    input_id.clone(),
                ))],
                session.id().clone(),
            )
            .await
            .unwrap();
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(session_snapshot))
        );
        assert_eq!(
            crate::store::load_runtime_state(&store, &rid)
                .await
                .unwrap(),
            Some(crate::RuntimeState::Idle)
        );
        assert_eq!(
            store.load_input_states_strict(&rid).await.unwrap()[0]
                .state
                .input_id,
            input_id
        );
        assert_eq!(
            store
                .load_boundary_receipt(&rid, &receipt.run_id, receipt.sequence)
                .await
                .unwrap(),
            Some(receipt)
        );
    }

    #[tokio::test]
    async fn machine_terminal_atomic_apply_commits_target_state_and_publication_atomically() {
        let store = InMemoryRuntimeStore::new();
        let incoming = session_with_user("failed turn input");
        let rid = LogicalRuntimeId::for_session(incoming.id());
        let mut durable_head = incoming.clone();
        durable_head.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("already advanced"),
        ));
        let durable_snapshot = serde_json::to_vec(&durable_head).unwrap();
        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: durable_snapshot.clone().into(),
                },
            )
            .await
            .unwrap();

        let receipt = make_receipt(RunId::new(), 0);
        let input_id = InputId::new();
        let incoming_snapshot = serde_json::to_vec(&incoming).unwrap();
        store
            .atomic_apply_with_machine_lifecycle(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: incoming_snapshot.clone().into(),
                },
                receipt.clone(),
                MachineLifecycleCommit::new_with_binding(
                    crate::RuntimeState::Idle,
                    MachineLifecycleBindingFacts::default(),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                vec![persistable(StoredInputState::new_accepted(
                    input_id.clone(),
                ))],
                incoming.id().clone(),
            )
            .await
            .unwrap();
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(incoming_snapshot))
        );
        assert_eq!(
            crate::store::load_runtime_state(&store, &rid)
                .await
                .unwrap(),
            Some(crate::RuntimeState::Idle)
        );
        assert_eq!(
            store.load_input_states_strict(&rid).await.unwrap()[0]
                .state
                .input_id,
            input_id
        );
        assert_eq!(
            store
                .load_boundary_receipt(&rid, &receipt.run_id, receipt.sequence)
                .await
                .unwrap(),
            Some(receipt)
        );
    }

    #[tokio::test]
    async fn atomic_apply_replaces_orphan_body_and_commits_all_effects() {
        let store = InMemoryRuntimeStore::new();
        let session = session_with_user("incoming transcript");
        let rid = LogicalRuntimeId::for_session(session.id());
        let corrupt = b"{not-a-session".to_vec();
        store
            .inner
            .lock()
            .await
            .sessions
            .insert(rid.0.clone(), corrupt.clone().into());
        assert!(matches!(
            store.load_committed_whole_blob_snapshot(&rid).await,
            Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
        ));
        let receipt = make_receipt(RunId::new(), 0);
        let input_id = InputId::new();
        let session_snapshot = serde_json::to_vec(&session).unwrap();
        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: session_snapshot.clone().into(),
                }),
                receipt.clone(),
                vec![persistable(StoredInputState::new_accepted(
                    input_id.clone(),
                ))],
                Some(session.id().clone()),
            )
            .await
            .unwrap();
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(session_snapshot))
        );
        assert_eq!(
            store.load_input_states_strict(&rid).await.unwrap()[0]
                .state
                .input_id,
            input_id
        );
        assert_eq!(
            store
                .load_boundary_receipt(&rid, &receipt.run_id, receipt.sequence)
                .await
                .unwrap(),
            Some(receipt)
        );
    }

    #[tokio::test]
    async fn atomic_apply_rejects_non_session_snapshot_without_owner_context() {
        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("test-runtime");
        let run_id = RunId::new();
        let input_id = InputId::new();

        let bundle = StoredInputState::new_accepted(input_id);
        let receipt = make_receipt(run_id, 0);

        // Owner-context absence is not a license to store arbitrary bytes as a
        // session snapshot: a non-deserializable snapshot must fail closed.
        let err = store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: b"session-data".to_vec().into(),
                }),
                receipt,
                vec![persistable(bundle)],
                None,
            )
            .await
            .expect_err("non-Session snapshot must be rejected");

        match err {
            RuntimeStoreError::WriteFailed(message) => {
                assert!(
                    message.contains("not a valid Session payload"),
                    "unexpected WriteFailed message: {message}"
                );
            }
            other => panic!("expected WriteFailed, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn persist_and_load_single_state() {
        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("test");
        let input_id = InputId::new();
        let bundle = StoredInputState::new_accepted(input_id.clone());

        store
            .persist_input_state(&rid, &persistable(bundle))
            .await
            .unwrap();

        let loaded = store.load_input_state(&rid, &input_id).await.unwrap();
        assert!(loaded.is_some());
        assert_eq!(loaded.unwrap().state.input_id, input_id);
    }

    fn replacement_records(
        expected: &[StoredInputState],
        recovery_count: u32,
    ) -> Vec<InputStatePersistenceRecord> {
        expected
            .iter()
            .cloned()
            .map(|mut row| {
                row.state.recovery_count = recovery_count;
                persistable(row)
            })
            .collect()
    }

    #[tokio::test]
    async fn input_idempotency_mutations_use_complete_final_image() {
        let store = InMemoryRuntimeStore::new();
        crate::store::assert_input_idempotency_final_image_contract(&store).await;
    }

    #[tokio::test]
    async fn input_idempotency_corruption_uses_typed_uncertainty() {
        let store = InMemoryRuntimeStore::new();
        let dangling_runtime = LogicalRuntimeId::new("memory-dangling-idempotency");
        let dangling_input_id = InputId::new();
        {
            let mut inner = store.inner.lock().await;
            inner
                .input_idempotency_index
                .entry(dangling_runtime.0.clone())
                .or_default()
                .insert("dangling-key".to_string(), dangling_input_id.clone());
        }
        assert!(matches!(
            store
                .load_input_state_by_idempotency_key(
                    &dangling_runtime,
                    &IdempotencyKey::new("dangling-key"),
                )
                .await,
            Err(RuntimeStoreError::InputIdempotencyIndexUncertain {
                evidence_input_id,
                reason,
                ..
            }) if evidence_input_id == dangling_input_id.to_string()
                && reason.contains("missing source input row")
        ));

        let invalid_seed_runtime = LogicalRuntimeId::new("memory-invalid-idempotency-seed");
        let invalid_seed_input_id = InputId::new();
        let mut invalid_seed = StoredInputState::new_accepted(invalid_seed_input_id.clone());
        invalid_seed.state.idempotency_key = Some(IdempotencyKey::new("invalid-seed-key"));
        invalid_seed.seed.terminal_outcome =
            Some(crate::input_state::InputTerminalOutcome::Consumed);
        {
            let mut inner = store.inner.lock().await;
            inner
                .input_states
                .entry(invalid_seed_runtime.0.clone())
                .or_default()
                .insert(invalid_seed_input_id.clone(), invalid_seed);
            inner
                .input_idempotency_index
                .entry(invalid_seed_runtime.0.clone())
                .or_default()
                .insert(
                    "invalid-seed-key".to_string(),
                    invalid_seed_input_id.clone(),
                );
        }
        assert!(matches!(
            store
                .load_input_state_by_idempotency_key(
                    &invalid_seed_runtime,
                    &IdempotencyKey::new("invalid-seed-key"),
                )
                .await,
            Err(RuntimeStoreError::InputIdempotencyIndexUncertain {
                evidence_input_id,
                reason,
                ..
            }) if evidence_input_id == invalid_seed_input_id.to_string()
                && reason.contains("non-authoritative machine seed")
        ));
    }

    #[tokio::test]
    async fn input_state_batch_cas_memory_swaps_once_and_stale_is_noop() {
        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("input-cas-memory");
        let expected: Vec<_> = (0..3)
            .map(|_| StoredInputState::new_accepted(InputId::new()))
            .collect();
        let initial: Vec<_> = expected.iter().cloned().map(persistable).collect();
        store
            .persist_input_states_atomically(&rid, &initial)
            .await
            .unwrap();

        let winner = replacement_records(&expected, 1);
        let stale_candidate = replacement_records(&expected, 2);
        assert_eq!(
            store
                .compare_and_swap_input_states_atomically(&rid, &expected, &winner)
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Swapped
        );
        assert_eq!(
            store
                .compare_and_swap_input_states_atomically(&rid, &expected, &winner)
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Swapped,
            "retry after a lost CAS acknowledgement must observe the exact replacement as success"
        );
        assert_eq!(
            store
                .compare_and_swap_input_states_atomically(&rid, &expected, &stale_candidate)
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Stale
        );
        let rows = store.load_input_states_strict(&rid).await.unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|row| row.state.recovery_count == 1));
    }

    #[tokio::test]
    async fn input_state_batch_cas_memory_rejects_missing_extra_and_key_mismatch() {
        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("input-cas-shape");
        let expected: Vec<_> = (0..2)
            .map(|_| StoredInputState::new_accepted(InputId::new()))
            .collect();
        store
            .persist_input_state(&rid, &persistable(expected[0].clone()))
            .await
            .unwrap();
        let replacements = replacement_records(&expected, 1);

        assert_eq!(
            store
                .compare_and_swap_input_states_atomically(&rid, &expected, &replacements)
                .await
                .unwrap(),
            InputStateBatchCasOutcome::Stale,
            "one missing durable row must stale the entire batch"
        );
        assert_eq!(
            store
                .load_input_state(&rid, &expected[0].state.input_id)
                .await
                .unwrap()
                .unwrap()
                .state
                .recovery_count,
            0,
            "stale comparison must not update the matching prefix row"
        );

        let extra = vec![
            replacements[0].clone(),
            replacements[1].clone(),
            persistable(StoredInputState::new_accepted(InputId::new())),
        ];
        assert!(matches!(
            store
                .compare_and_swap_input_states_atomically(&rid, &expected, &extra)
                .await,
            Err(RuntimeStoreError::InvalidInputStateBatchCas { .. })
        ));

        let wrong_key = vec![
            replacements[0].clone(),
            persistable(StoredInputState::new_accepted(InputId::new())),
        ];
        assert!(matches!(
            store
                .compare_and_swap_input_states_atomically(&rid, &expected, &wrong_key)
                .await,
            Err(RuntimeStoreError::InvalidInputStateBatchCas { .. })
        ));
    }

    #[tokio::test]
    async fn load_nonexistent_returns_none() {
        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("test");

        let states = store.load_input_states_strict(&rid).await.unwrap();
        assert!(states.is_empty());

        let state = store.load_input_state(&rid, &InputId::new()).await.unwrap();
        assert!(state.is_none());

        let receipt = store
            .load_boundary_receipt(&rid, &RunId::new(), 0)
            .await
            .unwrap();
        assert!(receipt.is_none());
    }

    #[tokio::test]
    async fn atomic_apply_updates_existing() {
        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("test");
        let input_id = InputId::new();

        // First write
        let bundle1 = StoredInputState::new_accepted(input_id.clone());
        store
            .atomic_apply(
                &rid,
                None,
                make_receipt(RunId::new(), 0),
                vec![persistable(bundle1)],
                None,
            )
            .await
            .unwrap();

        // Second write with updated seed phase
        let mut bundle2 = StoredInputState::new_accepted(input_id.clone());
        bundle2.seed.phase = crate::input_state::InputLifecycleState::Queued;
        store
            .atomic_apply(
                &rid,
                None,
                make_receipt(RunId::new(), 1),
                vec![persistable(bundle2)],
                None,
            )
            .await
            .unwrap();

        let states = store.load_input_states_strict(&rid).await.unwrap();
        assert_eq!(states.len(), 1);
        assert_eq!(
            states[0].seed.phase,
            crate::input_state::InputLifecycleState::Queued
        );
    }

    #[tokio::test]
    async fn atomic_apply_validates_session_store_key_without_aliasing_snapshot() {
        let store = InMemoryRuntimeStore::new();
        let session = meerkat_core::Session::new();
        let rid = LogicalRuntimeId::for_session(session.id());
        let session_id = session.id().clone();
        let snapshot = serde_json::to_vec(&session).unwrap();

        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: snapshot.clone().into(),
                }),
                make_receipt(RunId::new(), 0),
                vec![],
                Some(session_id.clone()),
            )
            .await
            .unwrap();

        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(snapshot))
        );
        assert!(
            store
                .load_session_snapshot(&LogicalRuntimeId::legacy_session_uuid_alias(&session_id))
                .await
                .unwrap()
                .is_none(),
            "session_store_key must validate the snapshot identity, not create a raw UUID runtime alias"
        );
    }

    #[tokio::test]
    async fn atomic_apply_rejects_mismatched_session_store_key() {
        let store = InMemoryRuntimeStore::new();
        let session = meerkat_core::Session::new();
        let rid = LogicalRuntimeId::for_session(session.id());
        let wrong_session_id = meerkat_core::Session::new().id().clone();
        let snapshot = serde_json::to_vec(&session).unwrap();

        let err = store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: snapshot.into(),
                }),
                make_receipt(RunId::new(), 0),
                vec![],
                Some(wrong_session_id),
            )
            .await
            .expect_err("mismatched session_store_key should fail");

        assert!(matches!(err, RuntimeStoreError::SessionKeyMismatch { .. }));
        assert!(store.load_session_snapshot(&rid).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn typed_whole_blob_snapshot_cas_uses_exact_store_authority_and_can_compensate() {
        let store = InMemoryRuntimeStore::new();
        let mut predecessor = meerkat_core::Session::new();
        predecessor.append_system_message("before".to_string());
        let runtime_id = LogicalRuntimeId::for_session(predecessor.id());
        store
            .commit_session_snapshot(
                &runtime_id,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&predecessor).unwrap().into(),
                },
            )
            .await
            .unwrap();

        let committed = store
            .load_committed_whole_blob_snapshot(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        let base_authority = committed.authority().clone();
        let predecessor = committed.session_arc();
        let predecessor_messages = predecessor.messages().to_vec();
        let mut successor = predecessor.as_ref().clone();
        successor.append_system_message("after".to_string());
        let prepared = PreparedWholeBlobSnapshotCas::prepare(
            base_authority.clone(),
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(successor))
                .unwrap(),
        )
        .unwrap();
        let target_authority = match store
            .commit_prepared_whole_blob_snapshot_cas(&runtime_id, prepared.clone())
            .await
            .unwrap()
        {
            WholeBlobSnapshotCasOutcome::Committed(authority) => authority,
            WholeBlobSnapshotCasOutcome::Conflict => panic!("exact predecessor must commit"),
        };
        assert!(prepared.accepts_committed_authority(&target_authority));

        let stale = PreparedWholeBlobSnapshotCas::prepare(
            base_authority,
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::clone(
                &predecessor,
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            store
                .commit_prepared_whole_blob_snapshot_cas(&runtime_id, stale)
                .await
                .unwrap(),
            WholeBlobSnapshotCasOutcome::Conflict
        );

        let compensation = PreparedWholeBlobSnapshotCas::prepare(
            target_authority,
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(predecessor)
                .unwrap(),
        )
        .unwrap();
        let restored = store
            .commit_prepared_whole_blob_snapshot_cas(&runtime_id, compensation.clone())
            .await
            .unwrap();
        let WholeBlobSnapshotCasOutcome::Committed(restored_authority) = restored else {
            panic!("exact target authority must permit compensation");
        };
        assert!(compensation.accepts_committed_authority(&restored_authority));
        let restored = store
            .load_committed_whole_blob_snapshot(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            restored.session().messages(),
            predecessor_messages.as_slice()
        );
    }

    #[tokio::test]
    async fn atomic_apply_persists_machine_owned_receipt() {
        let store = InMemoryRuntimeStore::new();
        let run_id = RunId::new();
        let input_id = InputId::new();
        let session = meerkat_core::Session::new();
        let rid = LogicalRuntimeId::for_session(session.id());
        let snapshot = serde_json::to_vec(&session).unwrap();
        let receipt = RunBoundaryReceipt {
            run_id: run_id.clone(),
            boundary: RunApplyBoundary::Immediate,
            contributing_input_ids: vec![input_id.clone()],
            conversation_digest: Some("machine-owned-digest".to_string()),
            message_count: 42,
            sequence: 7,
            owner_contributions: Vec::new(),
        };

        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: snapshot.into(),
                }),
                receipt.clone(),
                vec![persistable(StoredInputState::new_accepted(input_id))],
                None,
            )
            .await
            .unwrap();

        assert_eq!(receipt.run_id, run_id);
        assert!(receipt.conversation_digest.is_some());
        let loaded = store
            .load_boundary_receipt(&rid, &receipt.run_id, receipt.sequence)
            .await
            .unwrap();
        assert!(loaded.is_some(), "receipt should be persisted");
        let Some(loaded) = loaded else {
            unreachable!("asserted above");
        };
        assert_eq!(loaded, receipt);
    }

    #[tokio::test]
    async fn multiple_runtimes_isolated() {
        let store = InMemoryRuntimeStore::new();
        let rid1 = LogicalRuntimeId::new("runtime-1");
        let rid2 = LogicalRuntimeId::new("runtime-2");

        store
            .persist_input_state(
                &rid1,
                &persistable(StoredInputState::new_accepted(InputId::new())),
            )
            .await
            .unwrap();
        store
            .persist_input_state(
                &rid2,
                &persistable(StoredInputState::new_accepted(InputId::new())),
            )
            .await
            .unwrap();
        store
            .persist_input_state(
                &rid2,
                &persistable(StoredInputState::new_accepted(InputId::new())),
            )
            .await
            .unwrap();

        let s1 = store.load_input_states_strict(&rid1).await.unwrap();
        let s2 = store.load_input_states_strict(&rid2).await.unwrap();
        assert_eq!(s1.len(), 1);
        assert_eq!(s2.len(), 2);
    }

    #[tokio::test]
    async fn load_session_snapshot_roundtrip() {
        let store = InMemoryRuntimeStore::new();
        let session = meerkat_core::Session::new();
        let rid = LogicalRuntimeId::for_session(session.id());
        let snapshot = serde_json::to_vec(&session).unwrap();

        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: snapshot.clone().into(),
                }),
                make_receipt(RunId::new(), 0),
                vec![],
                None,
            )
            .await
            .unwrap();

        let loaded = store.load_session_snapshot(&rid).await.unwrap();
        assert_eq!(loaded, Some(Arc::new(snapshot)));
    }

    #[tokio::test]
    async fn typed_whole_blob_snapshot_cas_rejects_stale_runtime_parent() {
        let store = InMemoryRuntimeStore::new();
        let accepted = session_with_user("accepted runtime turn");
        let rid = LogicalRuntimeId::for_session(accepted.id());
        let mut stale = meerkat_core::Session::with_id(accepted.id().clone());
        stale.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("stale runtime turn".to_string()),
        ));
        let accepted_snapshot = serde_json::to_vec(&accepted).unwrap();

        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: accepted_snapshot.clone().into(),
                },
            )
            .await
            .unwrap();

        let base = store
            .load_committed_whole_blob_snapshot(&rid)
            .await
            .unwrap()
            .unwrap()
            .authority()
            .clone();
        let mut advanced = accepted.clone();
        advanced.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("accepted continuation"),
        ));
        let advanced_snapshot = serde_json::to_vec(&advanced).unwrap();
        let advance = PreparedWholeBlobSnapshotCas::prepare(
            base.clone(),
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(advanced))
                .unwrap(),
        )
        .unwrap();
        assert!(matches!(
            store
                .commit_prepared_whole_blob_snapshot_cas(&rid, advance)
                .await
                .unwrap(),
            WholeBlobSnapshotCasOutcome::Committed(_)
        ));

        let stale = PreparedWholeBlobSnapshotCas::prepare(
            base,
            meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(stale))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            store
                .commit_prepared_whole_blob_snapshot_cas(&rid, stale)
                .await
                .unwrap(),
            WholeBlobSnapshotCasOutcome::Conflict
        );
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(advanced_snapshot))
        );
    }

    #[tokio::test]
    async fn atomic_apply_commits_target_state_and_receipt_as_one_boundary() {
        let store = InMemoryRuntimeStore::new();
        let incoming = session_with_user("turn input");
        let rid = LogicalRuntimeId::for_session(incoming.id());
        let mut current = incoming.clone();
        current.push(meerkat_core::types::Message::BlockAssistant(
            meerkat_core::types::BlockAssistantMessage {
                blocks: vec![meerkat_core::types::AssistantBlock::Text {
                    text: "peer response already applied".to_string(),
                    meta: None,
                }],
                stop_reason: Some(meerkat_core::types::StopReason::EndTurn),
                identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                created_at: meerkat_core::types::message_timestamp_now(),
                assistant_message_id: None,
            },
        ));
        let current_snapshot = serde_json::to_vec(&current).unwrap();
        let incoming_snapshot = serde_json::to_vec(&incoming).unwrap();
        let receipt = make_receipt(RunId::new(), 11);

        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: current_snapshot.clone().into(),
                },
            )
            .await
            .unwrap();

        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: incoming_snapshot.clone().into(),
                }),
                receipt.clone(),
                vec![],
                Some(incoming.id().clone()),
            )
            .await
            .unwrap();

        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(incoming_snapshot))
        );
        assert_eq!(
            store
                .load_boundary_receipt(&rid, &receipt.run_id, receipt.sequence)
                .await
                .unwrap(),
            Some(receipt)
        );
    }

    #[tokio::test]
    async fn atomic_apply_commits_target_state_receipt_and_inputs_as_one_boundary() {
        let store = InMemoryRuntimeStore::new();
        let incoming = session_with_user("turn input");
        let rid = LogicalRuntimeId::for_session(incoming.id());
        let mut current = incoming.clone();
        current.push(meerkat_core::types::Message::BlockAssistant(
            meerkat_core::types::BlockAssistantMessage {
                blocks: vec![meerkat_core::types::AssistantBlock::Text {
                    text: "peer response already applied".to_string(),
                    meta: None,
                }],
                stop_reason: Some(meerkat_core::types::StopReason::EndTurn),
                identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                created_at: meerkat_core::types::message_timestamp_now(),
                assistant_message_id: None,
            },
        ));
        let current_snapshot = serde_json::to_vec(&current).unwrap();
        let incoming_snapshot = serde_json::to_vec(&incoming).unwrap();
        let receipt = make_receipt(RunId::new(), 21);
        let input_id = InputId::new();
        let bundle = StoredInputState::new_accepted(input_id.clone());

        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: current_snapshot.clone().into(),
                },
            )
            .await
            .unwrap();

        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: incoming_snapshot.clone().into(),
                }),
                receipt.clone(),
                vec![persistable(bundle)],
                Some(incoming.id().clone()),
            )
            .await
            .unwrap();

        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(incoming_snapshot))
        );
        assert_eq!(
            store
                .load_boundary_receipt(&rid, &receipt.run_id, receipt.sequence)
                .await
                .unwrap(),
            Some(receipt)
        );
        assert_eq!(
            store.load_input_states_strict(&rid).await.unwrap()[0]
                .state
                .input_id,
            input_id
        );
    }

    #[tokio::test]
    async fn atomic_apply_allows_first_generated_snapshot_after_placeholder() {
        let store = InMemoryRuntimeStore::new();
        let mut placeholder = meerkat_core::Session::new();
        let rid = LogicalRuntimeId::for_session(placeholder.id());
        placeholder.append_system_message("base system".to_string());
        let mut incoming = meerkat_core::Session::with_id(placeholder.id().clone());
        incoming.append_system_message("base system".to_string());
        incoming.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("verbose first turn".to_string()),
        ));
        let parent_revision = incoming.transcript_revision().unwrap();
        incoming
            .commit_transcript_rewrite(
                meerkat_core::TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![meerkat_core::types::Message::User(
                    meerkat_core::types::UserMessage::compaction_summary(
                        "[Context compacted] first turn",
                    ),
                )],
                meerkat_core::TranscriptRewriteReason::new("compaction"),
                Some("meerkat-core".to_string()),
                Some(parent_revision),
            )
            .unwrap();
        let incoming_snapshot = serde_json::to_vec(&incoming).unwrap();
        let receipt = make_receipt(RunId::new(), 12);

        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&placeholder).unwrap().into(),
                },
            )
            .await
            .unwrap();

        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: incoming_snapshot.clone().into(),
                }),
                receipt.clone(),
                vec![],
                Some(incoming.id().clone()),
            )
            .await
            .unwrap();

        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(incoming_snapshot))
        );
        assert_eq!(
            store
                .load_boundary_receipt(&rid, &receipt.run_id, receipt.sequence)
                .await
                .unwrap(),
            Some(receipt)
        );
    }

    #[tokio::test]
    async fn atomic_apply_allows_generated_compaction_before_retained_tail() {
        let store = InMemoryRuntimeStore::new();
        let mut previous = meerkat_core::Session::new();
        let rid = LogicalRuntimeId::for_session(previous.id());
        previous.append_system_message("runtime system before context refresh".to_string());
        previous.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("Turn 1 request".to_string()),
        ));
        previous.push(meerkat_core::types::Message::BlockAssistant(
            meerkat_core::types::BlockAssistantMessage {
                blocks: vec![meerkat_core::types::AssistantBlock::Text {
                    text: "Turn 1 answer".to_string(),
                    meta: None,
                }],
                stop_reason: Some(meerkat_core::types::StopReason::EndTurn),
                identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                created_at: meerkat_core::types::message_timestamp_now(),
                assistant_message_id: None,
            },
        ));

        let mut incoming = meerkat_core::Session::with_id(previous.id().clone());
        incoming.append_system_message("runtime system after context refresh".to_string());
        incoming.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text(
                "Verbose context that will be compacted".to_string(),
            ),
        ));
        for message in previous.messages()[1..].iter().cloned() {
            incoming.push(message);
        }
        incoming.push(meerkat_core::types::Message::BlockAssistant(
            meerkat_core::types::BlockAssistantMessage {
                blocks: vec![meerkat_core::types::AssistantBlock::Text {
                    text: "Turn 2 generated answer".to_string(),
                    meta: None,
                }],
                stop_reason: Some(meerkat_core::types::StopReason::EndTurn),
                identity: meerkat_core::types::TranscriptMessageIdentity::default(),
                created_at: meerkat_core::types::message_timestamp_now(),
                assistant_message_id: None,
            },
        ));
        let parent_revision = incoming.transcript_revision().unwrap();
        incoming
            .commit_transcript_rewrite(
                meerkat_core::TranscriptRewriteSelection::MessageRange { start: 1, end: 2 },
                vec![meerkat_core::types::Message::User(
                    meerkat_core::types::UserMessage::compaction_summary(
                        "[Context compacted] Earlier runtime context".to_string(),
                    ),
                )],
                meerkat_core::TranscriptRewriteReason::new("compaction"),
                Some("meerkat-core".to_string()),
                Some(parent_revision),
            )
            .unwrap();
        let incoming_snapshot = serde_json::to_vec(&incoming).unwrap();
        let receipt = make_receipt(RunId::new(), 13);

        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&previous).unwrap().into(),
                },
            )
            .await
            .unwrap();

        store
            .atomic_apply(
                &rid,
                Some(SerializedSessionSnapshot {
                    session_snapshot: incoming_snapshot.clone().into(),
                }),
                receipt.clone(),
                vec![],
                Some(incoming.id().clone()),
            )
            .await
            .unwrap();

        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(incoming_snapshot))
        );
        assert_eq!(
            store
                .load_boundary_receipt(&rid, &receipt.run_id, receipt.sequence)
                .await
                .unwrap(),
            Some(receipt)
        );
    }

    #[tokio::test]
    async fn commit_machine_lifecycle_persists_binding_facts() {
        use crate::runtime_state::RuntimeState;

        let store = InMemoryRuntimeStore::new();
        let rid = LogicalRuntimeId::new("runtime-binding");
        let binding = MachineLifecycleBindingFacts::new(
            Some("rt:session:abc".to_string()),
            Some(7),
            Some(3),
            Some("epoch-1".to_string()),
        );

        store
            .commit_machine_lifecycle(
                &rid,
                MachineLifecycleCommit::new_with_binding(
                    RuntimeState::Retired,
                    binding.clone(),
                    crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                ),
                &[],
            )
            .await
            .unwrap();

        let lifecycle = crate::store::load_machine_lifecycle(&store, &rid)
            .await
            .unwrap()
            .expect("machine lifecycle snapshot");
        assert_eq!(lifecycle.runtime_state(), RuntimeState::Retired);
        assert_eq!(lifecycle.binding(), &binding);
        assert_eq!(
            crate::store::load_runtime_state(&store, &rid)
                .await
                .unwrap(),
            Some(RuntimeState::Retired)
        );
    }

    #[tokio::test]
    async fn lifecycle_publications_advance_existing_session_catalog() {
        let store = InMemoryRuntimeStore::new();
        let session = session_with_user("catalog lifecycle");
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        store
            .commit_session_snapshot(
                &runtime_id,
                SerializedSessionSnapshot {
                    session_snapshot: session.to_persisted_bytes().unwrap().into(),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .load_runtime_session_catalog_entry(&runtime_id)
                .await
                .unwrap()
                .unwrap()
                .runtime_state(),
            None
        );

        let MachineLifecycleCasOutcome::Applied { .. } = store
            .compare_and_swap_machine_lifecycle(
                &runtime_id,
                MachineLifecycleExpectedVersion::Missing,
                lifecycle_commit(&runtime_id, RuntimeState::Idle, 7, 3),
            )
            .await
            .unwrap()
        else {
            panic!("missing lifecycle must be installed");
        };
        assert_eq!(
            store
                .load_runtime_session_catalog_entry(&runtime_id)
                .await
                .unwrap()
                .unwrap()
                .runtime_state(),
            Some(RuntimeState::Idle)
        );

        store
            .commit_machine_lifecycle(
                &runtime_id,
                lifecycle_commit(&runtime_id, RuntimeState::Retired, 8, 4),
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .load_runtime_session_catalog_entry(&runtime_id)
                .await
                .unwrap()
                .unwrap()
                .runtime_state(),
            Some(RuntimeState::Retired)
        );

        store
            .inner
            .lock()
            .await
            .session_catalog
            .get_mut(&runtime_id.0)
            .expect("catalog entry")
            .set_runtime_state(Some(RuntimeState::Idle));
        let MachineLifecycleObservation::Decoded { version, .. } =
            store.observe_machine_lifecycle(&runtime_id).await.unwrap()
        else {
            panic!("retired lifecycle must decode");
        };
        assert!(matches!(
            store
                .compare_and_swap_machine_lifecycle_with_fence(
                    &runtime_id,
                    MachineLifecycleExpectedVersion::Version(version),
                    lifecycle_commit(&runtime_id, RuntimeState::Retired, 8, 4),
                    Arc::new(AppliedWriteFence),
                )
                .await
                .unwrap(),
            FencedMachineLifecycleCasOutcome::AlreadyExact { .. }
        ));
        assert_eq!(
            store
                .load_runtime_session_catalog_entry(&runtime_id)
                .await
                .unwrap()
                .unwrap()
                .runtime_state(),
            Some(RuntimeState::Retired),
            "applied already-exact fence must heal a stale catalog"
        );

        let ops_snapshot = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .unwrap();
        store
            .persist_ops_lifecycle(&runtime_id, &ops_snapshot)
            .await
            .unwrap();
        store
            .commit_unregister_finalization(
                &runtime_id,
                crate::store::UnregisterFinalizationCommit::new(
                    lifecycle_commit(&runtime_id, RuntimeState::Destroyed, 9, 5),
                    vec![],
                    ops_snapshot.epoch_id,
                    crate::meerkat_machine::DeleteOpsFinalizationAuthority::for_store_test(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .load_runtime_session_catalog_entry(&runtime_id)
                .await
                .unwrap()
                .unwrap()
                .runtime_state(),
            Some(RuntimeState::Destroyed)
        );
    }

    #[tokio::test]
    async fn concurrent_ops_initializers_return_one_canonical_snapshot() {
        let store = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("runtime-concurrent-ops-initialize");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();
        let first_candidate = registry
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .unwrap();
        let second_candidate = registry
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .unwrap();
        assert_ne!(first_candidate.epoch_id, second_candidate.epoch_id);

        let (first, second) = tokio::join!(
            store.initialize_ops_lifecycle_if_absent(&runtime_id, &first_candidate),
            store.initialize_ops_lifecycle_if_absent(&runtime_id, &second_candidate),
        );
        let first = first.unwrap();
        let second = second.unwrap();

        assert_eq!(first.epoch_id, second.epoch_id);
        assert_eq!(
            store
                .load_ops_lifecycle(&runtime_id)
                .await
                .unwrap()
                .expect("canonical snapshot")
                .epoch_id,
            first.epoch_id
        );
    }

    #[tokio::test]
    async fn unregister_finalization_atomically_retires_ops_epoch_and_is_idempotent() {
        let store = InMemoryRuntimeStore::new();
        let reopened = store.clone();
        let runtime_id = LogicalRuntimeId::new("runtime-unregister-finalization");
        let stale_ops = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new()
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .unwrap();
        store
            .persist_ops_lifecycle(&runtime_id, &stale_ops)
            .await
            .unwrap();
        let retired_ops_epoch = stale_ops.epoch_id.clone();

        for _ in 0..2 {
            store
                .commit_unregister_finalization(
                    &runtime_id,
                    crate::store::UnregisterFinalizationCommit::new(
                        MachineLifecycleCommit::new_with_binding(
                            RuntimeState::Stopped,
                            MachineLifecycleBindingFacts::new(None, None, None, None),
                            crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                        ),
                        vec![],
                        retired_ops_epoch.clone(),
                        crate::meerkat_machine::DeleteOpsFinalizationAuthority::for_store_test(),
                    ),
                )
                .await
                .unwrap();
        }

        assert_eq!(
            crate::store::load_runtime_state(&reopened, &runtime_id)
                .await
                .unwrap(),
            Some(RuntimeState::Stopped)
        );
        assert!(
            reopened
                .load_ops_lifecycle(&runtime_id)
                .await
                .unwrap()
                .is_none(),
            "the same critical section that publishes terminal lifecycle must remove the ops epoch"
        );
        let late_error = reopened
            .persist_ops_lifecycle(&runtime_id, &stale_ops)
            .await
            .expect_err("a detached callback must not resurrect its retired ops epoch");
        assert!(matches!(
            late_error,
            RuntimeStoreError::OpsLifecycleEpochRetired { epoch_id, .. }
                if epoch_id == retired_ops_epoch
        ));
        assert!(matches!(
            reopened
                .initialize_ops_lifecycle_if_absent(&runtime_id, &stale_ops)
                .await
                .expect_err("initialization must honor the same retired-epoch fence"),
            RuntimeStoreError::OpsLifecycleEpochRetired { epoch_id, .. }
                if epoch_id == retired_ops_epoch
        ));
        assert!(
            reopened
                .load_ops_lifecycle(&runtime_id)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn delayed_old_epoch_finalizer_cannot_delete_or_overwrite_new_ops_epoch() {
        let store = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("runtime-old-finalizer-new-epoch");
        let registry = crate::ops_lifecycle::RuntimeOpsLifecycleRegistry::new();
        let old_ops = registry
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .unwrap();
        let new_ops = registry
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .unwrap();
        store
            .persist_ops_lifecycle(&runtime_id, &old_ops)
            .await
            .unwrap();
        store
            .persist_ops_lifecycle(&runtime_id, &new_ops)
            .await
            .unwrap();

        store
            .commit_unregister_finalization(
                &runtime_id,
                crate::store::UnregisterFinalizationCommit::new(
                    MachineLifecycleCommit::new_with_binding(
                        RuntimeState::Stopped,
                        MachineLifecycleBindingFacts::new(None, None, None, None),
                        crate::store::SupervisorAuthoritySnapshot::UnboundNoReceipt,
                    ),
                    vec![],
                    old_ops.epoch_id.clone(),
                    crate::meerkat_machine::DeleteOpsFinalizationAuthority::for_store_test(),
                ),
            )
            .await
            .unwrap();

        assert_eq!(
            store
                .load_ops_lifecycle(&runtime_id)
                .await
                .unwrap()
                .expect("new epoch row must survive delayed old finalization")
                .epoch_id,
            new_ops.epoch_id
        );
        assert!(matches!(
            store
                .persist_ops_lifecycle(&runtime_id, &old_ops)
                .await
                .expect_err("retired old epoch stays fenced"),
            RuntimeStoreError::OpsLifecycleEpochRetired { .. }
        ));
        store
            .persist_ops_lifecycle(&runtime_id, &new_ops)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn clear_session_snapshot_if_current_sets_quarantine_marker_cleared_on_write() {
        let store = InMemoryRuntimeStore::new();
        let rejected_session = session_with_user("rejected");
        let rid = LogicalRuntimeId::for_session(rejected_session.id());
        let rejected = serde_json::to_vec(&rejected_session).unwrap();

        assert!(!store.is_runtime_projection_quarantined(&rid).await.unwrap());
        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: rejected.clone().into(),
                },
            )
            .await
            .unwrap();
        assert!(
            store
                .clear_session_snapshot_if_current(&rid, &rejected)
                .await
                .unwrap()
        );
        assert!(
            store.is_runtime_projection_quarantined(&rid).await.unwrap(),
            "clearing the rejected snapshot must record the in-memory quarantine marker"
        );

        // A live snapshot write reclaims runtime authority and clears the marker.
        let mut revived = meerkat_core::Session::with_id(rejected_session.id().clone());
        revived.push(meerkat_core::Message::User(
            meerkat_core::types::UserMessage::text("revived"),
        ));
        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&revived).unwrap().into(),
                },
            )
            .await
            .unwrap();
        assert!(
            !store.is_runtime_projection_quarantined(&rid).await.unwrap(),
            "a live snapshot write must clear the in-memory quarantine marker"
        );
    }

    #[tokio::test]
    async fn lifecycle_observation_and_missing_or_version_cas_are_target_local() {
        let store = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("runtime-lifecycle-cas");
        let other_runtime_id = LogicalRuntimeId::new("runtime-lifecycle-other");
        assert_eq!(
            store.observe_machine_lifecycle(&runtime_id).await.unwrap(),
            MachineLifecycleObservation::Missing
        );

        let MachineLifecycleCasOutcome::Applied { version } = store
            .compare_and_swap_machine_lifecycle(
                &runtime_id,
                MachineLifecycleExpectedVersion::Missing,
                lifecycle_commit(&runtime_id, RuntimeState::Idle, 7, 3),
            )
            .await
            .unwrap()
        else {
            panic!("missing row must be inserted");
        };
        let observed = store.observe_machine_lifecycle(&runtime_id).await.unwrap();
        let MachineLifecycleObservation::Decoded {
            record,
            version: observed_version,
        } = &observed
        else {
            panic!("committed lifecycle row must decode");
        };
        assert_eq!(observed_version, &version);
        assert_eq!(record.runtime_state(), Some(RuntimeState::Idle));
        assert_eq!(record.binding().fence_token(), Some(7));

        let conflict = store
            .compare_and_swap_machine_lifecycle(
                &runtime_id,
                MachineLifecycleExpectedVersion::Missing,
                lifecycle_commit(&runtime_id, RuntimeState::Stopped, 8, 4),
            )
            .await
            .unwrap();
        assert_eq!(
            conflict,
            MachineLifecycleCasOutcome::Conflict {
                current: observed.clone()
            }
        );
        assert_eq!(
            store
                .observe_machine_lifecycle(&other_runtime_id)
                .await
                .unwrap(),
            MachineLifecycleObservation::Missing
        );

        assert!(matches!(
            store
                .compare_and_swap_machine_lifecycle(
                    &runtime_id,
                    MachineLifecycleExpectedVersion::Version(version),
                    lifecycle_commit(&runtime_id, RuntimeState::Stopped, 8, 4),
                )
                .await
                .unwrap(),
            MachineLifecycleCasOutcome::Applied { .. }
        ));
    }

    #[tokio::test]
    async fn malformed_lifecycle_repair_is_blocked_even_with_apparent_highwater() {
        let store = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("runtime-malformed-lifecycle");
        let raw = serde_json::to_vec(&serde_json::json!({
            "record_version": crate::store::MACHINE_LIFECYCLE_STORE_RECORD_VERSION,
            "runtime_state": "idle",
            "binding": {
                "agent_runtime_id": runtime_id.0.clone(),
                "fence_token": 9,
                "runtime_generation": 5,
                "runtime_epoch_id": "epoch-5"
            },
            "current_run_id": null,
            "pre_run_phase": null,
            "unregister_progress": null
        }))
        .unwrap();
        store
            .inner
            .lock()
            .await
            .runtime_lifecycle
            .insert(runtime_id.0.clone(), raw.clone());

        let observed = store.observe_machine_lifecycle(&runtime_id).await.unwrap();
        let MachineLifecycleObservation::Malformed { version, .. } = observed else {
            panic!("structurally incomplete row must remain malformed evidence");
        };
        assert!(matches!(
            store
                .compare_and_swap_machine_lifecycle(
                    &runtime_id,
                    MachineLifecycleExpectedVersion::Version(version.clone()),
                    lifecycle_commit(&runtime_id, RuntimeState::Idle, 8, 5),
                )
                .await
                .expect_err("repair must not lower an independently readable fence"),
            RuntimeStoreError::MachineLifecycleRepairBlocked { .. }
        ));
        assert_eq!(
            store
                .load_machine_lifecycle_record(&runtime_id)
                .await
                .unwrap(),
            Some(raw.clone())
        );

        assert!(matches!(
            store
                .compare_and_swap_machine_lifecycle(
                    &runtime_id,
                    MachineLifecycleExpectedVersion::Version(version),
                    lifecycle_commit(&runtime_id, RuntimeState::Idle, 10, 6),
                )
                .await
                .expect_err("decodable fragments inside malformed bytes are not repair authority"),
            RuntimeStoreError::MachineLifecycleRepairBlocked { .. }
        ));
        assert_eq!(
            store
                .load_machine_lifecycle_record(&runtime_id)
                .await
                .unwrap(),
            Some(raw)
        );
    }

    #[tokio::test]
    async fn malformed_lifecycle_duplicate_highwater_keys_are_repair_blocked() {
        let store = InMemoryRuntimeStore::new();
        let runtime_id = LogicalRuntimeId::new("runtime-duplicate-lifecycle-fence");
        let raw = format!(
            r#"{{"record_version":4,"runtime_state":"idle","binding":{{"agent_runtime_id":"{}","fence_token":99,"fence_token":1,"runtime_generation":3,"runtime_epoch_id":"epoch-3"}},"current_run_id":null,"pre_run_phase":null,"supervisor_authority":{{"kind":"unbound_no_receipt"}},"unregister_progress":null}}"#,
            runtime_id.0
        )
        .into_bytes();
        store
            .inner
            .lock()
            .await
            .runtime_lifecycle
            .insert(runtime_id.0.clone(), raw.clone());
        let MachineLifecycleObservation::Malformed { version, .. } =
            store.observe_machine_lifecycle(&runtime_id).await.unwrap()
        else {
            panic!("duplicate high-water keys must classify as malformed");
        };

        assert!(matches!(
            store
                .compare_and_swap_machine_lifecycle(
                    &runtime_id,
                    MachineLifecycleExpectedVersion::Version(version),
                    lifecycle_commit(&runtime_id, RuntimeState::Idle, 2, 3),
                )
                .await
                .expect_err("ambiguous duplicate high-water must block repair"),
            RuntimeStoreError::MachineLifecycleRepairBlocked { .. }
        ));
        assert_eq!(
            store
                .load_machine_lifecycle_record(&runtime_id)
                .await
                .unwrap(),
            Some(raw)
        );
    }

    /// Replace one occurrence of `needle` so the fixture differs in content
    /// but not in serialized length.
    fn splice_bytes(bytes: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
        assert_eq!(needle.len(), replacement.len());
        let position = bytes
            .windows(needle.len())
            .position(|window| window == needle)
            .expect("fixture needle present");
        let mut out = bytes.to_vec();
        out[position..position + needle.len()].copy_from_slice(replacement);
        out
    }

    #[tokio::test]
    async fn commit_session_snapshot_growth_issues_distinct_store_authority() {
        let store = InMemoryRuntimeStore::new();
        let mut session = meerkat_core::Session::new();
        let rid = LogicalRuntimeId::for_session(session.id());
        session.push(meerkat_core::Message::User(
            meerkat_core::types::UserMessage::text("first turn".to_string()),
        ));
        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&session).unwrap().into(),
                },
            )
            .await
            .unwrap();
        let initial_authority = store
            .load_whole_blob_store_authority(&rid)
            .await
            .unwrap()
            .unwrap();

        session.push(meerkat_core::Message::User(
            meerkat_core::types::UserMessage::text("second turn grows the document".to_string()),
        ));
        let grown = serde_json::to_vec(&session).unwrap();
        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: grown.clone().into(),
                },
            )
            .await
            .unwrap();

        let grown_authority = store
            .load_whole_blob_store_authority(&rid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            grown_authority.store_revision(),
            initial_authority.store_revision() + 1
        );
        assert_ne!(
            grown_authority.blob_sha256(),
            initial_authority.blob_sha256()
        );
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(grown))
        );
    }

    #[tokio::test]
    async fn commit_session_snapshot_equal_length_different_bytes_issues_distinct_store_authority()
    {
        let store = InMemoryRuntimeStore::new();
        let mut session = meerkat_core::Session::new();
        let rid = LogicalRuntimeId::for_session(session.id());
        session.push(meerkat_core::Message::User(
            meerkat_core::types::UserMessage::text("probe".to_string()),
        ));
        session.set_metadata(
            "probe_slot",
            serde_json::Value::String("probe-fixture-aaaa".to_string()),
        );
        let first = serde_json::to_vec(&session).unwrap();
        let second = splice_bytes(&first, b"probe-fixture-aaaa", b"probe-fixture-bbbb");
        assert_eq!(first.len(), second.len());
        assert_ne!(first, second);

        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: first.into(),
                },
            )
            .await
            .unwrap();
        let first_authority = store
            .load_whole_blob_store_authority(&rid)
            .await
            .unwrap()
            .unwrap();
        store
            .commit_session_snapshot(
                &rid,
                SerializedSessionSnapshot {
                    session_snapshot: second.clone().into(),
                },
            )
            .await
            .unwrap();

        let second_authority = store
            .load_whole_blob_store_authority(&rid)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            second_authority.store_revision(),
            first_authority.store_revision() + 1
        );
        assert_ne!(
            second_authority.blob_sha256(),
            first_authority.blob_sha256()
        );
        assert_eq!(
            store.load_session_snapshot(&rid).await.unwrap(),
            Some(Arc::new(second)),
            "length-equal but different content must mint a distinct store-owned authority"
        );
    }

    // --- WholeBlob run re-base (unrun until the candidate's validation) -----

    fn rebase_assistant(text: &str) -> meerkat_core::types::Message {
        meerkat_core::types::Message::BlockAssistant(meerkat_core::types::BlockAssistantMessage {
            blocks: vec![meerkat_core::types::AssistantBlock::Text {
                text: text.to_string(),
                meta: None,
            }],
            stop_reason: Some(meerkat_core::types::StopReason::EndTurn),
            identity: meerkat_core::types::TranscriptMessageIdentity::default(),
            created_at: meerkat_core::types::message_timestamp_now(),
            assistant_message_id: None,
        })
    }

    fn rebase_with_cursor(
        mut session: meerkat_core::Session,
        run_id: &RunId,
        round: u64,
    ) -> meerkat_core::Session {
        session
            .set_run_cursor(&meerkat_core::SessionRunCursor::new(
                run_id.clone(),
                Vec::new(),
                round,
                meerkat_core::RunResumePoint::AwaitingModel,
            ))
            .unwrap();
        session
    }

    /// Compact the first two messages of `session` into one summary.
    fn rebase_compact(
        session: &meerkat_core::Session,
    ) -> (meerkat_core::Session, meerkat_core::TranscriptRewriteCommit) {
        let mut compacted = session.clone();
        let parent = compacted.transcript_revision().unwrap();
        let commit = compacted
            .commit_transcript_rewrite(
                meerkat_core::TranscriptRewriteSelection::MessageRange { start: 0, end: 2 },
                vec![meerkat_core::types::Message::User(
                    meerkat_core::types::UserMessage::compaction_summary("compacted context"),
                )],
                meerkat_core::TranscriptRewriteReason::new("compaction"),
                Some("rebase-test".to_string()),
                Some(parent),
            )
            .unwrap();
        (compacted, commit)
    }

    async fn rebase_committed_payload(
        store: &InMemoryRuntimeStore,
        runtime_id: &LogicalRuntimeId,
        session_id: &meerkat_core::types::SessionId,
    ) -> super::super::VerifiedCommittedWholeBlobPayload {
        let committed = store
            .load_committed_whole_blob_snapshot(runtime_id)
            .await
            .unwrap()
            .unwrap();
        super::super::VerifiedCommittedWholeBlobPayload::from_committed(session_id, committed)
            .unwrap()
    }

    /// A committed one-turn base, plus a run that appended a round after it
    /// and wrote that round as its first provisional tail.
    async fn rebase_run_with_tail(
        store: &InMemoryRuntimeStore,
    ) -> (
        LogicalRuntimeId,
        meerkat_core::Session,
        RunId,
        WholeBlobStoreAuthority,
        WholeBlobProvisionalTailAuthority,
    ) {
        let mut original = meerkat_core::Session::new();
        original.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("hello".to_string()),
        ));
        original.push(rebase_assistant("verbose answer"));
        let runtime_id = LogicalRuntimeId::for_session(original.id());
        store
            .commit_session_snapshot(
                &runtime_id,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&original).unwrap().into(),
                },
            )
            .await
            .unwrap();
        let base = rebase_committed_payload(store, &runtime_id, original.id())
            .await
            .store_authority()
            .clone();
        let run_id = RunId::new();
        let mut live = original;
        live.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("next question".to_string()),
        ));
        live.push(rebase_assistant("another verbose answer"));
        let live = rebase_with_cursor(live, &run_id, 0);
        let first = super::super::PreparedWholeBlobProvisionalTail::prepare_from_session(
            base.clone(),
            run_id.clone(),
            1,
            &live,
        )
        .unwrap();
        let tail = store
            .write_prepared_whole_blob_provisional_tail(&runtime_id, first)
            .await
            .unwrap();
        (runtime_id, live, run_id, base, tail)
    }

    /// A mid-run checkpoint receipt of `run_id`: the owner-contribution
    /// receipt of a steer delivered into the running turn.
    fn mid_run_checkpoint_receipt(run_id: &RunId, sequence: u64) -> RunBoundaryReceipt {
        RunBoundaryReceipt {
            run_id: run_id.clone(),
            boundary: RunApplyBoundary::RunCheckpoint,
            contributing_input_ids: Vec::new(),
            conversation_digest: None,
            message_count: 0,
            sequence,
            owner_contributions: vec!["live-delegation-steer:continuation-1".to_string()],
        }
    }

    /// A mid-run checkpoint request of `receipt` for `session_id`.
    fn run_checkpoint_request(
        receipt: RunBoundaryReceipt,
        session_id: &meerkat_core::types::SessionId,
    ) -> super::super::PreparedRuntimeSessionCommit {
        super::super::PreparedRuntimeSessionCommit::run_checkpoint(
            receipt,
            Vec::new(),
            session_id.clone(),
        )
        .expect("a mid-run checkpoint receipt")
    }

    /// An ordinary receipt-only success request of `receipt` for `session_id`.
    fn receipt_only_request(
        receipt: RunBoundaryReceipt,
        session_id: &meerkat_core::types::SessionId,
    ) -> super::super::PreparedRuntimeSessionCommit {
        super::super::PreparedRuntimeSessionCommit::success(
            None,
            receipt,
            Vec::new(),
            Some(session_id.clone()),
        )
    }

    /// Commit `request` beside the standing tail and expect the store to
    /// refuse it with nothing written: no receipt, the same tail.
    async fn assert_refused_beside_tail(
        store: &InMemoryRuntimeStore,
        runtime_id: &LogicalRuntimeId,
        tail: &WholeBlobProvisionalTailAuthority,
        request: super::super::PreparedRuntimeSessionCommit,
    ) {
        let receipt = request.receipt().cloned().expect("a receipt");
        let error = store
            .commit_prepared_session_boundary(runtime_id, request)
            .await
            .expect_err("this receipt-only boundary would bypass the candidate");
        assert!(
            matches!(
                error,
                RuntimeStoreError::SessionPersistenceAuthorityConflict { .. }
            ),
            "{error:?}"
        );
        assert_eq!(
            store
                .load_boundary_receipt(runtime_id, &receipt.run_id, receipt.sequence)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            store
                .load_whole_blob_provisional_tail(runtime_id)
                .await
                .unwrap()
                .map(|loaded| loaded.authority().clone())
                .as_ref(),
            Some(tail)
        );
    }

    /// A run's round commits leave its provisional tail standing until its
    /// terminal boundary, so every checkpoint receipt the run commits before
    /// that boundary commits beside the tail
    /// (`PreparedRuntimeSessionCommit::run_checkpoint`): the owner-contribution
    /// receipt of a steer delivered into the running turn, and the context
    /// receipt of a steer input the turn took. They commit receipt-only and
    /// leave the tail for the terminal promotion.
    #[tokio::test]
    async fn a_mid_run_receipt_commits_beside_its_runs_provisional_tail() {
        let store = InMemoryRuntimeStore::new();
        let (runtime_id, live, run_id, _base, tail) = rebase_run_with_tail(&store).await;
        let owner = mid_run_checkpoint_receipt(&run_id, 1);
        let mut input = mid_run_checkpoint_receipt(&run_id, 2);
        input.owner_contributions.clear();
        input.contributing_input_ids.push(InputId::new());
        for receipt in [owner, input] {
            assert_eq!(
                store
                    .commit_prepared_session_boundary(
                        &runtime_id,
                        run_checkpoint_request(receipt.clone(), live.id())
                    )
                    .await
                    .expect("a mid-run receipt commits beside its run's tail"),
                PreparedRuntimeSessionCommitResult::receipt_only(
                    RuntimeSessionPersistenceProfile::WholeBlobV1
                )
            );
            assert_eq!(
                store
                    .load_boundary_receipt(&runtime_id, &run_id, receipt.sequence)
                    .await
                    .unwrap(),
                Some(receipt)
            );
        }
        assert_eq!(
            store
                .load_whole_blob_provisional_tail(&runtime_id)
                .await
                .unwrap()
                .map(|loaded| loaded.authority().clone()),
            Some(tail),
            "the tail stands for the run's terminal promotion"
        );
    }

    /// The store admits a checkpoint beside a tail only for the tail's own
    /// run: a checkpoint receipt of any other run is refused with nothing
    /// written, whether or not that run ever committed here.
    #[tokio::test]
    async fn a_foreign_runs_checkpoint_never_commits_beside_a_tail() {
        let store = InMemoryRuntimeStore::new();
        let (runtime_id, live, _run_id, _base, tail) = rebase_run_with_tail(&store).await;
        let foreign = mid_run_checkpoint_receipt(&RunId::new(), 1);
        assert_refused_beside_tail(
            &store,
            &runtime_id,
            &tail,
            run_checkpoint_request(foreign, live.id()),
        )
        .await;
    }

    /// A receipt-only success (a run's end) never commits beside a standing
    /// tail, even with the run's own checkpoint-shaped receipt: it would end
    /// the run without promoting the candidate. A receipt that counts the
    /// transcript is no mid-run checkpoint.
    #[tokio::test]
    async fn a_receipt_only_success_never_commits_beside_a_tail() {
        let store = InMemoryRuntimeStore::new();
        let (runtime_id, live, run_id, _base, tail) = rebase_run_with_tail(&store).await;
        let mut terminal = mid_run_checkpoint_receipt(&run_id, 1);
        terminal.owner_contributions.clear();
        terminal.boundary = RunApplyBoundary::RunStart;
        terminal.conversation_digest = Some(live.transcript_content_digest().unwrap());
        terminal.message_count = live.messages().len();
        assert!(
            super::super::PreparedRuntimeSessionCommit::run_checkpoint(
                terminal.clone(),
                Vec::new(),
                live.id().clone(),
            )
            .is_err(),
            "a receipt that counts the transcript is no mid-run checkpoint"
        );
        for receipt in [terminal, mid_run_checkpoint_receipt(&run_id, 1)] {
            assert_refused_beside_tail(
                &store,
                &runtime_id,
                &tail,
                receipt_only_request(receipt, live.id()),
            )
            .await;
        }
    }

    /// A receipt-only request carries no session document that binds the
    /// runtime, so the session key it names must own the runtime (the SQLite
    /// store's rule): a receipt-only success or a run checkpoint naming
    /// another session's key is refused, and neither its receipt nor its
    /// input row is written. The owner's own key commits the same request.
    #[tokio::test]
    async fn a_receipt_only_request_for_a_runtime_its_session_key_does_not_own_writes_nothing() {
        let store = InMemoryRuntimeStore::new();
        let mut owner = meerkat_core::Session::new();
        owner.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("the owner's session".to_string()),
        ));
        let runtime_id = LogicalRuntimeId::for_session(owner.id());
        store
            .commit_session_snapshot(
                &runtime_id,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&owner).unwrap().into(),
                },
            )
            .await
            .unwrap();
        let stranger = meerkat_core::types::SessionId::new();
        let run_id = RunId::new();
        let input = InputStatePersistenceRecord::from_machine_snapshot(
            StoredInputState::new_accepted(InputId::new()),
        )
        .expect("machine snapshot");
        let receipt_only = |key: &meerkat_core::types::SessionId| {
            super::super::PreparedRuntimeSessionCommit::success(
                None,
                mid_run_checkpoint_receipt(&run_id, 1),
                vec![input.clone()],
                Some(key.clone()),
            )
        };
        let run_checkpoint = |key: &meerkat_core::types::SessionId| {
            super::super::PreparedRuntimeSessionCommit::run_checkpoint(
                mid_run_checkpoint_receipt(&run_id, 1),
                vec![input.clone()],
                key.clone(),
            )
            .expect("a mid-run checkpoint receipt")
        };
        for request in [receipt_only(&stranger), run_checkpoint(&stranger)] {
            let error = store
                .commit_prepared_session_boundary(&runtime_id, request)
                .await
                .expect_err("a session key that does not own the runtime is refused");
            assert!(
                matches!(
                    error,
                    RuntimeStoreError::SessionPersistenceAuthorityConflict { .. }
                ),
                "{error:?}"
            );
            assert_eq!(
                store
                    .load_boundary_receipt(&runtime_id, &run_id, 1)
                    .await
                    .unwrap(),
                None
            );
            assert!(
                store
                    .load_input_states(&runtime_id)
                    .await
                    .unwrap()
                    .is_empty(),
                "no input row is written"
            );
        }
        store
            .commit_prepared_session_boundary(&runtime_id, receipt_only(owner.id()))
            .await
            .expect("the owner's key commits the same request");
        assert!(
            store
                .load_boundary_receipt(&runtime_id, &run_id, 1)
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(store.load_input_states(&runtime_id).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_run_rebase_commits_the_compacted_base_and_restarts_the_tail_together() {
        let store = InMemoryRuntimeStore::new();
        let (runtime_id, live, run_id, base, first_tail) = rebase_run_with_tail(&store).await;
        // The compaction rewrites rows the run appended after the committed
        // base: the rewrite proof binds rewrite occurrences only.
        let (compacted, commit) = rebase_compact(&live);
        let payload = rebase_committed_payload(&store, &runtime_id, live.id()).await;
        let rebase = super::super::PreparedWholeBlobRunRebase::prepare(
            payload,
            Some(first_tail.clone()),
            run_id.clone(),
            compacted.clone(),
            std::slice::from_ref(&commit),
        )
        .unwrap();
        // The rewrite proof alone cannot advance the base under a tail.
        // The atomic rebase below must still find both exact predecessors.
        assert!(matches!(
            store
                .commit_prepared_whole_blob_rewrite_boundary(
                    &runtime_id,
                    rebase.rewrite().store_parts()
                )
                .await,
            Err(RuntimeStoreError::SessionPersistenceAuthorityConflict { .. })
        ));
        let outcome = store
            .commit_prepared_whole_blob_run_rebase(&runtime_id, rebase.store_parts())
            .await
            .unwrap();
        let super::super::WholeBlobRunRebaseOutcome::Applied { committed, tail } = outcome else {
            unreachable!("the re-base applies");
        };
        assert_eq!(committed.store_revision(), base.store_revision() + 1);
        assert_eq!(tail.base_store_revision(), committed.store_revision());
        assert_eq!(tail.base_blob_sha256(), committed.blob_sha256());
        assert_eq!(tail.run_id(), &run_id);
        assert_eq!(tail.candidate_sequence(), 1);
        // An exact retry is read-only even with the restarted tail.
        assert_eq!(
            store
                .commit_prepared_whole_blob_rewrite_boundary(
                    &runtime_id,
                    rebase.rewrite().store_parts()
                )
                .await
                .unwrap(),
            committed
        );
        // The committed body carries no cursor; the tail's candidate does.
        let stored = store
            .load_committed_whole_blob_snapshot(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.authority(), &committed);
        assert!(stored.session().try_run_cursor().unwrap().is_none());
        assert_eq!(
            stored.session().transcript_revision().unwrap(),
            commit.revision
        );
        let loaded = store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(loaded.authority(), &tail);
        let candidate =
            meerkat_core::Session::from_persisted_bytes(loaded.candidate_bytes()).unwrap();
        assert_eq!(
            candidate
                .try_run_cursor()
                .unwrap()
                .map(|cursor| cursor.run_id),
            Some(run_id.clone())
        );
        // An exact replay answers the same pair and writes nothing.
        let replay = store
            .commit_prepared_whole_blob_run_rebase(&runtime_id, rebase.store_parts())
            .await
            .unwrap();
        assert_eq!(
            replay,
            super::super::WholeBlobRunRebaseOutcome::Applied {
                committed: committed.clone(),
                tail: tail.clone(),
            }
        );
        // The next round commit is a strict continuation of the new base.
        let mut next = compacted;
        next.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("after the compaction".to_string()),
        ));
        let next = rebase_with_cursor(next, &run_id, 1);
        let second = super::super::PreparedWholeBlobProvisionalTail::prepare_from_session(
            committed.clone(),
            run_id.clone(),
            2,
            &next,
        )
        .unwrap();
        let second_tail = store
            .write_prepared_whole_blob_provisional_tail(&runtime_id, second)
            .await
            .unwrap();
        assert_eq!(
            second_tail.base_store_revision(),
            committed.store_revision()
        );
        assert_eq!(second_tail.candidate_sequence(), 2);
        assert_ne!(
            first_tail.base_store_revision(),
            second_tail.base_store_revision()
        );
    }

    #[tokio::test]
    async fn a_closing_save_rebases_one_cursorless_document_as_base_and_tail() {
        let store = InMemoryRuntimeStore::new();
        let (runtime_id, live, run_id, base, first_tail) = rebase_run_with_tail(&store).await;
        // The run's last rewrite has no round commit after it: its closing
        // save carries no cursor.
        let (mut compacted, commit) = rebase_compact(&live);
        compacted.clear_run_cursor();
        // A cursor for another run is still refused.
        let foreign = rebase_with_cursor(compacted.clone(), &RunId::new(), 0);
        let payload = rebase_committed_payload(&store, &runtime_id, live.id()).await;
        assert!(
            super::super::PreparedWholeBlobRunRebase::prepare(
                payload,
                Some(first_tail.clone()),
                run_id.clone(),
                foreign,
                std::slice::from_ref(&commit),
            )
            .is_err()
        );
        let payload = rebase_committed_payload(&store, &runtime_id, live.id()).await;
        let rebase = super::super::PreparedWholeBlobRunRebase::prepare(
            payload,
            Some(first_tail),
            run_id.clone(),
            compacted,
            std::slice::from_ref(&commit),
        )
        .unwrap();
        let outcome = store
            .commit_prepared_whole_blob_run_rebase(&runtime_id, rebase.store_parts())
            .await
            .unwrap();
        let super::super::WholeBlobRunRebaseOutcome::Applied { committed, tail } = outcome else {
            unreachable!("the closing save re-bases");
        };
        assert_eq!(committed.store_revision(), base.store_revision() + 1);
        assert_eq!(tail.run_id(), &run_id);
        assert_eq!(tail.candidate_sequence(), 1);
        // One document: the tail's candidate is its base.
        assert_eq!(tail.base_blob_sha256(), committed.blob_sha256());
        assert_eq!(tail.candidate_blob_sha256(), committed.blob_sha256());
        let loaded = store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        let candidate =
            meerkat_core::Session::from_persisted_bytes(loaded.candidate_bytes()).unwrap();
        assert!(candidate.try_run_cursor().unwrap().is_none());
    }

    #[tokio::test]
    async fn a_single_turn_closing_save_rebases_without_an_earlier_tail() {
        let store = InMemoryRuntimeStore::new();
        // A committed base and a single-turn run whose one boundary compacts:
        // it wrote no round commit, so there is no tail before its closing
        // save.
        let mut original = meerkat_core::Session::new();
        original.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("hello".to_string()),
        ));
        original.push(rebase_assistant("verbose answer"));
        let runtime_id = LogicalRuntimeId::for_session(original.id());
        store
            .commit_session_snapshot(
                &runtime_id,
                SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&original).unwrap().into(),
                },
            )
            .await
            .unwrap();
        let base = rebase_committed_payload(&store, &runtime_id, original.id())
            .await
            .store_authority()
            .clone();
        let run_id = RunId::new();
        let mut live = original;
        live.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("one long question".to_string()),
        ));
        live.push(rebase_assistant("the run's only answer"));
        let (compacted, commit) = rebase_compact(&live);
        assert!(compacted.try_run_cursor().unwrap().is_none());
        let payload = rebase_committed_payload(&store, &runtime_id, live.id()).await;
        let rebase = super::super::PreparedWholeBlobRunRebase::prepare(
            payload,
            None,
            run_id.clone(),
            compacted.clone(),
            std::slice::from_ref(&commit),
        )
        .unwrap();
        let outcome = store
            .commit_prepared_whole_blob_run_rebase(&runtime_id, rebase.store_parts())
            .await
            .unwrap();
        let super::super::WholeBlobRunRebaseOutcome::Applied { committed, tail } = outcome else {
            unreachable!("the closing save re-bases on a fresh base");
        };
        assert_eq!(committed.store_revision(), base.store_revision() + 1);
        assert_eq!(tail.run_id(), &run_id);
        assert_eq!(tail.candidate_sequence(), 1);
        assert_eq!(tail.base_blob_sha256(), committed.blob_sha256());
        assert_eq!(tail.candidate_blob_sha256(), committed.blob_sha256());
        let stored = store
            .load_committed_whole_blob_snapshot(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.session().messages(), compacted.messages());
        let loaded = store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(loaded.authority(), &tail);
        // An exact replay answers the same pair.
        assert_eq!(
            store
                .commit_prepared_whole_blob_run_rebase(&runtime_id, rebase.store_parts())
                .await
                .unwrap(),
            super::super::WholeBlobRunRebaseOutcome::Applied { committed, tail }
        );
    }

    #[tokio::test]
    async fn a_run_rebase_is_stale_once_another_writer_moved_the_tail() {
        let store = InMemoryRuntimeStore::new();
        let (runtime_id, live, run_id, base, first_tail) = rebase_run_with_tail(&store).await;
        let (compacted, commit) = rebase_compact(&live);
        let payload = rebase_committed_payload(&store, &runtime_id, live.id()).await;
        let rebase = super::super::PreparedWholeBlobRunRebase::prepare(
            payload,
            Some(first_tail),
            run_id.clone(),
            compacted.clone(),
            std::slice::from_ref(&commit),
        )
        .unwrap();
        // Another writer advances the tail before the re-base lands.
        let mut moved = live.clone();
        moved.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("a racing round".to_string()),
        ));
        let moved = rebase_with_cursor(moved, &run_id, 1);
        let racing = super::super::PreparedWholeBlobProvisionalTail::prepare_from_session(
            base.clone(),
            run_id.clone(),
            2,
            &moved,
        )
        .unwrap();
        let racing_tail = store
            .write_prepared_whole_blob_provisional_tail(&runtime_id, racing)
            .await
            .unwrap();
        let outcome = store
            .commit_prepared_whole_blob_run_rebase(&runtime_id, rebase.store_parts())
            .await
            .unwrap();
        assert_eq!(outcome, super::super::WholeBlobRunRebaseOutcome::Stale);
        // Nothing was written: the base and the racing tail stand.
        let current = store
            .load_whole_blob_store_authority(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current, base);
        let loaded = store
            .load_whole_blob_provisional_tail(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(loaded.authority(), &racing_tail);
        // A re-base that expects no tail while one exists is stale too.
        let payload = rebase_committed_payload(&store, &runtime_id, live.id()).await;
        let expects_none = super::super::PreparedWholeBlobRunRebase::prepare(
            payload,
            None,
            run_id,
            compacted,
            std::slice::from_ref(&commit),
        )
        .unwrap();
        assert_eq!(
            store
                .commit_prepared_whole_blob_run_rebase(&runtime_id, expects_none.store_parts())
                .await
                .unwrap(),
            super::super::WholeBlobRunRebaseOutcome::Stale
        );
    }

    #[tokio::test]
    async fn a_refused_run_rebase_leaves_the_base_and_the_tail_untouched() {
        let store = InMemoryRuntimeStore::new();
        // A session whose compaction intent already went through a boundary
        // and was finalized.
        let (session, intent) = session_with_compaction_intent();
        let runtime_id = LogicalRuntimeId::for_session(session.id());
        store
            .atomic_apply(
                &runtime_id,
                Some(SerializedSessionSnapshot {
                    session_snapshot: serde_json::to_vec(&session).unwrap().into(),
                }),
                make_receipt(RunId::new(), 0),
                vec![],
                Some(session.id().clone()),
            )
            .await
            .unwrap();
        store
            .mark_compaction_projection_finalized(&runtime_id, &intent.projection)
            .await
            .unwrap();
        let payload = rebase_committed_payload(&store, &runtime_id, session.id()).await;
        let base = payload.store_authority().clone();
        // A run whose live document still carries that finalized intent
        // compacts again; its re-base must refuse after the CAS matched.
        let run_id = RunId::new();
        let mut live = session.clone();
        live.push(rebase_assistant("a verbose answer"));
        live.push(meerkat_core::types::Message::User(
            meerkat_core::types::UserMessage::text("one more".to_string()),
        ));
        let live = rebase_with_cursor(live, &run_id, 0);
        let (compacted, commit) = rebase_compact(&live);
        let rebase = super::super::PreparedWholeBlobRunRebase::prepare(
            payload,
            None,
            run_id,
            compacted,
            std::slice::from_ref(&commit),
        );
        // The proof itself may refuse first; either way nothing may land.
        if let Ok(rebase) = rebase {
            let outcome = store
                .commit_prepared_whole_blob_run_rebase(&runtime_id, rebase.store_parts())
                .await;
            assert!(outcome.is_err(), "a finalized intent refuses the re-base");
        }
        let current = store
            .load_whole_blob_store_authority(&runtime_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(current, base, "never a committed re-base without its tail");
        assert!(
            store
                .load_whole_blob_provisional_tail(&runtime_id)
                .await
                .unwrap()
                .is_none()
        );
    }
}
