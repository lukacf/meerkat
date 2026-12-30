//! In-memory store implementations.

use super::forked_participant::{
    ForkedParticipantRecord, ForkedParticipantStore, forked_participant_exact_reference,
};
use super::private::{
    self, MobDefinitionEpochAppendOutcome, MobDefinitionEpochPersistenceAuthority,
};
use super::realm_profile::{RealmProfileStore, StoredRealmProfile};
use super::temporary_council::{TemporaryCouncilRecord, TemporaryCouncilStore};
use super::{
    BeginPlacedSpawnResult, CommitPlacedSpawnResult, DeletePlacedSpawnResult,
    ExternalBindingOverlayRecord, IdentityMemberEventCommitOutcome,
    IdentityMemberTargetObservation, IdentityWiringEventCommitOutcome,
    IdentityWiringTargetObservation, MobCreationRecord, MobEventStore,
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
    SupervisorAuthorityRecord, SystemMobIdentityStoreClock, append_creation_in_memory,
    assign_legacy_incarnation_in_memory, current_definition_authority,
    external_delivery_repair_now_ms, finalize_creation_in_memory, identity_member_target_state,
    identity_structural_projection_is_anchor, identity_wiring_target_state,
    next_external_delivery_repair_state, refuse_raw_creation_over_record,
    step_failed_event_identity, terminal_event_identity, validate_external_delivery_terminal,
    validate_identity_member_commit_authority, validate_identity_wiring_commit_authority,
    validate_initial_mob_created_events, validate_mob_event_write_authority,
};
#[cfg(feature = "runtime-adapter")]
use super::{
    identity_runtime_fence_error, validate_identity_runtime_target_binding,
    validate_identity_runtime_write_authority,
};
use crate::definition::MobDefinition;
use crate::event::{
    MobEvent, MobEventKind, MobJournal, MobJournalRecord, NewMobEvent, NewMobJournalRecord,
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
    IdentityIntentMutationReceipt, IdentityIntentRecord, IdentityLeaseClaim,
    IdentityLeaseClaimOutcome, IdentityLeaseRecord, IdentityOperationKind,
    IdentityOperationReceipt, IdentityOperationReceiptInsertOutcome,
    IdentityOperationReceiptPayload, IdentityOperationSlot, IdentityOperationSubject,
    IdentityRetirementPlan, IdentityStoredObservation, MemberToolCommitOutcome,
    ResolveIdentityConvergenceBlock, prepare_identity_convergence_resolution,
    prepare_member_tool_intent_mutation,
};
use crate::ids::{
    AgentIdentity, FlowId, FrameId, Generation, LoopId, LoopInstanceId, MobId, RunId, StepId,
};
use crate::machines::mob_machine as mob_dsl;
use crate::profile::Profile;
use crate::run::flow_run;
use crate::run::{
    FailureLedgerEntry, FlowAuthorityInputRecord, FrameSnapshot, LoopIterationLedgerEntry,
    LoopSnapshot, MobRun, MobRunProvenanceAuthority, MobRunRemoteTurnIntent,
    MobRunRemoteTurnReceipt, MobRunStatus, StepLedgerEntry, mob_machine_run_status_is_terminal,
};
use crate::temporary_council::TemporaryCouncilId;
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use meerkat_core::SessionId;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
#[cfg(any(test, feature = "test-support"))]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tokio::sync::{RwLock, broadcast};

const EVENT_SUBSCRIPTION_CHANNEL_CAPACITY: usize = 4096;

fn append_flow_authority_inputs(
    run: &mut MobRun,
    authority_inputs: Vec<mob_dsl::MobMachineInput>,
) -> Result<(), MobStoreError> {
    run.append_flow_authority_inputs(authority_inputs)
        .map_err(|error| MobStoreError::Internal(error.to_string()))?;
    validate_authorized_run_projection(run)
}

fn validate_authorized_run_projection(run: &MobRun) -> Result<(), MobStoreError> {
    run.validate_flow_authority_projection()
        .map_err(|error| MobStoreError::Internal(error.to_string()))
}

fn validate_flow_authority_inputs(
    run_id: &RunId,
    authority_inputs: &[mob_dsl::MobMachineInput],
) -> Result<(), MobStoreError> {
    if authority_inputs.is_empty() {
        return Err(MobStoreError::Internal(format!(
            "run '{run_id}' store mutation missing MobMachine authority input"
        )));
    }
    for input in authority_inputs.iter().cloned() {
        FlowAuthorityInputRecord::from_machine_input(input)
            .map_err(|error| MobStoreError::Internal(error.to_string()))?;
    }
    Ok(())
}

fn apply_flow_authority_update<F>(
    run: &MobRun,
    authority_inputs: Vec<mob_dsl::MobMachineInput>,
    update: F,
) -> Result<MobRun, MobStoreError>
where
    F: FnOnce(&mut MobRun) -> Result<(), MobStoreError>,
{
    validate_flow_authority_inputs(&run.run_id, &authority_inputs)?;
    let mut next_run = run.clone();
    update(&mut next_run)?;
    append_flow_authority_inputs(&mut next_run, authority_inputs)?;
    Ok(next_run)
}

/// In-memory event store for tests and ephemeral mobs.
#[derive(Debug)]
pub struct InMemoryMobEventStore {
    pub(super) aggregate: Arc<RwLock<InMemoryMobAggregateState>>,
    event_tx: broadcast::Sender<MobEvent>,
    definition_resume_gate: Arc<RwLock<()>>,
    #[cfg(any(test, feature = "test-support"))]
    fail_clear: AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    fail_member_retired_appends: AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    fail_next_members_unwired_after_append: AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    fail_next_members_unwired_before_append: AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    reconciliation_latest_cursor_failures_to_arm: AtomicU64,
    #[cfg(any(test, feature = "test-support"))]
    reconciliation_poll_failures_to_arm: AtomicU64,
    #[cfg(any(test, feature = "test-support"))]
    active_reconciliation_latest_cursor_failures: AtomicU64,
    #[cfg(any(test, feature = "test-support"))]
    active_reconciliation_poll_failures: AtomicU64,
    /// While set, a read of the journal by cursor answers an error.
    #[cfg(any(test, feature = "test-support"))]
    fail_reads_by_cursor: AtomicBool,
    /// While set, a read of the journal's latest cursor answers an error.
    #[cfg(any(test, feature = "test-support"))]
    fail_latest_cursor_reads: AtomicBool,
    /// Parks the next `append` after its cursor is assigned and before its
    /// broadcast: (entered, release).
    #[cfg(test)]
    broadcast_gate: std::sync::Mutex<Option<BroadcastTestGate>>,
    /// Refuses the next append of a terminal flow event.
    #[cfg(any(test, feature = "test-support"))]
    fail_next_terminal_append: AtomicBool,
    /// Refuses the next append of this member's `MemberRetirementStarted`.
    #[cfg(any(test, feature = "test-support"))]
    fail_next_retirement_started_append_of: std::sync::Mutex<Option<AgentIdentity>>,
}

#[cfg(test)]
type BroadcastTestGate = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[cfg(test)]
impl InMemoryMobEventStore {
    /// Park the next `append` between its cursor assignment and its
    /// broadcast. Returns the entered signal and the release sender.
    fn arm_broadcast_test_gate(
        &self,
    ) -> (
        tokio::sync::oneshot::Receiver<()>,
        tokio::sync::oneshot::Sender<()>,
    ) {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        *self
            .broadcast_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((entered_tx, release_rx));
        (entered_rx, release_tx)
    }

    /// Refuse the next append of a terminal flow event.
    pub(crate) fn fail_next_terminal_append(&self) {
        self.fail_next_terminal_append
            .store(true, Ordering::Relaxed);
    }

    async fn pass_broadcast_test_gate(&self) {
        let gate = self
            .broadcast_gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((entered, release)) = gate {
            let _ = entered.send(());
            let _ = release.await;
        }
    }

    /// A handle on this store's event log.
    pub(crate) fn event_log_for_test(&self) -> InMemoryEventLogForTest {
        InMemoryEventLogForTest(Arc::clone(&self.aggregate))
    }
}

/// Test builds only: a handle on an in-memory store's event log, for rows
/// that need a stored row as an older build wrote it.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct InMemoryEventLogForTest(Arc<RwLock<InMemoryMobAggregateState>>);

#[cfg(test)]
impl InMemoryEventLogForTest {
    /// Drop the internal dispatch admission lineage marker from every stored
    /// `MemberSpawned` row of `identity`, so each reads back as a row written
    /// before spawn rows recorded it. Answers how many rows carried it.
    pub(crate) async fn strip_dispatch_admission_lineage(&self, identity: &AgentIdentity) -> usize {
        let mut aggregate = self.0.write().await;
        let mut stripped = 0;
        for event in &mut aggregate.events {
            if let MobEventKind::MemberSpawned(spawned) = &mut event.kind
                && spawned.agent_identity == *identity
                && spawned.dispatch_admission_lineage
            {
                spawned.dispatch_admission_lineage = false;
                stripped += 1;
            }
        }
        stripped
    }
}

impl Default for InMemoryMobEventStore {
    fn default() -> Self {
        let (event_tx, _event_rx) = broadcast::channel(EVENT_SUBSCRIPTION_CHANNEL_CAPACITY);
        Self {
            aggregate: Arc::new(RwLock::new(InMemoryMobAggregateState::default())),
            event_tx,
            definition_resume_gate: Arc::new(RwLock::new(())),
            #[cfg(any(test, feature = "test-support"))]
            fail_clear: AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            fail_member_retired_appends: AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            fail_next_members_unwired_after_append: AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            fail_next_members_unwired_before_append: AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            reconciliation_latest_cursor_failures_to_arm: AtomicU64::new(0),
            #[cfg(any(test, feature = "test-support"))]
            reconciliation_poll_failures_to_arm: AtomicU64::new(0),
            #[cfg(any(test, feature = "test-support"))]
            active_reconciliation_latest_cursor_failures: AtomicU64::new(0),
            #[cfg(any(test, feature = "test-support"))]
            active_reconciliation_poll_failures: AtomicU64::new(0),
            #[cfg(any(test, feature = "test-support"))]
            fail_reads_by_cursor: AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            fail_latest_cursor_reads: AtomicBool::new(false),
            #[cfg(test)]
            broadcast_gate: std::sync::Mutex::new(None),
            #[cfg(any(test, feature = "test-support"))]
            fail_next_terminal_append: AtomicBool::new(false),
            #[cfg(any(test, feature = "test-support"))]
            fail_next_retirement_started_append_of: std::sync::Mutex::new(None),
        }
    }
}

impl InMemoryMobEventStore {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_clear_until_allowed(&self) {
        self.fail_clear.store(true, Ordering::Relaxed);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn allow_clear(&self) {
        self.fail_clear.store(false, Ordering::Relaxed);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_member_retired_appends(&self) {
        self.fail_member_retired_appends
            .store(true, Ordering::Relaxed);
    }

    /// Refuse the next append of `agent_identity`'s `MemberRetirementStarted`,
    /// once.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_next_retirement_started_append_of(&self, agent_identity: &AgentIdentity) {
        *self
            .fail_next_retirement_started_append_of
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(agent_identity.clone());
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_next_members_unwired_after_append(&self) {
        self.fail_next_members_unwired_after_append
            .store(true, Ordering::Relaxed);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_next_members_unwired_before_append(&self) {
        self.fail_next_members_unwired_before_append
            .store(true, Ordering::Relaxed);
    }

    /// Arm failures only after the next fault-injected MembersUnwired append
    /// error. The operation's pre-mutation cursor-floor read remains healthy;
    /// only the exact post-error reconciliation is affected.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_reconciliation_latest_cursor_reads_after_next_members_unwired_error(
        &self,
        failures: u64,
    ) {
        self.reconciliation_latest_cursor_failures_to_arm
            .store(failures, Ordering::Relaxed);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_reconciliation_poll_reads_after_next_members_unwired_error(&self, failures: u64) {
        self.reconciliation_poll_failures_to_arm
            .store(failures, Ordering::Relaxed);
    }

    /// While `fail` is set, a read of the journal by cursor answers an
    /// error. The journal's other reads and its appends are not touched.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_reads_by_cursor(&self, fail: bool) {
        self.fail_reads_by_cursor.store(fail, Ordering::Relaxed);
    }

    /// While `fail` is set, a read of the journal's latest cursor answers an
    /// error. The journal's other reads and its appends are not touched.
    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_latest_cursor_reads(&self, fail: bool) {
        self.fail_latest_cursor_reads.store(fail, Ordering::Relaxed);
    }

    #[cfg(any(test, feature = "test-support"))]
    fn arm_members_unwired_reconciliation_read_failures(&self) {
        self.active_reconciliation_latest_cursor_failures.store(
            self.reconciliation_latest_cursor_failures_to_arm
                .swap(0, Ordering::Relaxed),
            Ordering::Relaxed,
        );
        self.active_reconciliation_poll_failures.store(
            self.reconciliation_poll_failures_to_arm
                .swap(0, Ordering::Relaxed),
            Ordering::Relaxed,
        );
    }

    #[cfg(any(test, feature = "test-support"))]
    fn consume_read_failure(counter: &AtomicU64) -> bool {
        counter
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |remaining| {
                if remaining > 0 {
                    Some(remaining - 1)
                } else {
                    None
                }
            })
            .is_ok()
    }

    #[cfg(any(test, feature = "test-support"))]
    fn forced_append_error(&self, event: &NewMobEvent) -> Option<MobStoreError> {
        if terminal_event_identity(&event.kind).is_some()
            && self
                .fail_next_terminal_append
                .swap(false, Ordering::Relaxed)
        {
            return Some(MobStoreError::Internal(
                "forced mob event store terminal append failure".to_string(),
            ));
        }
        if let MobEventKind::MemberRetirementStarted { agent_identity, .. } = &event.kind {
            let mut armed = self
                .fail_next_retirement_started_append_of
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if armed.as_ref() == Some(agent_identity) {
                *armed = None;
                return Some(MobStoreError::Internal(
                    "forced mob event store member retirement started append failure".to_string(),
                ));
            }
        }
        if self.fail_member_retired_appends.load(Ordering::Relaxed)
            && matches!(event.kind, MobEventKind::MemberRetired { .. })
        {
            Some(MobStoreError::Internal(
                "forced mob event store member retired append failure".to_string(),
            ))
        } else {
            None
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl private::MobEventStoreSealed for InMemoryMobEventStore {
    fn definition_resume_gate(&self) -> Arc<RwLock<()>> {
        Arc::clone(&self.definition_resume_gate)
    }

    async fn append_definition_epoch(
        &self,
        event: NewMobEvent,
        authority: &MobDefinitionEpochPersistenceAuthority,
    ) -> Result<MobDefinitionEpochAppendOutcome, MobStoreError> {
        authority.verify_event(&event)?;
        let mut aggregate = self.aggregate.write().await;
        let event_head_cursor = aggregate
            .events
            .iter()
            .filter(|existing| existing.mob_id == event.mob_id)
            .map(|existing| existing.cursor)
            .max()
            .unwrap_or(0);
        if event_head_cursor != authority.event_head_cursor {
            return Err(MobStoreError::DefinitionEpochEventHeadConflict {
                mob_id: event.mob_id,
                expected: authority.event_head_cursor,
                actual: event_head_cursor,
            });
        }
        let current = current_definition_authority(&aggregate.events, &event.mob_id)?;
        let current_epoch = current.as_ref().map_or(0, |(_, epoch)| *epoch);
        if current_epoch == authority.epoch {
            let existing = aggregate
                .events
                .iter()
                .rev()
                .find(|existing| {
                    existing.mob_id == event.mob_id && existing.kind == event.kind
                })
                .cloned()
                .ok_or_else(|| {
                    MobStoreError::CasConflict(format!(
                        "mob '{}' definition epoch {} is already committed with different authority",
                        event.mob_id, authority.epoch
                    ))
                })?;
            return Ok(MobDefinitionEpochAppendOutcome::AlreadyCommitted(existing));
        }
        if current_epoch != authority.previous_epoch {
            return Err(MobStoreError::SpecRevisionConflict {
                mob_id: event.mob_id,
                expected: Some(authority.previous_epoch),
                actual: current_epoch,
            });
        }
        let record_head = aggregate.record_head();
        let events = &mut aggregate.events;
        let cursor = next_journal_cursor(events, record_head);
        let stored = MobEvent {
            cursor,
            timestamp: event.timestamp.unwrap_or_else(Utc::now),
            mob_id: event.mob_id,
            kind: event.kind,
        };
        events.push(stored.clone());
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        let _ = self.event_tx.send(stored.clone());
        drop(aggregate);
        Ok(MobDefinitionEpochAppendOutcome::Appended(stored))
    }

    async fn creation_record(&self) -> Result<Option<MobCreationRecord>, MobStoreError> {
        Ok(self.aggregate.read().await.creation.clone())
    }

    async fn append_creation(
        &self,
        event: NewMobEvent,
        owner_binding: Option<NewMobEvent>,
        incarnation: meerkat_core::service::MobIncarnationId,
        provenance: &crate::MobProvenance,
    ) -> Result<MobEvent, MobStoreError> {
        let mut aggregate = self.aggregate.write().await;
        let aggregate = &mut *aggregate;
        let record_head = aggregate.record_head();
        let (stored, bound) = append_creation_in_memory(
            &mut aggregate.events,
            &mut aggregate.creation,
            event,
            owner_binding,
            record_head,
            incarnation,
            provenance,
        )?;
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        let _ = self.event_tx.send(stored.clone());
        if let Some(bound) = bound {
            let _ = self.event_tx.send(bound);
        }
        Ok(stored)
    }

    async fn assign_legacy_incarnation(
        &self,
        mob_id: &MobId,
        incarnation: meerkat_core::service::MobIncarnationId,
    ) -> Result<MobCreationRecord, MobStoreError> {
        let mut aggregate = self.aggregate.write().await;
        let aggregate = &mut *aggregate;
        assign_legacy_incarnation_in_memory(
            &aggregate.events,
            &mut aggregate.creation,
            mob_id,
            incarnation,
        )
    }
}

pub(super) type ExternalBindingOverlayMap = BTreeMap<
    (MobId, crate::ids::AgentIdentity, crate::ids::Generation),
    ExternalBindingOverlayRecord,
>;

pub(super) type MemberOperatorRequestMap =
    BTreeMap<(MobId, MobMemberOperatorRequestKey), MobMemberOperatorRequestRecord>;

/// An intents-table row this build cannot decode, kept as stored: it reads
/// unreadable for its identity alone, and a host store writes it back
/// untouched on every rewrite of the group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RawIntentRow {
    /// The row as the backing store holds it.
    pub(super) stored: Vec<u8>,
    /// Whether the row is of schema version 2 or later (a created entry's,
    /// or a later build's): the created identity scan reports it, never the
    /// intent scan.
    pub(super) created_domain: bool,
    /// Why this build cannot read it.
    pub(super) detail: String,
}

impl RawIntentRow {
    fn evidence_digest(&self) -> String {
        format!("sha256:{:x}", Sha256::digest(&self.stored))
    }

    /// The row as the intent readers observe it.
    fn intent_observation<T>(&self) -> IdentityStoredObservation<T> {
        if self.created_domain {
            IdentityStoredObservation::Unsupported {
                evidence_digest: self.evidence_digest(),
                detail: self.detail.clone(),
            }
        } else {
            IdentityStoredObservation::Malformed {
                evidence_digest: self.evidence_digest(),
                detail: self.detail.clone(),
            }
        }
    }
}

/// How the intent readers observe a created identity entry's row: it is no
/// host-adopted identity intent.
fn created_row_intent_observation<T>(
    record: &crate::identity::CreatedIdentityRecord,
) -> Result<IdentityStoredObservation<T>, MobStoreError> {
    Ok(IdentityStoredObservation::Unsupported {
        evidence_digest: identity_evidence_digest(record)?,
        detail: format!(
            "the identity's row is a created identity entry's (schema version {}), not an \
             identity intent",
            record.schema_version
        ),
    })
}

#[derive(Debug, Clone, Default)]
pub(super) struct IdentityAuthorityState {
    pub(super) intents: BTreeMap<(MobId, AgentIdentity), IdentityIntentRecord>,
    /// Created identity entries' rows (schema version 2): the intents table's
    /// other rows, which MobMachine recovers at boot and no intent reader
    /// takes for an identity intent.
    pub(super) created: BTreeMap<(MobId, AgentIdentity), crate::identity::CreatedIdentityRecord>,
    /// Intents-table rows this build cannot decode, by identity.
    pub(super) unreadable_intents: BTreeMap<(MobId, AgentIdentity), RawIntentRow>,
    pub(super) leases: BTreeMap<(MobId, AgentIdentity), IdentityLeaseRecord>,
    pub(super) receipts: BTreeMap<(MobId, String, String), IdentityOperationReceipt>,
    pub(super) mutation_receipts:
        BTreeMap<(MobId, crate::identity::MemberToolMutationId), IdentityIntentMutationReceipt>,
    pub(super) adoption_receipts:
        BTreeMap<(MobId, crate::identity::IdentityAdoptionId), IdentityAdoptionReceipt>,
    pub(super) convergence_resolution_receipts: BTreeMap<
        (MobId, crate::identity::IdentityConvergenceResolutionId),
        IdentityConvergenceResolutionReceipt,
    >,
    /// Identity changes' receipts, by mob and operation id: one per
    /// operation, inserted once in the change's own write.
    pub(super) change_receipts: BTreeMap<(MobId, String), crate::identity::IdentityChangeReceipt>,
}

/// How the created identity scan reads `key`'s row of the intents table, and
/// whether the identity has any row there at all (a host-adopted intent's
/// row reads as no created row, yet holds the name).
fn created_row_observation(
    state: &IdentityAuthorityState,
    key: &(MobId, AgentIdentity),
) -> Result<(bool, Option<crate::identity::CreatedIdentityObservation>), MobStoreError> {
    if let Some(record) = state.created.get(key) {
        let observation = if record.mob_id != key.0 || record.agent_identity != key.1 {
            crate::identity::CreatedIdentityObservation::Unreadable {
                evidence_digest: identity_evidence_digest(record)?,
                detail: "created identity record does not match its physical mob/identity key"
                    .to_string(),
            }
        } else {
            match record.validate() {
                Ok(()) => crate::identity::CreatedIdentityObservation::Created(record.clone()),
                Err(error) => crate::identity::CreatedIdentityObservation::Unreadable {
                    evidence_digest: identity_evidence_digest(record)?,
                    detail: error.to_string(),
                },
            }
        };
        return Ok((true, Some(observation)));
    }
    if let Some(raw) = state.unreadable_intents.get(key) {
        return Ok((
            true,
            raw.created_domain
                .then(|| crate::identity::CreatedIdentityObservation::Unreadable {
                    evidence_digest: raw.evidence_digest(),
                    detail: raw.detail.clone(),
                }),
        ));
    }
    Ok((state.intents.contains_key(key), None))
}

/// One in-memory lock for the narrow identity slice's cross-resource atomic
/// writes: current intent/lease validation plus one structural member or
/// wiring event append. Ordinary event and identity operations use the same
/// aggregate so the final CAS cannot race either side.
#[derive(Debug, Default)]
pub(super) struct InMemoryMobAggregateState {
    pub(super) events: Vec<MobEvent>,
    /// The journal's host records, in cursor order. They share the events'
    /// cursor sequence: an append of either takes one past the journal's
    /// last row.
    pub(super) records: Vec<MobJournalRecord>,
    /// The store's creation record, written with its `MobCreated` under this
    /// one lock.
    pub(super) creation: Option<MobCreationRecord>,
    pub(super) external_deliveries: BTreeMap<(MobId, String), MobExternalDeliveryRecord>,
    pub(super) identity: IdentityAuthorityState,
    /// Test builds only: how many rows the identity scans have classified,
    /// so a row can show that a scan page reads only its own rows.
    #[cfg(test)]
    pub(super) identity_scan_classifications: std::sync::atomic::AtomicUsize,
    /// Test builds only: whether the created identity scan answers a cursor
    /// that does not advance, as a store that pages wrongly would, so a row
    /// can show that a reader of the scan stops on it.
    #[cfg(test)]
    pub(super) created_scan_repeats_cursor: std::sync::atomic::AtomicBool,
}

impl InMemoryMobAggregateState {
    /// The cursor of the journal's last host record, 0 when it holds none.
    pub(super) fn record_head(&self) -> u64 {
        self.records.last().map_or(0, |record| record.cursor)
    }

    /// The cursor of the journal's last row, an event or a host's record;
    /// 0 for an empty journal.
    pub(super) fn journal_head(&self) -> u64 {
        self.events
            .last()
            .map_or(0, |event| event.cursor)
            .max(self.record_head())
    }

    /// The journal's next cursor: one past its last row, an event or a
    /// host's record. `None` when the cursor is exhausted.
    pub(super) fn checked_next_journal_cursor(&self) -> Option<u64> {
        self.journal_head().checked_add(1)
    }
}

/// The journal's next cursor for an append that holds the log's events:
/// one past the last event or past `record_head`, the cursor of the last
/// host record ([`InMemoryMobAggregateState::record_head`]), whichever is
/// later.
fn next_journal_cursor(events: &[MobEvent], record_head: u64) -> u64 {
    events
        .last()
        .map_or(0, |existing| existing.cursor)
        .max(record_head)
        + 1
}

/// In-memory runtime metadata store for tests and ephemeral mobs.
#[derive(Debug, Default)]
pub struct InMemoryMobRuntimeMetadataStore {
    pub(super) supervisor_records: Arc<RwLock<BTreeMap<MobId, SupervisorAuthorityRecord>>>,
    pub(super) host_authority_records:
        Arc<RwLock<BTreeMap<(MobId, String), MobHostAuthorityRecord>>>,
    pub(super) host_binding_generation_highwaters: Arc<RwLock<BTreeMap<(MobId, String), u64>>>,
    pub(super) member_operator_requests: Arc<RwLock<MemberOperatorRequestMap>>,
    pub(super) placed_spawns: Arc<RwLock<BTreeMap<(MobId, String), MobPlacedSpawnCarrierRecord>>>,
    pub(super) operator_grants: Arc<RwLock<BTreeMap<(MobId, String), MobOperatorGrantRecord>>>,
    pub(super) member_event_cursors:
        Arc<RwLock<BTreeMap<(MobId, String), MobMemberEventCursorRecord>>>,
    pub(super) member_live_cleanup_records:
        Arc<RwLock<BTreeMap<(MobId, String), MobMemberLiveCleanupRecord>>>,
    pub(super) forked_participant_member_associations:
        Arc<RwLock<BTreeMap<(MobId, String), MobForkedParticipantMemberAssociation>>>,
    pub(super) external_binding_overlays: Arc<RwLock<ExternalBindingOverlayMap>>,
    pub(super) callback_claim_verifiers: Arc<RwLock<BTreeMap<MobId, crate::MobClaimVerifier>>>,
}

/// In-memory first-class identity authority store. One lock preserves
/// atomicity across sealed intents, leases, immutable actuation receipts, and
/// structural member/wiring events; these maps are not independent lifecycle
/// machines.
#[derive(Clone)]
pub struct InMemoryMobIdentityStore {
    aggregate: Arc<RwLock<InMemoryMobAggregateState>>,
    event_tx: Option<broadcast::Sender<MobEvent>>,
    clock: Arc<dyn MobIdentityStoreClock>,
}

#[cfg(feature = "runtime-adapter")]
struct InMemoryIdentityRuntimeWriteFence {
    aggregate: Arc<RwLock<InMemoryMobAggregateState>>,
    clock: Arc<dyn MobIdentityStoreClock>,
    permit: IdentityActuationPermit,
    expected_session: DesiredSessionTarget,
}

#[cfg(feature = "runtime-adapter")]
impl meerkat_runtime::RuntimeStoreWriteFence for InMemoryIdentityRuntimeWriteFence {
    fn execute_if_current(
        &self,
        operation: Box<dyn FnOnce() -> Result<(), meerkat_runtime::RuntimeStoreError> + '_>,
    ) -> Result<meerkat_runtime::RuntimeStoreWriteFenceOutcome, meerkat_runtime::RuntimeStoreError>
    {
        let aggregate = match self.aggregate.try_read() {
            Ok(aggregate) => aggregate,
            Err(error) => {
                return Ok(meerkat_runtime::RuntimeStoreWriteFenceOutcome::Backoff {
                    reason: format!(
                        "identity runtime write fence could not acquire the authority guard: {error}"
                    ),
                });
            }
        };
        let observed_at_ms = match self.clock.now_ms() {
            Ok(observed_at_ms) => observed_at_ms,
            Err(error) => return identity_runtime_fence_error(error),
        };
        let key = (self.permit.mob_id.clone(), self.permit.identity.clone());
        if let Err(error) = validate_identity_runtime_write_authority(
            &self.permit,
            &self.expected_session,
            aggregate.identity.intents.get(&key),
            aggregate.identity.leases.get(&key),
            observed_at_ms,
        ) {
            return identity_runtime_fence_error(error);
        }
        operation()?;
        Ok(meerkat_runtime::RuntimeStoreWriteFenceOutcome::Applied)
    }
}

/// Replaceable in-memory identity diagnostics, deliberately isolated from
/// the desired-state authority lock.
#[derive(Debug, Clone, Default)]
pub struct InMemoryMobIdentityStatusStore {
    pub(super) statuses: Arc<RwLock<BTreeMap<(MobId, AgentIdentity), IdentityConvergenceStatus>>>,
}

impl InMemoryMobIdentityStatusStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for InMemoryMobIdentityStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("InMemoryMobIdentityStore")
            .field("aggregate", &self.aggregate)
            .field("member_event_capability", &self.event_tx.is_some())
            .field("clock", &"<dyn MobIdentityStoreClock>")
            .finish()
    }
}

impl Default for InMemoryMobIdentityStore {
    fn default() -> Self {
        Self {
            aggregate: Arc::new(RwLock::new(InMemoryMobAggregateState::default())),
            event_tx: None,
            clock: Arc::new(SystemMobIdentityStoreClock),
        }
    }
}

impl InMemoryMobIdentityStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_clock(clock: Arc<dyn MobIdentityStoreClock>) -> Self {
        Self {
            aggregate: Arc::new(RwLock::new(InMemoryMobAggregateState::default())),
            event_tx: None,
            clock,
        }
    }

    /// Pair identity authority with this exact in-memory structural event log.
    /// This is crate-local so custom compositions cannot accidentally claim a
    /// cross-store transaction that they do not implement.
    pub(crate) fn paired_with_event_store(
        events: &InMemoryMobEventStore,
        clock: Arc<dyn MobIdentityStoreClock>,
    ) -> Self {
        Self {
            aggregate: Arc::clone(&events.aggregate),
            event_tx: Some(events.event_tx.clone()),
            clock,
        }
    }

    /// Keep `record`, a created identity entry's row, as its identity's row
    /// of the intents table, in place of any row the identity had.
    #[cfg(test)]
    pub(crate) async fn put_created_identity(
        &self,
        record: crate::identity::CreatedIdentityRecord,
    ) -> Result<(), MobStoreError> {
        record.validate().map_err(identity_contract_error)?;
        let key = (record.mob_id.clone(), record.agent_identity.clone());
        let mut aggregate = self.aggregate.write().await;
        let state = &mut aggregate.identity;
        state.intents.remove(&key);
        state.unreadable_intents.remove(&key);
        state.created.insert(key, record);
        Ok(())
    }

    /// Keep `stored`, an intents-table row in its stored form, as its
    /// identity's row, as a later build would have written it: a created
    /// entry's row this build reads is kept as one, a host-adopted intent it
    /// reads as an intent, and any other row as raw bytes, unreadable.
    #[cfg(test)]
    pub(crate) async fn put_raw_identity_row(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
        stored: Vec<u8>,
    ) {
        let key = (mob_id.clone(), identity.clone());
        let mut aggregate = self.aggregate.write().await;
        let state = &mut aggregate.identity;
        state.intents.remove(&key);
        state.created.remove(&key);
        state.unreadable_intents.remove(&key);
        match crate::identity::classify_created_identity_row(&stored) {
            Some(crate::identity::CreatedIdentityObservation::Created(record))
                if record.mob_id == key.0 && record.agent_identity == key.1 =>
            {
                state.created.insert(key, record);
            }
            // A created entry's row that seals another mob or identity than
            // its key names is unreadable for that key, as a host store's
            // import keeps it.
            Some(crate::identity::CreatedIdentityObservation::Created(_)) => {
                state.unreadable_intents.insert(
                    key,
                    RawIntentRow {
                        stored,
                        created_domain: true,
                        detail: "created identity row does not match its physical mob/identity key"
                            .to_string(),
                    },
                );
            }
            Some(crate::identity::CreatedIdentityObservation::Unreadable { detail, .. }) => {
                state.unreadable_intents.insert(
                    key,
                    RawIntentRow {
                        stored,
                        created_domain: true,
                        detail,
                    },
                );
            }
            None => match serde_json::from_slice::<IdentityIntentRecord>(&stored) {
                Ok(record) if record.validate().is_ok() => {
                    state.intents.insert(key, record);
                }
                Ok(_) | Err(_) => {
                    state.unreadable_intents.insert(
                        key,
                        RawIntentRow {
                            stored,
                            created_domain: false,
                            detail: "identity intent row this build cannot read".to_string(),
                        },
                    );
                }
            },
        }
    }

    /// Test builds only: how many rows the identity scans have classified.
    #[cfg(test)]
    pub(crate) async fn identity_scan_classifications(&self) -> usize {
        self.aggregate
            .read()
            .await
            .identity_scan_classifications
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Test builds only: from now on every page of the created identity
    /// scan names a following page at a cursor that does not advance (the
    /// page's own last row, then the cursor the scan was given), as a store
    /// that pages wrongly would.
    #[cfg(test)]
    pub(crate) async fn repeat_created_scan_cursor_for_test(&self) {
        self.aggregate
            .read()
            .await
            .created_scan_repeats_cursor
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Remove `identity`'s row from the intents table, whatever it holds, as
    /// a store that never held it reads.
    #[cfg(test)]
    pub(crate) async fn remove_identity_row_for_test(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) {
        let key = (mob_id.clone(), identity.clone());
        let mut aggregate = self.aggregate.write().await;
        let state = &mut aggregate.identity;
        state.intents.remove(&key);
        state.created.remove(&key);
        state.unreadable_intents.remove(&key);
    }
}

impl InMemoryMobRuntimeMetadataStore {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) async fn seed_legacy_supervisor_authority(
        &self,
        mob_id: &MobId,
        record: SupervisorAuthorityRecord,
    ) {
        self.supervisor_records
            .write()
            .await
            .insert(mob_id.clone(), record);
    }
}

fn identity_contract_error(error: crate::identity::IdentityIntentError) -> MobStoreError {
    MobStoreError::Serialization(error.to_string())
}

fn identity_authority_error(error: crate::identity::IdentityIntentError) -> MobStoreError {
    MobStoreError::IdentityAuthorityBlocked {
        evidence_digest: None,
        detail: error.to_string(),
    }
}

fn identity_authority_blocked(detail: impl Into<String>) -> MobStoreError {
    MobStoreError::IdentityAuthorityBlocked {
        evidence_digest: None,
        detail: detail.into(),
    }
}

/// The identity an in-memory identity scan continues after: the text of its
/// cursor, which this store issues.
fn in_memory_scan_after(
    after: Option<&super::IdentityIntentScanCursor>,
    scan: &str,
) -> Result<Option<AgentIdentity>, MobStoreError> {
    let Some(after) = after else {
        return Ok(None);
    };
    if after.storage_class() != "text" {
        return Err(MobStoreError::Internal(format!(
            "in-memory {scan} scan received a non-text cursor"
        )));
    }
    std::str::from_utf8(after.physical_identity())
        .map(|identity| Some(AgentIdentity::from(identity)))
        .map_err(|_| {
            MobStoreError::Internal(format!(
                "in-memory {scan} scan received a cursor that is not UTF-8"
            ))
        })
}

/// One mob's rows of an identity map after `after`, in identity order, read
/// lazily from the map's own order.
fn mob_rows_after<'a, V>(
    rows: &'a BTreeMap<(MobId, AgentIdentity), V>,
    mob_id: &'a MobId,
    after: Option<&AgentIdentity>,
) -> impl Iterator<Item = (&'a AgentIdentity, &'a V)> + 'a {
    let start = match after {
        Some(after) => std::ops::Bound::Excluded((mob_id.clone(), after.clone())),
        None => std::ops::Bound::Included((mob_id.clone(), AgentIdentity::from(""))),
    };
    rows.range((start, std::ops::Bound::Unbounded))
        .take_while(move |((stored_mob_id, _), _)| stored_mob_id == mob_id)
        .map(|((_, identity), row)| (identity, row))
}

/// A row of one of the two identity maps an identity scan merges.
enum ScanRow<'a, A, B> {
    First(&'a AgentIdentity, &'a A),
    Second(&'a AgentIdentity, &'a B),
}

/// Two identity-ordered row iterators merged into one, in identity order,
/// lazily: a scan page reads the rows it returns and one more. The maps an
/// identity scan merges hold disjoint identities.
fn merge_scan_rows<'a, A: 'a, B: 'a>(
    first: impl Iterator<Item = (&'a AgentIdentity, &'a A)>,
    second: impl Iterator<Item = (&'a AgentIdentity, &'a B)>,
) -> impl Iterator<Item = ScanRow<'a, A, B>> {
    let mut first = first.peekable();
    let mut second = second.peekable();
    std::iter::from_fn(move || {
        let take_first = match (first.peek(), second.peek()) {
            (Some((left, _)), Some((right, _))) => left <= right,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => return None,
        };
        if take_first {
            first
                .next()
                .map(|(identity, row)| ScanRow::First(identity, row))
        } else {
            second
                .next()
                .map(|(identity, row)| ScanRow::Second(identity, row))
        }
    })
}

/// The cursor of the next page after `page`: its last row's identity.
fn in_memory_next_cursor<V>(
    page: &BTreeMap<AgentIdentity, V>,
) -> Result<super::IdentityIntentScanCursor, MobStoreError> {
    let Some(identity) = page.keys().next_back() else {
        return Err(MobStoreError::Internal(
            "identity scan continuation has no returned row".to_string(),
        ));
    };
    Ok(super::IdentityIntentScanCursor::new(
        "text",
        identity.as_str().as_bytes().to_vec(),
    ))
}

/// An identity-first mutation (an adoption, a member tool declaration, a
/// convergence resolution) never touches an identity whose row is a created
/// entry's, which MobMachine drives, or one this build cannot read.
fn refuse_identity_first_mutation(
    state: &IdentityAuthorityState,
    key: &(MobId, AgentIdentity),
) -> Result<(), MobStoreError> {
    if let Some(created) = state.created.get(key) {
        return Err(MobStoreError::IdentityAuthorityBlocked {
            evidence_digest: identity_evidence_digest(created).ok(),
            detail: format!(
                "'{}' is a created identity entry: identity-first mutations do not act on it",
                key.1
            ),
        });
    }
    if let Some(raw) = state.unreadable_intents.get(key) {
        return Err(MobStoreError::IdentityAuthorityBlocked {
            evidence_digest: Some(raw.evidence_digest()),
            detail: format!(
                "'{}' holds an identity row this build cannot read: {}",
                key.1, raw.detail
            ),
        });
    }
    Ok(())
}

fn validate_identity_store_text(field: &'static str, value: &str) -> Result<(), MobStoreError> {
    if value.is_empty() || value.trim() != value {
        return Err(identity_contract_error(
            crate::identity::IdentityIntentError::InvalidText { field },
        ));
    }
    Ok(())
}

pub(super) fn identity_receipt_key(
    mob_id: &MobId,
    subject: &IdentityOperationSubject,
    slot: &IdentityOperationSlot,
) -> Result<(MobId, String, String), MobStoreError> {
    let subject = serde_json::to_string(subject)
        .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
    let slot = serde_json::to_string(slot)
        .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
    Ok((mob_id.clone(), subject, slot))
}

fn next_identity_counter(value: u64, counter: &'static str) -> Result<u64, MobStoreError> {
    value
        .checked_add(1)
        .ok_or_else(|| MobStoreError::IdentityCounterExhausted {
            counter: counter.to_string(),
        })
}

fn seal_identity_intent_record(
    mob_id: &MobId,
    mut record: IdentityIntentRecord,
) -> Result<IdentityIntentRecord, MobStoreError> {
    if record.mob_id != *mob_id {
        return Err(identity_authority_blocked(
            "identity intent draft does not match its physical mob key",
        ));
    }
    record.intent_digest = record.intent.digest().map_err(identity_contract_error)?;
    record.authority_digest = record
        .canonical_authority_digest()
        .map_err(identity_contract_error)?;
    record.validate().map_err(identity_contract_error)?;
    Ok(record)
}

fn recompute_present_incident_wiring(
    state: &mut IdentityAuthorityState,
    mob_id: &MobId,
) -> Result<(), MobStoreError> {
    let all_owned = state
        .intents
        .iter()
        .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
        .filter_map(|(_, record)| match &record.intent {
            IdentityIntent::Present { owned_wiring, .. } => Some(owned_wiring.iter()),
            IdentityIntent::Absent { .. } => None,
        })
        .flatten()
        .cloned()
        .collect::<BTreeSet<_>>();
    let keys = state
        .intents
        .keys()
        .filter(|(stored_mob_id, _)| stored_mob_id == mob_id)
        .cloned()
        .collect::<Vec<_>>();
    for key in keys {
        let Some(current) = state.intents.get(&key).cloned() else {
            continue;
        };
        let IdentityIntent::Present {
            identity,
            session,
            member,
            ..
        } = &current.intent
        else {
            continue;
        };
        let incident_wiring = all_owned
            .iter()
            .filter(|edge| edge.a == *identity || edge.b == *identity)
            .cloned()
            .collect::<BTreeSet<_>>();
        let expected = IdentityRetirementPlan::Targets {
            session: session.clone(),
            execution: member.execution().clone(),
            incident_wiring,
        };
        if current.retirement_plan != expected {
            let mut next = current;
            next.retirement_plan = expected;
            state
                .intents
                .insert(key, seal_identity_intent_record(mob_id, next)?);
        }
    }
    Ok(())
}

fn has_matching_retirement_proof(
    state: &IdentityAuthorityState,
    mob_id: &MobId,
    record: &IdentityIntentRecord,
) -> Result<bool, MobStoreError> {
    let Some(tombstone_generation) = record.tombstone_generation else {
        return Ok(false);
    };
    let subject = IdentityOperationSubject::Identity {
        identity: record.intent.identity().clone(),
    };
    let slot = IdentityOperationSlot::RetirementProven {
        tombstone_generation,
    };
    let key = identity_receipt_key(mob_id, &subject, &slot)?;
    let Some(receipt) = state.receipts.get(&key) else {
        return Ok(false);
    };
    receipt.validate().map_err(identity_authority_error)?;
    Ok(matches!(
        &receipt.payload,
        IdentityOperationReceiptPayload::RetirementProven {
            absent_authority_digest
        } if absent_authority_digest == &record.authority_digest
    ))
}

fn identity_evidence_digest<T: Serialize>(value: &T) -> Result<String, MobStoreError> {
    let bytes = serde_json::to_vec(value)
        .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
    Ok(format!("sha256:{:x}", Sha256::digest(bytes)))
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
        ) => member.initial_delivery.as_ref().is_some_and(|delivery| {
            *tombstone_generation == normalized_tombstone
                && session_id == &session.session_id
                && lineage_id == &session.lineage_id
                && *lineage_generation == session.lineage_generation
                && *delivery_generation == delivery.delivery_generation
                && payload_generation == delivery_generation
                && delivery_id == &delivery.delivery_id
                && message_digest == &delivery.message_digest
        }),
        _ => false,
    }
}

fn malformed_identity_record<T: Clone + Serialize>(
    value: &T,
    detail: impl Into<String>,
) -> Result<IdentityStoredObservation<T>, MobStoreError> {
    Ok(IdentityStoredObservation::Malformed {
        evidence_digest: identity_evidence_digest(value)?,
        detail: detail.into(),
    })
}

fn classify_identity_record<T, F>(
    value: &T,
    validate: F,
) -> Result<IdentityStoredObservation<T>, MobStoreError>
where
    T: Clone + Serialize,
    F: FnOnce(&T) -> Result<(), crate::identity::IdentityIntentError>,
{
    Ok(match validate(value) {
        Ok(()) => IdentityStoredObservation::Valid(value.clone()),
        Err(error @ crate::identity::IdentityIntentError::UnsupportedSchemaVersion { .. }) => {
            IdentityStoredObservation::Unsupported {
                evidence_digest: identity_evidence_digest(value)?,
                detail: error.to_string(),
            }
        }
        Err(error) => IdentityStoredObservation::Malformed {
            evidence_digest: identity_evidence_digest(value)?,
            detail: error.to_string(),
        },
    })
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl MobIdentityStore for InMemoryMobIdentityStore {
    #[cfg(feature = "runtime-adapter")]
    fn prepare_runtime_write_fence(
        &self,
        permit: IdentityActuationPermit,
        expected_session: DesiredSessionTarget,
        observed: &meerkat_runtime::RuntimeSessionLifecycleObservation,
    ) -> Result<Arc<dyn meerkat_runtime::RuntimeStoreWriteFence>, MobStoreError> {
        validate_identity_runtime_target_binding(&permit, &expected_session, observed)?;
        Ok(Arc::new(InMemoryIdentityRuntimeWriteFence {
            aggregate: Arc::clone(&self.aggregate),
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
        let aggregate = self.aggregate.read().await;
        let state = &aggregate.identity;
        let key = (mob_id.clone(), identity.clone());
        let Some(record) = state.intents.get(&key) else {
            if let Some(created) = state.created.get(&key) {
                return created_row_intent_observation(created);
            }
            if let Some(raw) = state.unreadable_intents.get(&key) {
                return Ok(raw.intent_observation());
            }
            return Ok(IdentityStoredObservation::Missing);
        };
        if record.mob_id != *mob_id || record.intent.identity() != identity {
            return malformed_identity_record(
                record,
                "identity intent record does not match its physical mob/identity key",
            );
        }
        classify_identity_record(record, IdentityIntentRecord::validate)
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
                "compiled identity adoption record does not match the explicit request",
            ));
        }
        let request_digest = request
            .canonical_digest()
            .map_err(identity_contract_error)?;
        let receipt_key = (request.mob_id.clone(), request.request_id.clone());
        let intent_key = (request.mob_id.clone(), request.agent_identity.clone());
        let mut aggregate = self.aggregate.write().await;
        refuse_identity_first_mutation(&aggregate.identity, &intent_key)?;
        if let Some(existing) = aggregate.identity.adoption_receipts.get(&receipt_key) {
            existing.validate().map_err(identity_authority_error)?;
            return if existing.request_digest == request_digest {
                Ok(existing.outcome.clone())
            } else {
                Ok(IdentityAdoptionOutcome::RequestConflict {
                    request_id: request.request_id.clone(),
                })
            };
        }
        let mut next_identity = aggregate.identity.clone();
        let outcome = match next_identity.intents.get(&intent_key) {
            Some(current) => {
                current.validate().map_err(identity_authority_error)?;
                IdentityAdoptionOutcome::PreconditionConflict {
                    actual_revision: current.intent_revision,
                }
            }
            None => {
                next_identity.intents.insert(intent_key, compiled.clone());
                recompute_present_incident_wiring(&mut next_identity, &request.mob_id)?;
                IdentityAdoptionOutcome::Adopted {
                    desired_revision: 1,
                }
            }
        };
        let receipt = IdentityAdoptionReceipt::new(request, outcome.clone())
            .map_err(identity_contract_error)?;
        next_identity.adoption_receipts.insert(receipt_key, receipt);
        aggregate.identity = next_identity;
        Ok(outcome)
    }

    async fn apply_member_tool_declaration(
        &self,
        request: &ApplyMemberToolDeclaration,
    ) -> Result<MemberToolCommitOutcome, MobStoreError> {
        request.validate().map_err(identity_contract_error)?;
        let request_digest = request
            .canonical_digest()
            .map_err(identity_contract_error)?;
        let receipt_key = (request.mob_id.clone(), request.request_id.clone());
        let intent_key = (request.mob_id.clone(), request.agent_identity.clone());
        let committed_at_ms = self.clock.now_ms()?;
        let mut aggregate = self.aggregate.write().await;
        refuse_identity_first_mutation(&aggregate.identity, &intent_key)?;
        if let Some(existing) = aggregate.identity.mutation_receipts.get(&receipt_key) {
            existing.validate().map_err(identity_authority_error)?;
            return if existing.request_digest == request_digest {
                Ok(existing.outcome.clone())
            } else {
                Ok(MemberToolCommitOutcome::RequestConflict {
                    request_id: request.request_id.clone(),
                })
            };
        }

        let (outcome, next) = match aggregate.identity.intents.get(&intent_key) {
            Some(current) => prepare_member_tool_intent_mutation(current, request, committed_at_ms)
                .map_err(identity_contract_error)?,
            None => (MemberToolCommitOutcome::MemberAbsent, None),
        };
        let receipt = IdentityIntentMutationReceipt::new(request, outcome.clone())
            .map_err(identity_contract_error)?;
        if let Some(next) = next {
            aggregate.identity.intents.insert(intent_key, next);
        }
        aggregate
            .identity
            .mutation_receipts
            .insert(receipt_key, receipt);
        Ok(outcome)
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
        let receipt_key = (request.mob_id.clone(), request.request_id.clone());
        let intent_key = (request.mob_id.clone(), request.agent_identity.clone());
        let committed_at_ms = self.clock.now_ms()?;
        let mut aggregate = self.aggregate.write().await;
        refuse_identity_first_mutation(&aggregate.identity, &intent_key)?;
        if let Some(existing) = aggregate
            .identity
            .convergence_resolution_receipts
            .get(&receipt_key)
        {
            existing.validate().map_err(identity_authority_error)?;
            return if existing.request_digest == request_digest {
                Ok(existing.outcome.clone())
            } else {
                Ok(IdentityConvergenceResolutionOutcome::RequestConflict {
                    request_id: request.request_id.clone(),
                })
            };
        }
        let (outcome, next) = match aggregate.identity.intents.get(&intent_key) {
            Some(current) => prepare_identity_convergence_resolution(
                current,
                request,
                actual_active_revision,
                committed_at_ms,
            )
            .map_err(identity_contract_error)?,
            None => (IdentityConvergenceResolutionOutcome::MemberAbsent, None),
        };
        let receipt = IdentityConvergenceResolutionReceipt::new(request, outcome.clone())
            .map_err(identity_contract_error)?;
        if let Some(next) = next {
            aggregate.identity.intents.insert(intent_key, next);
        }
        aggregate
            .identity
            .convergence_resolution_receipts
            .insert(receipt_key, receipt);
        Ok(outcome)
    }

    async fn list_identity_intents(
        &self,
        mob_id: &MobId,
    ) -> Result<
        BTreeMap<AgentIdentity, IdentityStoredObservation<IdentityIntentRecord>>,
        MobStoreError,
    > {
        let aggregate = self.aggregate.read().await;
        let state = &aggregate.identity;
        let mut observations = BTreeMap::new();
        for ((stored_mob_id, identity), record) in &state.intents {
            if stored_mob_id != mob_id {
                continue;
            }
            let observation = if record.mob_id != *mob_id || record.intent.identity() != identity {
                malformed_identity_record(
                    record,
                    "identity intent record does not match its physical mob/identity key",
                )?
            } else {
                classify_identity_record(record, IdentityIntentRecord::validate)?
            };
            observations.insert(identity.clone(), observation);
        }
        for ((stored_mob_id, identity), raw) in &state.unreadable_intents {
            if stored_mob_id == mob_id && !raw.created_domain {
                observations.insert(identity.clone(), raw.intent_observation());
            }
        }
        Ok(observations)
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
        let after = in_memory_scan_after(after, "identity intent")?;

        let aggregate = self.aggregate.read().await;
        let state = &aggregate.identity;
        // The host-adopted intents' rows and the unreadable rows of their
        // schema, in identity order; a created entry's row is the created
        // identity scan's. Only the rows the page returns are classified.
        let rows = merge_scan_rows(
            mob_rows_after(&state.intents, mob_id, after.as_ref()),
            mob_rows_after(&state.unreadable_intents, mob_id, after.as_ref())
                .filter(|(_, raw)| !raw.created_domain),
        );
        let mut observations = BTreeMap::new();
        let mut next = None;
        for row in rows {
            if observations.len() == limit {
                next = Some(in_memory_next_cursor(&observations)?);
                break;
            }
            #[cfg(test)]
            aggregate
                .identity_scan_classifications
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let (identity, observation) = match row {
                ScanRow::First(identity, record) => {
                    let observation = if record.mob_id != *mob_id
                        || record.intent.identity() != identity
                    {
                        malformed_identity_record(
                            record,
                            "identity intent record does not match its physical mob/identity key",
                        )?
                    } else {
                        classify_identity_record(record, IdentityIntentRecord::validate)?
                    };
                    (identity, observation)
                }
                ScanRow::Second(identity, raw) => (identity, raw.intent_observation()),
            };
            observations.insert(identity.clone(), observation);
        }
        Ok(super::IdentityIntentScanPage { observations, next })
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
        #[cfg(test)]
        let given = after.cloned();
        let after = in_memory_scan_after(after, "created identity")?;
        let aggregate = self.aggregate.read().await;
        let state = &aggregate.identity;
        // The created entries' rows and the unreadable rows of schema
        // version 2 and later, in identity order. Only the rows the page
        // returns are classified.
        let rows = merge_scan_rows(
            mob_rows_after(&state.created, mob_id, after.as_ref()),
            mob_rows_after(&state.unreadable_intents, mob_id, after.as_ref())
                .filter(|(_, raw)| raw.created_domain),
        );
        let mut observations = BTreeMap::new();
        let mut next = None;
        for row in rows {
            if observations.len() == limit {
                next = Some(in_memory_next_cursor(&observations)?);
                break;
            }
            #[cfg(test)]
            aggregate
                .identity_scan_classifications
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let (identity, observation) = match row {
                ScanRow::First(identity, record) => {
                    let observation = if record.mob_id != *mob_id
                        || record.agent_identity != *identity
                    {
                        crate::identity::CreatedIdentityObservation::Unreadable {
                            evidence_digest: identity_evidence_digest(record)?,
                            detail: "created identity record does not match its physical \
                                     mob/identity key"
                                .to_string(),
                        }
                    } else {
                        match record.validate() {
                            Ok(()) => {
                                crate::identity::CreatedIdentityObservation::Created(record.clone())
                            }
                            Err(error) => crate::identity::CreatedIdentityObservation::Unreadable {
                                evidence_digest: identity_evidence_digest(record)?,
                                detail: error.to_string(),
                            },
                        }
                    };
                    (identity, observation)
                }
                ScanRow::Second(identity, raw) => (
                    identity,
                    crate::identity::CreatedIdentityObservation::Unreadable {
                        evidence_digest: raw.evidence_digest(),
                        detail: raw.detail.clone(),
                    },
                ),
            };
            observations.insert(identity.clone(), observation);
        }
        #[cfg(test)]
        if aggregate
            .created_scan_repeats_cursor
            .load(std::sync::atomic::Ordering::Relaxed)
        {
            next = match given {
                Some(cursor) => Some(cursor),
                None if observations.is_empty() => None,
                None => Some(in_memory_next_cursor(&observations)?),
            };
        }
        Ok(super::CreatedIdentityScanPage { observations, next })
    }

    async fn observe_identity_lease(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<IdentityStoredObservation<IdentityLeaseRecord>, MobStoreError> {
        let aggregate = self.aggregate.read().await;
        let state = &aggregate.identity;
        let Some(record) = state.leases.get(&(mob_id.clone(), identity.clone())) else {
            return Ok(IdentityStoredObservation::Missing);
        };
        classify_identity_record(record, IdentityLeaseRecord::validate)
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
                crate::identity::IdentityIntentError::InvalidLeaseLifetime,
            ));
        }
        let key = (mob_id.clone(), identity.clone());
        let mut aggregate = self.aggregate.write().await;
        let state = &mut aggregate.identity;
        let observed_at_ms = self.clock.now_ms()?;
        let expires_at_ms = observed_at_ms.checked_add(ttl_ms).ok_or_else(|| {
            MobStoreError::WriteFailed("identity lease expiry overflow".to_string())
        })?;
        let current = state.leases.get(&key).cloned();
        if let Some(record) = &current {
            record.validate().map_err(identity_authority_error)?;
            if let Some(active) = &record.active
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
                    holder_id: holder_id.to_string(),
                    incarnation_id: incarnation_id.to_string(),
                    epoch: active.epoch,
                    renewed_at_ms: observed_at_ms,
                    expires_at_ms,
                };
                let record = IdentityLeaseRecord {
                    schema_version: IDENTITY_LEASE_SCHEMA_VERSION,
                    epoch_highwater: current
                        .as_ref()
                        .map_or(claim.epoch, |record| record.epoch_highwater),
                    active: Some(claim.clone()),
                };
                record.validate().map_err(identity_contract_error)?;
                state.leases.insert(key, record);
                return Ok(IdentityLeaseClaimOutcome::Renewed(claim));
            }
        }

        let epoch = next_identity_counter(
            current.as_ref().map_or(0, |record| record.epoch_highwater),
            "identity lease epoch",
        )?;
        let claim = IdentityLeaseClaim {
            holder_id: holder_id.to_string(),
            incarnation_id: incarnation_id.to_string(),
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
        state.leases.insert(key, record);
        Ok(IdentityLeaseClaimOutcome::Acquired(claim))
    }

    async fn release_identity_lease(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
        expected: &IdentityLeaseClaim,
    ) -> Result<bool, MobStoreError> {
        validate_identity_store_text("mob_id", mob_id.as_str())?;
        validate_identity_store_text("identity", identity.as_str())?;
        let expected_record = IdentityLeaseRecord {
            schema_version: IDENTITY_LEASE_SCHEMA_VERSION,
            epoch_highwater: expected.epoch,
            active: Some(expected.clone()),
        };
        expected_record
            .validate()
            .map_err(identity_contract_error)?;
        let key = (mob_id.clone(), identity.clone());
        let mut aggregate = self.aggregate.write().await;
        let state = &mut aggregate.identity;
        let Some(current) = state.leases.get(&key).cloned() else {
            return Ok(false);
        };
        current.validate().map_err(identity_authority_error)?;
        if current.active.as_ref() != Some(expected) {
            return Ok(false);
        }
        let released = IdentityLeaseRecord {
            schema_version: IDENTITY_LEASE_SCHEMA_VERSION,
            epoch_highwater: current.epoch_highwater,
            active: None,
        };
        released.validate().map_err(identity_contract_error)?;
        state.leases.insert(key, released);
        Ok(true)
    }

    async fn validate_identity_actuation_permit(
        &self,
        permit: &IdentityActuationPermit,
    ) -> Result<(), MobStoreError> {
        let observed_at_ms = self.clock.now_ms()?;
        permit.validate_for_write(observed_at_ms).map_err(|error| {
            MobStoreError::CasConflict(format!(
                "identity actuation permit is no longer current: {error}"
            ))
        })?;
        let aggregate = self.aggregate.read().await;
        let state = &aggregate.identity;
        let intent = state
            .intents
            .get(&(permit.mob_id.clone(), permit.identity.clone()))
            .ok_or_else(|| {
                MobStoreError::CasConflict(
                    "identity actuation observed no current intent".to_string(),
                )
            })?;
        intent.validate().map_err(identity_authority_error)?;
        if intent.mob_id != permit.mob_id
            || intent.intent.identity() != &permit.identity
            || intent.intent_revision != permit.intent_revision
            || intent.intent_digest != permit.intent_digest
            || intent.authority_digest != permit.intent_authority_digest
        {
            return Err(MobStoreError::CasConflict(
                "identity actuation intent authority is stale".to_string(),
            ));
        }
        let lease = state
            .leases
            .get(&(permit.mob_id.clone(), permit.identity.clone()))
            .ok_or_else(|| {
                MobStoreError::CasConflict(
                    "identity actuation observed no current lease".to_string(),
                )
            })?;
        lease.validate().map_err(identity_authority_error)?;
        let active = lease.active.as_ref().ok_or_else(|| {
            MobStoreError::CasConflict("identity actuation observed no active lease".to_string())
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
    }

    async fn observe_identity_operation_receipt(
        &self,
        mob_id: &MobId,
        subject: &IdentityOperationSubject,
        slot: &IdentityOperationSlot,
    ) -> Result<IdentityStoredObservation<IdentityOperationReceipt>, MobStoreError> {
        let key = identity_receipt_key(mob_id, subject, slot)?;
        let aggregate = self.aggregate.read().await;
        let state = &aggregate.identity;
        let Some(receipt) = state.receipts.get(&key) else {
            return Ok(IdentityStoredObservation::Missing);
        };
        if receipt.mob_id != *mob_id || receipt.subject != *subject || receipt.slot != *slot {
            return malformed_identity_record(
                receipt,
                "identity operation receipt does not match its physical key",
            );
        }
        classify_identity_record(receipt, IdentityOperationReceipt::validate)
    }

    async fn insert_identity_operation_receipt_if_absent(
        &self,
        receipt: &IdentityOperationReceipt,
        permit: &IdentityActuationPermit,
    ) -> Result<IdentityOperationReceiptInsertOutcome, MobStoreError> {
        receipt.validate().map_err(identity_contract_error)?;
        let key = identity_receipt_key(&receipt.mob_id, &receipt.subject, &receipt.slot)?;
        let mut aggregate = self.aggregate.write().await;
        let state = &mut aggregate.identity;
        if let Some(existing) = state.receipts.get(&key) {
            existing.validate().map_err(identity_authority_error)?;
            return Ok(if existing.request_digest == receipt.request_digest {
                IdentityOperationReceiptInsertOutcome::ExistingExact(existing.clone())
            } else {
                IdentityOperationReceiptInsertOutcome::Conflict(existing.clone())
            });
        }

        let observed_at_ms = self.clock.now_ms()?;
        permit.validate_for_write(observed_at_ms).map_err(|error| {
            MobStoreError::CasConflict(format!(
                "identity receipt insertion permit is no longer current: {error}"
            ))
        })?;
        let IdentityOperationSubject::Identity { identity } = &receipt.subject;
        if receipt.mob_id != permit.mob_id
            || identity != &permit.identity
            || identity_receipt_target(receipt) != Some(permit.target)
            || receipt.intent_revision != Some(permit.intent_revision)
            || receipt.intent_digest.as_ref() != Some(&permit.intent_digest)
            || receipt.intent_authority_digest.as_ref() != Some(&permit.intent_authority_digest)
            || !matches!(
                permit.target_observation,
                crate::identity::IdentityTargetObservationVersion::InsertIfAbsent
            )
        {
            return Err(MobStoreError::CasConflict(
                "identity receipt insertion permit does not match the immutable receipt slot"
                    .to_string(),
            ));
        }

        let intent = state
            .intents
            .get(&(receipt.mob_id.clone(), identity.clone()))
            .ok_or_else(|| {
                MobStoreError::CasConflict(
                    "identity receipt insertion observed no current intent".to_string(),
                )
            })?;
        intent.validate().map_err(identity_authority_error)?;
        if intent.mob_id != receipt.mob_id
            || intent.intent.identity() != identity
            || intent.intent_revision != permit.intent_revision
            || intent.intent_digest != permit.intent_digest
            || intent.authority_digest != permit.intent_authority_digest
            || !identity_actuator_receipt_matches_intent(receipt, intent)
            || receipt
                .audit_lease_epoch
                .is_some_and(|epoch| epoch != permit.lease_epoch)
        {
            return Err(MobStoreError::CasConflict(
                "identity receipt insertion intent authority is stale".to_string(),
            ));
        }

        let lease = state
            .leases
            .get(&(receipt.mob_id.clone(), identity.clone()))
            .ok_or_else(|| {
                MobStoreError::CasConflict(
                    "identity receipt insertion observed no current lease".to_string(),
                )
            })?;
        lease.validate().map_err(identity_authority_error)?;
        let Some(active) = &lease.active else {
            return Err(MobStoreError::CasConflict(
                "identity receipt insertion observed no active lease".to_string(),
            ));
        };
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
        state.receipts.insert(key, receipt.clone());
        Ok(IdentityOperationReceiptInsertOutcome::Inserted(
            receipt.clone(),
        ))
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl MobIdentityMemberStore for InMemoryMobIdentityStore {
    async fn read_member_binding_journal(
        &self,
        mob_id: &MobId,
    ) -> Result<super::MemberBindingJournalRead, MobStoreError> {
        self.read_member_binding_journal_from(mob_id, 0).await
    }

    async fn commit_identity_change(
        &self,
        write: &super::IdentityChangeWrite,
    ) -> Result<super::IdentityChangeCommit, MobStoreError> {
        let Some(event_tx) = &self.event_tx else {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        };
        write.validate()?;
        // One aggregate guard covers the receipts, the rows and the journal:
        // everything is checked before anything changes, so a refusal leaves
        // the store as it was.
        let mut aggregate = self.aggregate.write().await;
        let receipt_key = (
            write.receipt.mob_id.clone(),
            write.receipt.operation_id.clone(),
        );
        if let Some(existing) = aggregate.identity.change_receipts.get(&receipt_key) {
            return Ok(if existing.request_digest == write.receipt.request_digest {
                super::IdentityChangeCommit::Replayed {
                    receipt: existing.clone(),
                }
            } else {
                super::IdentityChangeCommit::OperationReused {
                    receipt: existing.clone(),
                }
            });
        }
        for row in &write.rows {
            let key = (row.record.mob_id.clone(), row.record.agent_identity.clone());
            let (present, current) = created_row_observation(&aggregate.identity, &key)?;
            if !super::created_row_matches(&row.expected, present, current.as_ref()) {
                return Ok(super::IdentityChangeCommit::RowConflict {
                    identity: key.1,
                    current,
                });
            }
        }
        validate_initial_mob_created_events(&aggregate.events, &write.events)?;
        refuse_raw_creation_over_record(aggregate.creation.as_ref(), &write.events)?;
        let mut cursor = aggregate.checked_next_journal_cursor();
        let mut stored = Vec::with_capacity(write.events.len());
        for event in &write.events {
            let Some(at) = cursor else {
                return Err(MobStoreError::Internal(
                    "mob event cursor is exhausted".to_string(),
                ));
            };
            stored.push(MobEvent {
                cursor: at,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id.clone(),
                kind: event.kind.clone(),
            });
            cursor = at.checked_add(1);
        }

        let state = &mut aggregate.identity;
        for row in &write.rows {
            let key = (row.record.mob_id.clone(), row.record.agent_identity.clone());
            state.intents.remove(&key);
            state.unreadable_intents.remove(&key);
            state.created.insert(key, row.record.clone());
        }
        state
            .change_receipts
            .insert(receipt_key, write.receipt.clone());
        aggregate.events.extend(stored.iter().cloned());
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        for event in &stored {
            let _ = event_tx.send(event.clone());
        }
        drop(aggregate);
        Ok(super::IdentityChangeCommit::Committed { events: stored })
    }

    async fn settle_created_identity_row(
        &self,
        row: &super::CreatedIdentityRowWrite,
    ) -> Result<bool, MobStoreError> {
        if self.event_tx.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        row.record
            .validate()
            .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
        let mut aggregate = self.aggregate.write().await;
        let key = (row.record.mob_id.clone(), row.record.agent_identity.clone());
        let (present, current) = created_row_observation(&aggregate.identity, &key)?;
        if !super::created_row_matches(&row.expected, present, current.as_ref()) {
            return Ok(false);
        }
        let state = &mut aggregate.identity;
        state.intents.remove(&key);
        state.unreadable_intents.remove(&key);
        state.created.insert(key, row.record.clone());
        Ok(true)
    }

    async fn observe_identity_change_receipt(
        &self,
        mob_id: &MobId,
        operation_id: &str,
    ) -> Result<Option<crate::identity::IdentityChangeReceipt>, MobStoreError> {
        if self.event_tx.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        Ok(self
            .aggregate
            .read()
            .await
            .identity
            .change_receipts
            .get(&(mob_id.clone(), operation_id.to_string()))
            .cloned())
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
        if self.event_tx.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        let aggregate = self.aggregate.read().await;
        Ok(created_row_observation(&aggregate.identity, &(mob_id.clone(), identity.clone()))?.1)
    }

    async fn observe_created_identities(
        &self,
        mob_id: &MobId,
        identities: &[AgentIdentity],
    ) -> Result<BTreeMap<AgentIdentity, crate::identity::CreatedIdentityObservation>, MobStoreError>
    {
        if self.event_tx.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        // One read of the store for the whole page of names.
        let aggregate = self.aggregate.read().await;
        let mut rows = BTreeMap::new();
        for identity in identities {
            if let Some(observation) =
                created_row_observation(&aggregate.identity, &(mob_id.clone(), identity.clone()))?.1
            {
                rows.insert(identity.clone(), observation);
            }
        }
        Ok(rows)
    }

    async fn purge_created_identity_rows(
        &self,
        write: &super::CreatedRowsPurgeWrite,
    ) -> Result<super::CreatedRowsPurge, MobStoreError> {
        if self.event_tx.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        write
            .receipt
            .validate()
            .map_err(|error| MobStoreError::Serialization(error.to_string()))?;
        // One aggregate guard covers the receipts and the rows: everything
        // is checked before anything changes, so a refusal leaves the store
        // as it was.
        let mut aggregate = self.aggregate.write().await;
        let mob_id = write.receipt.mob_id.clone();
        let receipt_key = (mob_id.clone(), write.receipt.operation_id.clone());
        if let Some(existing) = aggregate.identity.change_receipts.get(&receipt_key) {
            return Ok(if existing.request_digest == write.receipt.request_digest {
                super::CreatedRowsPurge::Replayed {
                    receipt: existing.clone(),
                }
            } else {
                super::CreatedRowsPurge::OperationReused {
                    receipt: existing.clone(),
                }
            });
        }
        let state = &aggregate.identity;
        // The rows the created identity scan reads: the created entries'
        // and the unreadable rows of schema version 2 and later.
        let keys: Vec<(MobId, AgentIdentity)> = state
            .created
            .keys()
            .chain(
                state
                    .unreadable_intents
                    .iter()
                    .filter(|(_, raw)| raw.created_domain)
                    .map(|(key, _)| key),
            )
            .filter(|key| key.0 == mob_id)
            .cloned()
            .collect();
        let mut rows = BTreeMap::new();
        for key in keys {
            if let (_, Some(observation)) = created_row_observation(state, &key)? {
                rows.insert(key.1, observation);
            }
        }
        if let Some(refusal) = super::created_rows_purge_refusal(write, &rows)? {
            return Ok(refusal);
        }
        let state = &mut aggregate.identity;
        for identity in rows.keys() {
            state.created.remove(&(mob_id.clone(), identity.clone()));
        }
        state
            .change_receipts
            .insert(receipt_key, write.receipt.clone());
        Ok(super::CreatedRowsPurge::Purged)
    }

    async fn read_member_binding_journal_from(
        &self,
        mob_id: &MobId,
        from_cursor: u64,
    ) -> Result<super::MemberBindingJournalRead, MobStoreError> {
        if self.event_tx.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        // One aggregate guard covers the journal and the intent rows; each
        // row is classified as `observe_identity_intent` classifies it.
        let aggregate = self.aggregate.read().await;
        let mut intent_rows = BTreeMap::new();
        for ((intent_mob_id, identity), record) in &aggregate.identity.intents {
            if intent_mob_id != mob_id {
                continue;
            }
            let observation = if record.mob_id != *mob_id || record.intent.identity() != identity {
                malformed_identity_record(
                    record,
                    "identity intent record does not match its physical mob/identity key",
                )?
            } else {
                classify_identity_record(record, IdentityIntentRecord::validate)?
            };
            if let Some(management) = super::intent_row_management(&observation) {
                intent_rows.insert(identity.clone(), management);
            }
        }
        // A created entry's row is MobMachine's to drive; a row this build
        // cannot read is unreadable.
        for (intent_mob_id, identity) in aggregate.identity.created.keys() {
            if intent_mob_id == mob_id {
                intent_rows.insert(
                    identity.clone(),
                    crate::runtime::MemberIdentityManagement::CreatedEntry,
                );
            }
        }
        for (intent_mob_id, identity) in aggregate.identity.unreadable_intents.keys() {
            if intent_mob_id == mob_id {
                intent_rows.insert(
                    identity.clone(),
                    crate::runtime::MemberIdentityManagement::IntentUnreadable,
                );
            }
        }
        // The log is in cursor order, so the tail starts at a binary search.
        let tail = aggregate
            .events
            .partition_point(|event| event.cursor < from_cursor);
        Ok(super::MemberBindingJournalRead {
            events: aggregate.events[tail..].to_vec(),
            intent_rows,
        })
    }

    async fn observe_identity_member_target(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<IdentityMemberTargetObservation, MobStoreError> {
        if self.event_tx.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        let aggregate = self.aggregate.read().await;
        Ok(identity_member_target_state(&aggregate.events, mob_id, identity).observation)
    }

    async fn commit_identity_member_spawned(
        &self,
        permit: &IdentityActuationPermit,
        event: &NewMobEvent,
    ) -> Result<IdentityMemberEventCommitOutcome, MobStoreError> {
        let Some(event_tx) = &self.event_tx else {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        };
        if let Err(error) = validate_mob_event_write_authority(&event.kind) {
            return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                evidence_digest: None,
                detail: error.to_string(),
            });
        }

        let mut aggregate = self.aggregate.write().await;
        // The clock is sampled only after this aggregate's writer lock is
        // held. A queued writer therefore cannot commit a lease that expired
        // while it waited for the target-local CAS.
        let observed_at_ms = match self.clock.now_ms() {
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
            mob_id: event.mob_id.clone(),
            kind: event.kind.clone(),
        };
        let Some(intent) = aggregate
            .identity
            .intents
            .get(&(permit.mob_id.clone(), permit.identity.clone()))
        else {
            return Ok(IdentityMemberEventCommitOutcome::Conflict {
                current: None,
                detail: "identity member commit observed no current intent".to_string(),
            });
        };
        let Some(lease) = aggregate
            .identity
            .leases
            .get(&(permit.mob_id.clone(), permit.identity.clone()))
        else {
            return Ok(IdentityMemberEventCommitOutcome::Conflict {
                current: None,
                detail: "identity member commit observed no current lease".to_string(),
            });
        };
        if let Err(outcome) = validate_identity_member_commit_authority(
            permit,
            intent,
            lease,
            &proposed,
            observed_at_ms,
        ) {
            return Ok(outcome);
        }

        let current =
            identity_member_target_state(&aggregate.events, &permit.mob_id, &permit.identity);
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
            return Ok(IdentityMemberEventCommitOutcome::Conflict {
                current: Some(current.observation),
                detail: "identity member target observation is stale".to_string(),
            });
        }
        if let Some(existing) = current.exact_current_spawn
            && existing.kind == proposed.kind
        {
            return Ok(IdentityMemberEventCommitOutcome::AlreadyExact { event: existing });
        }
        if !matches!(
            permit.target_observation,
            crate::identity::IdentityTargetObservationVersion::Absent { .. }
        ) {
            return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                evidence_digest: current
                    .observation
                    .target_precondition()
                    .and_then(|target| match target {
                        crate::identity::IdentityTargetObservationVersion::Version { version } => {
                            Some(version)
                        }
                        _ => None,
                    }),
                detail: "MemberSpawned append requires an exact absent-target witness".to_string(),
            });
        }

        let Some(cursor) = aggregate.checked_next_journal_cursor() else {
            return Ok(IdentityMemberEventCommitOutcome::RepairBlocked {
                evidence_digest: None,
                detail: "mob event cursor is exhausted".to_string(),
            });
        };
        let stored = MobEvent {
            cursor,
            timestamp: proposed.timestamp,
            mob_id: proposed.mob_id,
            kind: proposed.kind,
        };
        aggregate.events.push(stored.clone());
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        let _ = event_tx.send(stored.clone());
        drop(aggregate);
        Ok(IdentityMemberEventCommitOutcome::Applied { event: stored })
    }

    async fn observe_identity_wiring_target(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<IdentityWiringTargetObservation, MobStoreError> {
        if self.event_tx.is_none() {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        }
        let aggregate = self.aggregate.read().await;
        Ok(identity_wiring_target_state(&aggregate.events, mob_id, identity).observation)
    }

    async fn commit_identity_wiring_event(
        &self,
        permit: &IdentityActuationPermit,
        event: &NewMobEvent,
    ) -> Result<IdentityWiringEventCommitOutcome, MobStoreError> {
        let Some(event_tx) = &self.event_tx else {
            return Err(MobStoreError::IdentityMemberAtomicPersistenceUnavailable);
        };
        if let Err(error) = validate_mob_event_write_authority(&event.kind) {
            return Ok(IdentityWiringEventCommitOutcome::RepairBlocked {
                evidence_digest: None,
                detail: error.to_string(),
            });
        }

        let mut aggregate = self.aggregate.write().await;
        let observed_at_ms = match self.clock.now_ms() {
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
            mob_id: event.mob_id.clone(),
            kind: event.kind.clone(),
        };
        let Some(intent) = aggregate
            .identity
            .intents
            .get(&(permit.mob_id.clone(), permit.identity.clone()))
        else {
            return Ok(IdentityWiringEventCommitOutcome::Conflict {
                current: None,
                detail: "identity wiring commit observed no current intent".to_string(),
            });
        };
        let Some(lease) = aggregate
            .identity
            .leases
            .get(&(permit.mob_id.clone(), permit.identity.clone()))
        else {
            return Ok(IdentityWiringEventCommitOutcome::Conflict {
                current: None,
                detail: "identity wiring commit observed no current lease".to_string(),
            });
        };
        let (edge, adding) = match validate_identity_wiring_commit_authority(
            permit,
            intent,
            lease,
            &proposed,
            observed_at_ms,
        ) {
            Ok(validated) => validated,
            Err(outcome) => return Ok(outcome),
        };

        let current =
            identity_wiring_target_state(&aggregate.events, &permit.mob_id, &permit.identity);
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
        if current.observation.target_precondition().as_ref() != Some(&permit.target_observation) {
            return Ok(IdentityWiringEventCommitOutcome::Conflict {
                current: Some(current.observation),
                detail: "identity wiring target observation is stale".to_string(),
            });
        }
        if current.observation.contains(&edge) == adding {
            return Ok(IdentityWiringEventCommitOutcome::AlreadyExact {
                current: current.observation,
            });
        }

        let Some(cursor) = aggregate.checked_next_journal_cursor() else {
            return Ok(IdentityWiringEventCommitOutcome::RepairBlocked {
                evidence_digest: None,
                detail: "mob event cursor is exhausted".to_string(),
            });
        };
        let stored = MobEvent {
            cursor,
            timestamp: proposed.timestamp,
            mob_id: proposed.mob_id,
            kind: proposed.kind,
        };
        aggregate.events.push(stored.clone());
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        let _ = event_tx.send(stored.clone());
        drop(aggregate);
        Ok(IdentityWiringEventCommitOutcome::Applied { event: stored })
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl MobIdentityStatusStore for InMemoryMobIdentityStatusStore {
    async fn load_identity_convergence_status(
        &self,
        mob_id: &MobId,
        identity: &AgentIdentity,
    ) -> Result<IdentityStoredObservation<IdentityConvergenceStatus>, MobStoreError> {
        Ok(self
            .statuses
            .read()
            .await
            .get(&(mob_id.clone(), identity.clone()))
            .cloned()
            .map_or(
                IdentityStoredObservation::Missing,
                IdentityStoredObservation::Valid,
            ))
    }

    async fn list_identity_convergence_statuses(
        &self,
        mob_id: &MobId,
    ) -> Result<
        BTreeMap<AgentIdentity, IdentityStoredObservation<IdentityConvergenceStatus>>,
        MobStoreError,
    > {
        Ok(self
            .statuses
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
            .map(|((_, identity), status)| {
                (
                    identity.clone(),
                    IdentityStoredObservation::Valid(status.clone()),
                )
            })
            .collect())
    }

    async fn replace_identity_convergence_status(
        &self,
        mob_id: &MobId,
        status: &IdentityConvergenceStatus,
    ) -> Result<(), MobStoreError> {
        self.statuses
            .write()
            .await
            .insert((mob_id.clone(), status.identity.clone()), status.clone());
        Ok(())
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl MobRuntimeMetadataStore for InMemoryMobRuntimeMetadataStore {
    async fn load_supervisor_authority(
        &self,
        mob_id: &MobId,
    ) -> Result<Option<SupervisorAuthorityRecord>, MobStoreError> {
        Ok(self.supervisor_records.read().await.get(mob_id).cloned())
    }

    async fn put_callback_claim_verifier_if_absent(
        &self,
        mob_id: &MobId,
        verifier: &crate::MobClaimVerifier,
    ) -> Result<bool, MobStoreError> {
        let mut verifiers = self.callback_claim_verifiers.write().await;
        if verifiers.contains_key(mob_id) {
            return Ok(false);
        }
        verifiers.insert(mob_id.clone(), verifier.clone());
        Ok(true)
    }

    async fn load_callback_claim_verifier(
        &self,
        mob_id: &MobId,
    ) -> Result<Option<crate::MobClaimVerifier>, MobStoreError> {
        Ok(self
            .callback_claim_verifiers
            .read()
            .await
            .get(mob_id)
            .cloned())
    }

    async fn delete_callback_claim_verifier(&self, mob_id: &MobId) -> Result<bool, MobStoreError> {
        Ok(self
            .callback_claim_verifiers
            .write()
            .await
            .remove(mob_id)
            .is_some())
    }

    async fn put_supervisor_authority(
        &self,
        mob_id: &MobId,
        record: &SupervisorAuthorityRecord,
        authority: &SupervisorAuthorityPersistenceAuthority,
    ) -> Result<(), MobStoreError> {
        authority.verify_record(record)?;
        self.supervisor_records
            .write()
            .await
            .insert(mob_id.clone(), record.clone());
        Ok(())
    }

    async fn compare_and_put_supervisor_authority(
        &self,
        mob_id: &MobId,
        expected: &SupervisorAuthorityRecord,
        record: &SupervisorAuthorityRecord,
        authority: &SupervisorAuthorityPersistenceAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(record)?;
        let mut guard = self.supervisor_records.write().await;
        if guard.get(mob_id) != Some(expected) {
            return Ok(false);
        }
        guard.insert(mob_id.clone(), record.clone());
        Ok(true)
    }

    async fn put_supervisor_authority_if_absent(
        &self,
        mob_id: &MobId,
        record: &SupervisorAuthorityRecord,
        authority: &SupervisorAuthorityPersistenceAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(record)?;
        let mut guard = self.supervisor_records.write().await;
        if guard.contains_key(mob_id) {
            return Ok(false);
        }
        guard.insert(mob_id.clone(), record.clone());
        Ok(true)
    }

    async fn delete_supervisor_authority(
        &self,
        mob_id: &MobId,
        expected: &SupervisorAuthorityRecord,
        authority: &SupervisorAuthorityDeletionAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(expected)?;
        let mut guard = self.supervisor_records.write().await;
        if guard.get(mob_id) != Some(expected) {
            return Ok(false);
        }
        guard.remove(mob_id);
        Ok(true)
    }

    async fn load_mob_host_authority(
        &self,
        mob_id: &MobId,
        host_id: &str,
    ) -> Result<Option<MobHostAuthorityRecord>, MobStoreError> {
        Ok(self
            .host_authority_records
            .read()
            .await
            .get(&(mob_id.clone(), host_id.to_string()))
            .cloned())
    }

    async fn list_mob_host_authorities(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobHostAuthorityRecord>, MobStoreError> {
        Ok(self
            .host_authority_records
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
            .map(|(_, record)| record.clone())
            .collect())
    }

    async fn put_mob_host_authority(
        &self,
        mob_id: &MobId,
        record: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityPersistenceAuthority,
    ) -> Result<(), MobStoreError> {
        authority.verify_record(record)?;
        self.host_authority_records
            .write()
            .await
            .insert((mob_id.clone(), record.host_id.clone()), record.clone());
        Ok(())
    }

    async fn put_mob_host_authority_if_absent(
        &self,
        mob_id: &MobId,
        record: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityPersistenceAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(record)?;
        let key = (mob_id.clone(), record.host_id.clone());
        let mut guard = self.host_authority_records.write().await;
        if guard.contains_key(&key) {
            return Ok(false);
        }
        guard.insert(key, record.clone());
        Ok(true)
    }

    async fn compare_and_put_mob_host_authority(
        &self,
        mob_id: &MobId,
        expected: &MobHostAuthorityRecord,
        record: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityPersistenceAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(record)?;
        let key = (mob_id.clone(), record.host_id.clone());
        let mut guard = self.host_authority_records.write().await;
        if guard.get(&key) != Some(expected) {
            return Ok(false);
        }
        guard.insert(key, record.clone());
        Ok(true)
    }

    async fn delete_mob_host_authority(
        &self,
        mob_id: &MobId,
        expected: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityDeletionAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_record(expected)?;
        let key = (mob_id.clone(), expected.host_id.clone());
        let mut guard = self.host_authority_records.write().await;
        if guard.get(&key) != Some(expected) {
            return Ok(false);
        }
        guard.remove(&key);
        Ok(true)
    }

    async fn put_mob_host_binding_generation_highwater(
        &self,
        mob_id: &MobId,
        expected: &MobHostAuthorityRecord,
        authority: &MobHostAuthorityDeletionAuthority,
    ) -> Result<(), MobStoreError> {
        authority.verify_record(expected)?;
        let mut guard = self.host_binding_generation_highwaters.write().await;
        let highwater = guard
            .entry((mob_id.clone(), expected.host_id.clone()))
            .or_insert(0);
        *highwater = (*highwater).max(expected.binding_generation);
        Ok(())
    }

    async fn list_mob_host_binding_generation_highwaters(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<(String, u64)>, MobStoreError> {
        Ok(self
            .host_binding_generation_highwaters
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
            .map(|((_, host_id), generation)| (host_id.clone(), *generation))
            .collect())
    }

    async fn begin_member_operator_request(
        &self,
        mob_id: &MobId,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<MobMemberOperatorRequestBegin, MobStoreError> {
        record.validate_pending()?;
        let key = (mob_id.clone(), record.key());
        let mut guard = self.member_operator_requests.write().await;
        if let Some(existing) = guard.get(&key) {
            existing.validate()?;
            return Ok(MobMemberOperatorRequestBegin::Existing(existing.clone()));
        }
        let incarnation_rows = guard
            .keys()
            .filter(|(stored_mob, stored_key)| {
                stored_mob == mob_id
                    && stored_key.agent_identity == record.agent_identity
                    && stored_key.generation == record.generation
                    && stored_key.fence_token == record.fence_token
                    && stored_key.host_id == record.host_id
                    && stored_key.host_binding_generation == record.host_binding_generation
                    && stored_key.member_session_id == record.member_session_id
            })
            .count();
        if incarnation_rows >= super::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION {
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
        let mob_rows = guard
            .keys()
            .filter(|(stored_mob, ..)| stored_mob == mob_id)
            .count();
        if mob_rows >= super::MEMBER_OPERATOR_REQUEST_MAX_PER_MOB {
            return Err(MobStoreError::WriteFailed(format!(
                "member operator request quota exhausted for mob '{}' (max {})",
                mob_id,
                super::MEMBER_OPERATOR_REQUEST_MAX_PER_MOB,
            )));
        }
        guard.insert(key, record.clone());
        Ok(MobMemberOperatorRequestBegin::Started)
    }

    async fn load_member_operator_request(
        &self,
        mob_id: &MobId,
        key: &MobMemberOperatorRequestKey,
    ) -> Result<Option<MobMemberOperatorRequestRecord>, MobStoreError> {
        let record = self
            .member_operator_requests
            .read()
            .await
            .get(&(mob_id.clone(), key.clone()))
            .cloned();
        if let Some(record) = &record {
            record.validate()?;
        }
        Ok(record)
    }

    async fn compare_and_put_member_operator_request(
        &self,
        mob_id: &MobId,
        expected: &MobMemberOperatorRequestRecord,
        record: &MobMemberOperatorRequestRecord,
    ) -> Result<bool, MobStoreError> {
        expected.validate_terminal_transition(record)?;
        let key = (mob_id.clone(), expected.key());
        let mut guard = self.member_operator_requests.write().await;
        if guard.get(&key) != Some(expected) {
            return Ok(false);
        }
        guard.insert(key, record.clone());
        Ok(true)
    }

    async fn list_member_operator_requests(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobMemberOperatorRequestRecord>, MobStoreError> {
        let records = self
            .member_operator_requests
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
            .map(|(_, record)| record.clone())
            .collect::<Vec<_>>();
        for record in &records {
            record.validate()?;
        }
        Ok(records)
    }

    async fn prune_stale_member_operator_requests(
        &self,
        mob_id: &MobId,
        authority: &MobMemberOperatorPruneAuthority,
    ) -> Result<u64, MobStoreError> {
        let mut guard = self.member_operator_requests.write().await;
        for ((stored_mob_id, ..), record) in guard.iter() {
            if stored_mob_id == mob_id {
                record.validate()?;
            }
        }
        let before = guard.len();
        guard.retain(|(stored_mob_id, ..), record| {
            stored_mob_id != mob_id || authority.preserves(record)
        });
        u64::try_from(before - guard.len()).map_err(|_| {
            MobStoreError::Internal("member operator request prune count overflow".to_string())
        })
    }

    async fn delete_member_operator_requests(&self, mob_id: &MobId) -> Result<u64, MobStoreError> {
        let mut guard = self.member_operator_requests.write().await;
        let before = guard.len();
        guard.retain(|(stored_mob_id, _), _| stored_mob_id != mob_id);
        u64::try_from(before - guard.len()).map_err(|_| {
            MobStoreError::Internal("member operator request delete count overflow".to_string())
        })
    }

    async fn load_placed_spawn(
        &self,
        mob_id: &MobId,
        agent_identity: &str,
    ) -> Result<Option<MobPlacedSpawnCarrierRecord>, MobStoreError> {
        let record = self
            .placed_spawns
            .read()
            .await
            .get(&(mob_id.clone(), agent_identity.to_string()))
            .cloned();
        if let Some(record) = &record {
            record.validate_for_store_key(mob_id, agent_identity)?;
        }
        Ok(record)
    }

    async fn list_placed_spawns(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobPlacedSpawnCarrierRecord>, MobStoreError> {
        let mut keyed_records = self
            .placed_spawns
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
            .map(|((_, agent_identity), record)| (agent_identity.clone(), record.clone()))
            .collect::<Vec<_>>();
        keyed_records.sort_by(|left, right| left.0.cmp(&right.0));
        for (agent_identity, record) in &keyed_records {
            record.validate_for_store_key(mob_id, agent_identity)?;
        }
        let records = keyed_records
            .into_iter()
            .map(|(_, record)| record)
            .collect::<Vec<_>>();
        Ok(records)
    }

    async fn begin_placed_spawn_if_absent(
        &self,
        mob_id: &MobId,
        record: &MobPlacedSpawnCarrierRecord,
        authority: &MobPlacedSpawnPendingPersistenceAuthority,
    ) -> Result<BeginPlacedSpawnResult, MobStoreError> {
        record.validate_for_mob(mob_id)?;
        authority.verify_record(record)?;
        let key = (mob_id.clone(), record.agent_identity.clone());
        let mut guard = self.placed_spawns.write().await;
        let Some(existing) = guard.get(&key) else {
            guard.insert(key, record.clone());
            return Ok(BeginPlacedSpawnResult::Inserted);
        };
        existing.validate_for_store_key(mob_id, &record.agent_identity)?;
        if !existing.same_attempt_as(record) {
            return Ok(BeginPlacedSpawnResult::Conflict);
        }
        Ok(match existing.phase {
            PlacedSpawnCarrierPhase::Pending => BeginPlacedSpawnResult::ExistingExactPending,
            PlacedSpawnCarrierPhase::Committed(_) => BeginPlacedSpawnResult::ExistingExactCommitted,
        })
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
        let key = (mob_id.clone(), expected_pending.agent_identity.clone());
        let mut guard = self.placed_spawns.write().await;
        let Some(existing) = guard.get(&key) else {
            return Ok(CommitPlacedSpawnResult::Conflict);
        };
        existing.validate_for_store_key(mob_id, &expected_pending.agent_identity)?;
        if existing == committed {
            return Ok(CommitPlacedSpawnResult::AlreadyCommittedExact);
        }
        if existing == expected_pending {
            guard.insert(key, committed.clone());
            return Ok(CommitPlacedSpawnResult::Committed);
        }
        if existing.same_attempt_as(expected_pending)
            && matches!(existing.phase, PlacedSpawnCarrierPhase::Pending)
        {
            return Ok(CommitPlacedSpawnResult::StillPending);
        }
        Ok(CommitPlacedSpawnResult::Conflict)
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
        let key = (mob_id.clone(), expected.agent_identity.clone());
        let mut guard = self.placed_spawns.write().await;
        let Some(existing) = guard.get(&key) else {
            return Ok(PromotePlacedSpawnBindingResult::Conflict);
        };
        existing.validate_for_store_key(mob_id, &expected.agent_identity)?;
        if existing == promoted {
            return Ok(PromotePlacedSpawnBindingResult::AlreadyPromotedExact);
        }
        if existing != expected {
            return Ok(PromotePlacedSpawnBindingResult::Conflict);
        }
        guard.insert(key, promoted.clone());
        Ok(PromotePlacedSpawnBindingResult::Promoted)
    }

    async fn compare_and_delete_placed_spawn(
        &self,
        mob_id: &MobId,
        expected: &MobPlacedSpawnCarrierRecord,
        authority: &MobPlacedSpawnCleanupAuthority,
    ) -> Result<DeletePlacedSpawnResult, MobStoreError> {
        expected.validate_for_mob(mob_id)?;
        authority.verify_record(expected)?;
        let key = (mob_id.clone(), expected.agent_identity.clone());
        let mut guard = self.placed_spawns.write().await;
        match guard.get(&key) {
            None => Ok(DeletePlacedSpawnResult::AlreadyAbsent),
            Some(current) => {
                current.validate_for_store_key(mob_id, &expected.agent_identity)?;
                if current != expected {
                    return Ok(DeletePlacedSpawnResult::Conflict);
                }
                guard.remove(&key);
                Ok(DeletePlacedSpawnResult::Deleted)
            }
        }
    }

    async fn list_mob_operator_grants(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobOperatorGrantRecord>, MobStoreError> {
        Ok(self
            .operator_grants
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
            .map(|(_, record)| record.clone())
            .collect())
    }

    async fn put_mob_operator_grant(
        &self,
        mob_id: &MobId,
        record: &MobOperatorGrantRecord,
        authority: &MobOperatorGrantPersistenceAuthority,
    ) -> Result<(), MobStoreError> {
        authority.verify_record(record)?;
        self.operator_grants
            .write()
            .await
            .insert((mob_id.clone(), record.principal.clone()), record.clone());
        Ok(())
    }

    async fn delete_mob_operator_grant(
        &self,
        mob_id: &MobId,
        principal: &str,
        authority: &MobOperatorGrantDeletionAuthority,
    ) -> Result<bool, MobStoreError> {
        authority.verify_principal(principal)?;
        Ok(self
            .operator_grants
            .write()
            .await
            .remove(&(mob_id.clone(), principal.to_string()))
            .is_some())
    }

    async fn delete_mob_operator_grants(&self, mob_id: &MobId) -> Result<u64, MobStoreError> {
        let mut guard = self.operator_grants.write().await;
        let before = guard.len();
        guard.retain(|(stored_mob_id, _), _| stored_mob_id != mob_id);
        Ok((before - guard.len()) as u64)
    }

    async fn list_member_event_cursors(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobMemberEventCursorRecord>, MobStoreError> {
        Ok(self
            .member_event_cursors
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
            .map(|(_, record)| record.clone())
            .collect())
    }

    async fn put_member_event_cursor(
        &self,
        mob_id: &MobId,
        record: &MobMemberEventCursorRecord,
    ) -> Result<(), MobStoreError> {
        self.member_event_cursors.write().await.insert(
            (mob_id.clone(), record.agent_identity.clone()),
            record.clone(),
        );
        Ok(())
    }

    async fn delete_member_event_cursor(
        &self,
        mob_id: &MobId,
        agent_identity: &str,
    ) -> Result<bool, MobStoreError> {
        Ok(self
            .member_event_cursors
            .write()
            .await
            .remove(&(mob_id.clone(), agent_identity.to_string()))
            .is_some())
    }

    async fn delete_member_event_cursors(&self, mob_id: &MobId) -> Result<u64, MobStoreError> {
        let mut guard = self.member_event_cursors.write().await;
        let before = guard.len();
        guard.retain(|(stored_mob_id, _), _| stored_mob_id != mob_id);
        Ok((before - guard.len()) as u64)
    }

    async fn list_member_live_cleanup_records(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobMemberLiveCleanupRecord>, MobStoreError> {
        Ok(self
            .member_live_cleanup_records
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
            .map(|(_, record)| record.clone())
            .collect())
    }

    async fn put_member_live_cleanup_record_if_absent(
        &self,
        mob_id: &MobId,
        record: &MobMemberLiveCleanupRecord,
    ) -> Result<bool, MobStoreError> {
        let key = (mob_id.clone(), record.cleanup_id.clone());
        let mut records = self.member_live_cleanup_records.write().await;
        match records.get(&key) {
            Some(existing) if existing == record => Ok(false),
            Some(_) => Err(MobStoreError::Internal(format!(
                "member-live cleanup id '{}' was reused for a conflicting record",
                record.cleanup_id
            ))),
            None => {
                records.insert(key, record.clone());
                Ok(true)
            }
        }
    }

    async fn delete_member_live_cleanup_record(
        &self,
        mob_id: &MobId,
        expected: &MobMemberLiveCleanupRecord,
    ) -> Result<bool, MobStoreError> {
        let key = (mob_id.clone(), expected.cleanup_id.clone());
        let mut records = self.member_live_cleanup_records.write().await;
        match records.get(&key) {
            None => Ok(false),
            Some(current) if current == expected => {
                records.remove(&key);
                Ok(true)
            }
            Some(_) => Err(MobStoreError::Internal(format!(
                "member-live cleanup id '{}' no longer matches its expected immutable record",
                expected.cleanup_id
            ))),
        }
    }

    async fn list_forked_participant_member_associations(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<MobForkedParticipantMemberAssociation>, MobStoreError> {
        Ok(self
            .forked_participant_member_associations
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _), _)| stored_mob_id == mob_id)
            .map(|(_, record)| record.clone())
            .collect())
    }

    async fn put_forked_participant_member_association(
        &self,
        mob_id: &MobId,
        record: &MobForkedParticipantMemberAssociation,
    ) -> Result<(), MobStoreError> {
        let key = (mob_id.clone(), record.association_key.clone());
        self.forked_participant_member_associations
            .write()
            .await
            .insert(key, record.clone());
        Ok(())
    }

    async fn delete_forked_participant_member_association(
        &self,
        mob_id: &MobId,
        expected: &MobForkedParticipantMemberAssociation,
    ) -> Result<bool, MobStoreError> {
        let key = (mob_id.clone(), expected.association_key.clone());
        let mut records = self.forked_participant_member_associations.write().await;
        match records.get(&key) {
            None => Ok(false),
            Some(current) if current == expected => {
                records.remove(&key);
                Ok(true)
            }
            Some(_) => Err(MobStoreError::CasConflict(format!(
                "forked participant association '{}' no longer matches the expected record",
                expected.association_key
            ))),
        }
    }

    async fn list_external_binding_overlays(
        &self,
        mob_id: &MobId,
    ) -> Result<Vec<ExternalBindingOverlayRecord>, MobStoreError> {
        Ok(self
            .external_binding_overlays
            .read()
            .await
            .iter()
            .filter(|((stored_mob_id, _, _), _)| stored_mob_id == mob_id)
            .map(|(_, record)| record.clone())
            .collect())
    }

    async fn put_external_binding_overlay_if_absent(
        &self,
        mob_id: &MobId,
        record: &ExternalBindingOverlayRecord,
    ) -> Result<bool, MobStoreError> {
        let key = (
            mob_id.clone(),
            record.agent_identity.clone(),
            record.generation,
        );
        let mut overlays = self.external_binding_overlays.write().await;
        if overlays.contains_key(&key) {
            return Ok(false);
        }
        overlays.insert(key, record.clone());
        Ok(true)
    }

    async fn upsert_external_binding_overlay(
        &self,
        mob_id: &MobId,
        record: &ExternalBindingOverlayRecord,
    ) -> Result<(), MobStoreError> {
        let key = (
            mob_id.clone(),
            record.agent_identity.clone(),
            record.generation,
        );
        self.external_binding_overlays
            .write()
            .await
            .insert(key, record.clone());
        Ok(())
    }

    async fn compare_and_set_external_direct_bind(
        &self,
        mob_id: &MobId,
        expected: &ExternalBindingOverlayRecord,
        desired: &ExternalBindingOverlayRecord,
    ) -> Result<bool, MobStoreError> {
        let key = (
            mob_id.clone(),
            expected.agent_identity.clone(),
            expected.generation,
        );
        let mut overlays = self.external_binding_overlays.write().await;
        match overlays.get(&key) {
            Some(current) if current == desired => Ok(true),
            Some(current) if current == expected => {
                overlays.insert(key, desired.clone());
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn compare_and_delete_external_direct_bind(
        &self,
        mob_id: &MobId,
        expected: &ExternalBindingOverlayRecord,
    ) -> Result<bool, MobStoreError> {
        let key = (
            mob_id.clone(),
            expected.agent_identity.clone(),
            expected.generation,
        );
        let mut overlays = self.external_binding_overlays.write().await;
        match overlays.get(&key) {
            Some(current) if current == expected => {
                overlays.remove(&key);
                Ok(true)
            }
            None => Ok(true),
            _ => Ok(false),
        }
    }

    async fn delete_external_binding_overlay(
        &self,
        mob_id: &MobId,
        agent_identity: &AgentIdentity,
        generation: Generation,
    ) -> Result<(), MobStoreError> {
        self.external_binding_overlays.write().await.remove(&(
            mob_id.clone(),
            agent_identity.clone(),
            generation,
        ));
        Ok(())
    }

    async fn delete_external_binding_overlays(&self, mob_id: &MobId) -> Result<(), MobStoreError> {
        self.external_binding_overlays
            .write()
            .await
            .retain(|(stored_mob_id, _, _), _| stored_mob_id != mob_id);
        Ok(())
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl MobEventStore for InMemoryMobEventStore {
    async fn begin_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalDeliveryBeginOutcome, MobStoreError> {
        intent.validate()?;
        let key = (
            intent.mob_id.clone(),
            intent.identity.idempotency_key.clone(),
        );
        let mut aggregate = self.aggregate.write().await;
        if let Some(existing) = aggregate.external_deliveries.get(&key) {
            if existing.intent != *intent {
                return Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id.clone(),
                    idempotency_key: intent.identity.idempotency_key.clone(),
                    detail: "stored correlation, target kind, or action digest differs".to_string(),
                });
            }
            return Ok(match &existing.phase {
                MobExternalDeliveryPhase::Begun { repair } => {
                    MobExternalDeliveryBeginOutcome::ExistingBegun { repair: *repair }
                }
                MobExternalDeliveryPhase::Realizing { run_id, repair } => {
                    MobExternalDeliveryBeginOutcome::ExistingRealizing {
                        run_id: run_id.clone(),
                        repair: *repair,
                    }
                }
                MobExternalDeliveryPhase::Terminal { terminal } => {
                    MobExternalDeliveryBeginOutcome::ExistingTerminal(terminal.clone())
                }
            });
        }
        aggregate.external_deliveries.insert(
            key,
            MobExternalDeliveryRecord {
                intent: intent.clone(),
                phase: MobExternalDeliveryPhase::Begun {
                    repair: MobExternalDeliveryRepairState::default(),
                },
            },
        );
        Ok(MobExternalDeliveryBeginOutcome::Begun)
    }

    async fn complete_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
        terminal: &MobExternalDeliveryTerminal,
    ) -> Result<MobExternalDeliveryCompleteOutcome, MobStoreError> {
        intent.validate()?;
        validate_external_delivery_terminal(terminal)?;
        let key = (
            intent.mob_id.clone(),
            intent.identity.idempotency_key.clone(),
        );
        let mut aggregate = self.aggregate.write().await;
        let record = aggregate.external_deliveries.get_mut(&key).ok_or_else(|| {
            MobStoreError::NotFound(format!(
                "mob external delivery '{}'",
                intent.identity.idempotency_key
            ))
        })?;
        if record.intent != *intent {
            return Err(MobStoreError::ExternalDeliveryConflict {
                mob_id: intent.mob_id.clone(),
                idempotency_key: intent.identity.idempotency_key.clone(),
                detail: "terminal authority does not match stored admission".to_string(),
            });
        }
        match &record.phase {
            MobExternalDeliveryPhase::Begun { .. } => {
                record.phase = MobExternalDeliveryPhase::Terminal {
                    terminal: terminal.clone(),
                };
                Ok(MobExternalDeliveryCompleteOutcome::Completed)
            }
            MobExternalDeliveryPhase::Realizing { .. } => {
                Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id.clone(),
                    idempotency_key: intent.identity.idempotency_key.clone(),
                    detail: "realizing delivery requires run-bound completion authority"
                        .to_string(),
                })
            }
            MobExternalDeliveryPhase::Terminal { terminal: existing } if existing == terminal => {
                Ok(MobExternalDeliveryCompleteOutcome::AlreadyCompleted)
            }
            MobExternalDeliveryPhase::Terminal { .. } => {
                Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id.clone(),
                    idempotency_key: intent.identity.idempotency_key.clone(),
                    detail: "a different terminal is already committed".to_string(),
                })
            }
        }
    }

    async fn claim_external_delivery_realization(
        &self,
        commit: &MobExternalDeliveryRealizationCommit,
    ) -> Result<MobExternalDeliveryClaimOutcome, MobStoreError> {
        let intent = commit.intent();
        intent.validate()?;
        let key = (
            intent.mob_id.clone(),
            intent.identity.idempotency_key.clone(),
        );
        let mut aggregate = self.aggregate.write().await;
        let record = aggregate.external_deliveries.get_mut(&key).ok_or_else(|| {
            MobStoreError::NotFound(format!(
                "mob external delivery '{}'",
                intent.identity.idempotency_key
            ))
        })?;
        if record.intent != *intent {
            return Err(MobStoreError::ExternalDeliveryConflict {
                mob_id: intent.mob_id.clone(),
                idempotency_key: intent.identity.idempotency_key.clone(),
                detail: "realization authority does not match stored admission".to_string(),
            });
        }
        match &record.phase {
            MobExternalDeliveryPhase::Begun { repair } => {
                let repair = *repair;
                record.phase = MobExternalDeliveryPhase::Realizing {
                    run_id: commit.run_id().clone(),
                    repair,
                };
                Ok(MobExternalDeliveryClaimOutcome::Claimed)
            }
            MobExternalDeliveryPhase::Realizing { run_id, repair } => {
                if run_id != commit.run_id() {
                    return Err(MobStoreError::ExternalDeliveryConflict {
                        mob_id: intent.mob_id.clone(),
                        idempotency_key: intent.identity.idempotency_key.clone(),
                        detail: "external-delivery realization selected a different target run"
                            .to_string(),
                    });
                }
                Ok(MobExternalDeliveryClaimOutcome::ExistingRealizing {
                    run_id: run_id.clone(),
                    repair: *repair,
                })
            }
            MobExternalDeliveryPhase::Terminal { terminal } => Ok(
                MobExternalDeliveryClaimOutcome::ExistingTerminal(terminal.clone()),
            ),
        }
    }

    async fn complete_external_delivery_realization(
        &self,
        commit: &MobExternalDeliveryRealizerCompletionCommit,
    ) -> Result<MobExternalDeliveryCompleteOutcome, MobStoreError> {
        let intent = commit.intent();
        intent.validate()?;
        let key = (
            intent.mob_id.clone(),
            intent.identity.idempotency_key.clone(),
        );
        let mut aggregate = self.aggregate.write().await;
        let record = aggregate.external_deliveries.get_mut(&key).ok_or_else(|| {
            MobStoreError::NotFound(format!(
                "mob external delivery '{}'",
                intent.identity.idempotency_key
            ))
        })?;
        if record.intent != *intent {
            return Err(MobStoreError::ExternalDeliveryConflict {
                mob_id: intent.mob_id.clone(),
                idempotency_key: intent.identity.idempotency_key.clone(),
                detail: "realizer completion authority does not match stored admission".to_string(),
            });
        }
        match &record.phase {
            MobExternalDeliveryPhase::Realizing { run_id, .. } if run_id == commit.run_id() => {
                record.phase = MobExternalDeliveryPhase::Terminal {
                    terminal: MobExternalDeliveryTerminal::Completed,
                };
                Ok(MobExternalDeliveryCompleteOutcome::Completed)
            }
            MobExternalDeliveryPhase::Realizing { .. } => {
                Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id.clone(),
                    idempotency_key: intent.identity.idempotency_key.clone(),
                    detail: "realizer completion selected a different target run".to_string(),
                })
            }
            MobExternalDeliveryPhase::Terminal {
                terminal: MobExternalDeliveryTerminal::Completed,
            } => Ok(MobExternalDeliveryCompleteOutcome::AlreadyCompleted),
            MobExternalDeliveryPhase::Begun { .. } => {
                Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id.clone(),
                    idempotency_key: intent.identity.idempotency_key.clone(),
                    detail: "delivery has not crossed the realization fence".to_string(),
                })
            }
            MobExternalDeliveryPhase::Terminal { .. } => {
                Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id.clone(),
                    idempotency_key: intent.identity.idempotency_key.clone(),
                    detail: "a different terminal is already committed".to_string(),
                })
            }
        }
    }

    async fn abandon_external_delivery(
        &self,
        intent: &MobExternalDeliveryIntent,
        terminal: &MobExternalDeliveryTerminal,
    ) -> Result<MobExternalDeliveryAbandonOutcome, MobStoreError> {
        intent.validate()?;
        validate_external_delivery_terminal(terminal)?;
        let key = (
            intent.mob_id.clone(),
            intent.identity.idempotency_key.clone(),
        );
        let mut aggregate = self.aggregate.write().await;
        let record = aggregate.external_deliveries.get_mut(&key).ok_or_else(|| {
            MobStoreError::NotFound(format!(
                "mob external delivery '{}'",
                intent.identity.idempotency_key
            ))
        })?;
        if record.intent != *intent {
            return Err(MobStoreError::ExternalDeliveryConflict {
                mob_id: intent.mob_id.clone(),
                idempotency_key: intent.identity.idempotency_key.clone(),
                detail: "abandonment authority does not match stored admission".to_string(),
            });
        }
        match &record.phase {
            MobExternalDeliveryPhase::Begun { .. } => {
                record.phase = MobExternalDeliveryPhase::Terminal {
                    terminal: terminal.clone(),
                };
                Ok(MobExternalDeliveryAbandonOutcome::Abandoned)
            }
            MobExternalDeliveryPhase::Realizing { run_id, repair } => {
                Ok(MobExternalDeliveryAbandonOutcome::ExistingRealizing {
                    run_id: run_id.clone(),
                    repair: *repair,
                })
            }
            MobExternalDeliveryPhase::Terminal { terminal } => Ok(
                MobExternalDeliveryAbandonOutcome::ExistingTerminal(terminal.clone()),
            ),
        }
    }

    async fn resolve_external_delivery_after_realizer_fenced(
        &self,
        commit: &MobExternalDeliveryFencedResolutionCommit,
    ) -> Result<MobExternalDeliveryAbandonOutcome, MobStoreError> {
        let intent = commit.intent();
        let terminal = commit.terminal();
        intent.validate()?;
        validate_external_delivery_terminal(terminal)?;
        let key = (
            intent.mob_id.clone(),
            intent.identity.idempotency_key.clone(),
        );
        let mut aggregate = self.aggregate.write().await;
        let record = aggregate.external_deliveries.get_mut(&key).ok_or_else(|| {
            MobStoreError::NotFound(format!(
                "mob external delivery '{}'",
                intent.identity.idempotency_key
            ))
        })?;
        if record.intent != *intent {
            return Err(MobStoreError::ExternalDeliveryConflict {
                mob_id: intent.mob_id.clone(),
                idempotency_key: intent.identity.idempotency_key.clone(),
                detail: "owner-fenced resolution authority does not match stored admission"
                    .to_string(),
            });
        }
        match &record.phase {
            MobExternalDeliveryPhase::Begun { .. } => {
                Err(MobStoreError::ExternalDeliveryConflict {
                    mob_id: intent.mob_id.clone(),
                    idempotency_key: intent.identity.idempotency_key.clone(),
                    detail: "owner-fenced resolution requires a realizing delivery".to_string(),
                })
            }
            MobExternalDeliveryPhase::Realizing { run_id, .. } => {
                if run_id != commit.run_id() {
                    return Err(MobStoreError::ExternalDeliveryConflict {
                        mob_id: intent.mob_id.clone(),
                        idempotency_key: intent.identity.idempotency_key.clone(),
                        detail: "owner-fenced resolution selected a different target run"
                            .to_string(),
                    });
                }
                record.phase = MobExternalDeliveryPhase::Terminal {
                    terminal: terminal.clone(),
                };
                Ok(MobExternalDeliveryAbandonOutcome::Abandoned)
            }
            MobExternalDeliveryPhase::Terminal { terminal } => Ok(
                MobExternalDeliveryAbandonOutcome::ExistingTerminal(terminal.clone()),
            ),
        }
    }

    async fn schedule_external_delivery_repair(
        &self,
        intent: &MobExternalDeliveryIntent,
    ) -> Result<MobExternalDeliveryRepairOutcome, MobStoreError> {
        intent.validate()?;
        let key = (
            intent.mob_id.clone(),
            intent.identity.idempotency_key.clone(),
        );
        let mut aggregate = self.aggregate.write().await;
        let record = aggregate.external_deliveries.get_mut(&key).ok_or_else(|| {
            MobStoreError::NotFound(format!(
                "mob external delivery '{}'",
                intent.identity.idempotency_key
            ))
        })?;
        if record.intent != *intent {
            return Err(MobStoreError::ExternalDeliveryConflict {
                mob_id: intent.mob_id.clone(),
                idempotency_key: intent.identity.idempotency_key.clone(),
                detail: "repair authority does not match stored admission".to_string(),
            });
        }
        match &mut record.phase {
            MobExternalDeliveryPhase::Begun { repair } => {
                *repair = next_external_delivery_repair_state(
                    *repair,
                    external_delivery_repair_now_ms()?,
                );
                Ok(MobExternalDeliveryRepairOutcome::Scheduled(*repair))
            }
            MobExternalDeliveryPhase::Realizing { repair, .. } => {
                *repair = next_external_delivery_repair_state(
                    *repair,
                    external_delivery_repair_now_ms()?,
                );
                Ok(MobExternalDeliveryRepairOutcome::Scheduled(*repair))
            }
            MobExternalDeliveryPhase::Terminal { terminal } => Ok(
                MobExternalDeliveryRepairOutcome::ExistingTerminal(terminal.clone()),
            ),
        }
    }

    async fn load_external_delivery(
        &self,
        mob_id: &MobId,
        idempotency_key: &str,
    ) -> Result<Option<MobExternalDeliveryRecord>, MobStoreError> {
        Ok(self
            .aggregate
            .read()
            .await
            .external_deliveries
            .get(&(mob_id.clone(), idempotency_key.to_string()))
            .cloned())
    }

    async fn append(&self, event: NewMobEvent) -> Result<MobEvent, MobStoreError> {
        validate_mob_event_write_authority(&event.kind)?;

        #[cfg(any(test, feature = "test-support"))]
        if matches!(&event.kind, MobEventKind::MembersUnwired { .. })
            && self
                .fail_next_members_unwired_before_append
                .swap(false, Ordering::Relaxed)
        {
            self.arm_members_unwired_reconciliation_read_failures();
            return Err(MobStoreError::Internal(
                "forced mob event store MembersUnwired failure before append".to_string(),
            ));
        }

        #[cfg(any(test, feature = "test-support"))]
        if let Some(error) = self.forced_append_error(&event) {
            return Err(error);
        }

        let mut aggregate = self.aggregate.write().await;
        validate_initial_mob_created_events(&aggregate.events, std::slice::from_ref(&event))?;
        refuse_raw_creation_over_record(aggregate.creation.as_ref(), std::slice::from_ref(&event))?;
        let record_head = aggregate.record_head();
        let events = &mut aggregate.events;
        let cursor = next_journal_cursor(events, record_head);
        let stored = MobEvent {
            cursor,
            timestamp: event.timestamp.unwrap_or_else(Utc::now),
            mob_id: event.mob_id,
            kind: event.kind,
        };
        events.push(stored.clone());
        #[cfg(test)]
        self.pass_broadcast_test_gate().await;
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        let _ = self.event_tx.send(stored.clone());
        drop(aggregate);
        #[cfg(any(test, feature = "test-support"))]
        if matches!(&stored.kind, MobEventKind::MembersUnwired { .. })
            && self
                .fail_next_members_unwired_after_append
                .swap(false, Ordering::Relaxed)
        {
            self.arm_members_unwired_reconciliation_read_failures();
            return Err(MobStoreError::Internal(
                "forced mob event store MembersUnwired lost append acknowledgement".to_string(),
            ));
        }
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

        let mut aggregate = self.aggregate.write().await;
        let record_head = aggregate.record_head();
        let events = &mut aggregate.events;
        if events.iter().any(|existing| {
            existing.mob_id == mob_id
                && terminal_event_identity(&existing.kind).is_some_and(
                    |(existing_run_id, existing_flow_id)| {
                        existing_run_id == &run_id && existing_flow_id == &flow_id
                    },
                )
        }) {
            return Ok(None);
        }

        let cursor = next_journal_cursor(events, record_head);
        let stored = MobEvent {
            cursor,
            timestamp: event.timestamp.unwrap_or_else(Utc::now),
            mob_id: event.mob_id,
            kind: event.kind,
        };
        events.push(stored.clone());
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        let _ = self.event_tx.send(stored.clone());
        drop(aggregate);
        Ok(Some(stored))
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

        let mut aggregate = self.aggregate.write().await;
        let record_head = aggregate.record_head();
        let events = &mut aggregate.events;
        let mut exact_replay = false;
        for existing in events.iter() {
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
        if exact_replay {
            return Ok(None);
        }

        let cursor = next_journal_cursor(events, record_head);
        let stored = MobEvent {
            cursor,
            timestamp: event.timestamp.unwrap_or_else(Utc::now),
            mob_id: event.mob_id,
            kind: event.kind,
        };
        events.push(stored.clone());
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        let _ = self.event_tx.send(stored.clone());
        drop(aggregate);
        Ok(Some(stored))
    }

    async fn append_fork_job_terminal_if_absent(
        &self,
        event: NewMobEvent,
    ) -> Result<Option<MobEvent>, MobStoreError> {
        validate_mob_event_write_authority(&event.kind)?;
        let mut aggregate = self.aggregate.write().await;
        let record_head = aggregate.record_head();
        let events = &mut aggregate.events;
        let mut scan = super::ForkJobTerminalScan::new(&event)?;
        for existing in events.iter() {
            scan.observe(existing);
        }
        if scan.finish()? {
            return Ok(None);
        }

        let cursor = next_journal_cursor(events, record_head);
        let stored = MobEvent {
            cursor,
            timestamp: event.timestamp.unwrap_or_else(Utc::now),
            mob_id: event.mob_id,
            kind: event.kind,
        };
        events.push(stored.clone());
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        let _ = self.event_tx.send(stored.clone());
        drop(aggregate);
        Ok(Some(stored))
    }

    async fn append_batch(&self, batch: Vec<NewMobEvent>) -> Result<Vec<MobEvent>, MobStoreError> {
        for event in &batch {
            validate_mob_event_write_authority(&event.kind)?;
        }

        #[cfg(any(test, feature = "test-support"))]
        if let Some(error) = batch
            .iter()
            .find_map(|event| self.forced_append_error(event))
        {
            return Err(error);
        }

        let mut aggregate = self.aggregate.write().await;
        validate_initial_mob_created_events(&aggregate.events, &batch)?;
        refuse_raw_creation_over_record(aggregate.creation.as_ref(), &batch)?;
        let record_head = aggregate.record_head();
        let events = &mut aggregate.events;
        let mut results = Vec::with_capacity(batch.len());
        for event in batch {
            let cursor = next_journal_cursor(events, record_head);
            let stored = MobEvent {
                cursor,
                timestamp: event.timestamp.unwrap_or_else(Utc::now),
                mob_id: event.mob_id,
                kind: event.kind,
            };
            events.push(stored.clone());
            results.push(stored);
        }
        // Broadcast under the write lock so live subscribers see appends in
        // cursor order; `send` never blocks.
        for event in &results {
            let _ = self.event_tx.send(event.clone());
        }
        drop(aggregate);
        Ok(results)
    }

    async fn poll(&self, after_cursor: u64, limit: usize) -> Result<Vec<MobEvent>, MobStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if Self::consume_read_failure(&self.active_reconciliation_poll_failures) {
            return Err(MobStoreError::Internal(
                "forced mob event store reconciliation poll failure".to_string(),
            ));
        }
        #[cfg(any(test, feature = "test-support"))]
        if self.fail_reads_by_cursor.load(Ordering::Relaxed) {
            return Err(MobStoreError::Internal(
                "forced mob event store read-by-cursor failure".to_string(),
            ));
        }
        let aggregate = self.aggregate.read().await;
        let events = &aggregate.events;
        // Cursors only grow along the log (an append takes the journal's
        // last cursor plus one; prune and clear keep the order), so the
        // first event after the cursor is found by binary search instead of
        // a scan from the start. The log holds events only, so the limit
        // counts events: a host's record in the range takes a cursor and is
        // not in this vector.
        let start = events.partition_point(|event| event.cursor <= after_cursor);
        Ok(events[start..].iter().take(limit).cloned().collect())
    }

    async fn replay_all(&self) -> Result<Vec<MobEvent>, MobStoreError> {
        Ok(self.aggregate.read().await.events.clone())
    }

    async fn append_record(
        &self,
        record: NewMobJournalRecord,
    ) -> Result<MobJournalRecord, MobStoreError> {
        let mut aggregate = self.aggregate.write().await;
        // A record takes the journal's next cursor, as an event does.
        let Some(cursor) = aggregate.checked_next_journal_cursor() else {
            return Err(MobStoreError::Internal(
                "mob event cursor is exhausted".to_string(),
            ));
        };
        let stored = MobJournalRecord {
            cursor,
            timestamp: record.timestamp.unwrap_or_else(Utc::now),
            mob_id: record.mob_id,
            kind: record.kind,
        };
        aggregate.records.push(stored.clone());
        // A record is not an event: nothing is sent to event subscribers.
        Ok(stored)
    }

    async fn replay_journal(&self) -> Result<MobJournal, MobStoreError> {
        let aggregate = self.aggregate.read().await;
        Ok(MobJournal::new(
            aggregate.events.clone(),
            aggregate.records.clone(),
        ))
    }

    async fn latest_cursor(&self) -> Result<u64, MobStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if Self::consume_read_failure(&self.active_reconciliation_latest_cursor_failures) {
            return Err(MobStoreError::Internal(
                "forced mob event store reconciliation latest-cursor failure".to_string(),
            ));
        }
        #[cfg(any(test, feature = "test-support"))]
        if self.fail_latest_cursor_reads.load(Ordering::Relaxed) {
            return Err(MobStoreError::Internal(
                "forced mob event store latest-cursor failure".to_string(),
            ));
        }
        let aggregate = self.aggregate.read().await;
        Ok(aggregate.journal_head())
    }

    fn subscribe(&self) -> Result<super::MobEventReceiver, MobStoreError> {
        Ok(self.event_tx.subscribe())
    }

    async fn clear(&self) -> Result<(), MobStoreError> {
        #[cfg(any(test, feature = "test-support"))]
        if self.fail_clear.load(Ordering::Relaxed) {
            return Err(MobStoreError::Internal(
                "forced mob event store clear failure".to_string(),
            ));
        }

        let mut aggregate = self.aggregate.write().await;
        aggregate.events.clear();
        aggregate.records.clear();
        finalize_creation_in_memory(&mut aggregate.creation);
        Ok(())
    }

    async fn prune(&self, older_than: DateTime<Utc>) -> Result<u64, MobStoreError> {
        let mut aggregate = self.aggregate.write().await;
        // A host's record is never pruned: it is replayed into the mob's
        // machine state at every start.
        let events = &mut aggregate.events;
        let before = events.len();
        events.retain(|event| {
            identity_structural_projection_is_anchor(&event.kind) || event.timestamp >= older_than
        });
        Ok((before - events.len()) as u64)
    }
}

/// In-memory run store.
#[derive(Debug, Default)]
pub struct InMemoryMobRunStore {
    pub(super) runs: Arc<RwLock<IndexMap<RunId, MobRun>>>,
    pub(super) remote_turn_intents: Arc<RwLock<BTreeMap<(RunId, u64), MobRunRemoteTurnIntent>>>,
    pub(super) remote_turn_receipts: Arc<RwLock<BTreeMap<(RunId, u64), MobRunRemoteTurnReceipt>>>,
}

impl InMemoryMobRunStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl MobRunStore for InMemoryMobRunStore {
    async fn create_run(&self, run: MobRun) -> Result<(), MobStoreError> {
        let mut runs = self.runs.write().await;
        if runs.contains_key(&run.run_id) {
            return Err(MobStoreError::Internal(format!(
                "run already exists: {}",
                run.run_id
            )));
        }
        validate_authorized_run_projection(&run)?;
        runs.insert(run.run_id.clone(), run);
        Ok(())
    }

    async fn get_run(&self, run_id: &RunId) -> Result<Option<MobRun>, MobStoreError> {
        Ok(self.runs.read().await.get(run_id).cloned())
    }

    async fn list_runs(
        &self,
        mob_id: &MobId,
        flow_id: Option<&FlowId>,
    ) -> Result<Vec<MobRun>, MobStoreError> {
        Ok(self
            .runs
            .read()
            .await
            .values()
            .filter(|run| {
                run.mob_id == *mob_id
                    && flow_id.is_none_or(|expected_flow_id| run.flow_id == *expected_flow_id)
            })
            .cloned()
            .collect())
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
        let runs = self.runs.read().await;
        let run = runs
            .get(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run '{run_id}'")))?;
        intent
            .validate_for(run_id, &run.mob_id)
            .map_err(MobStoreError::Internal)?;
        drop(runs);
        let key = (run_id.clone(), intent.obligation.dispatch_sequence);
        let mut intents = self.remote_turn_intents.write().await;
        match intents.get(&key) {
            Some(existing) if existing == intent => Ok(false),
            Some(_) => Err(MobStoreError::Internal(format!(
                "remote-turn intent sequence {} conflicts for run '{run_id}'",
                intent.obligation.dispatch_sequence
            ))),
            None => {
                intents.insert(key, intent.clone());
                Ok(true)
            }
        }
    }

    async fn delete_remote_turn_intent(
        &self,
        run_id: &RunId,
        dispatch_sequence: u64,
    ) -> Result<bool, MobStoreError> {
        Ok(self
            .remote_turn_intents
            .write()
            .await
            .remove(&(run_id.clone(), dispatch_sequence))
            .is_some())
    }

    async fn list_remote_turn_intents(
        &self,
        run_id: &RunId,
    ) -> Result<Vec<MobRunRemoteTurnIntent>, MobStoreError> {
        Ok(self
            .remote_turn_intents
            .read()
            .await
            .iter()
            .filter(|((intent_run_id, _), _)| intent_run_id == run_id)
            .map(|(_, intent)| intent.clone())
            .collect())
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
        let runs = self.runs.read().await;
        let run = runs
            .get(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run '{run_id}'")))?;
        let intents = self.remote_turn_intents.read().await;
        let intent = intents
            .get(&(run_id.clone(), receipt.obligation.dispatch_sequence))
            .ok_or_else(|| {
                MobStoreError::Internal(
                    "remote-turn receipt has no exact durable intent".to_string(),
                )
            })?;
        receipt
            .validate_for(run_id, &run.mob_id, intent)
            .map_err(MobStoreError::Internal)?;
        drop(intents);
        drop(runs);
        let key = (run_id.clone(), receipt.obligation.dispatch_sequence);
        let mut receipts = self.remote_turn_receipts.write().await;
        match receipts.get(&key) {
            Some(existing) if existing == receipt => Ok(false),
            Some(_) => Err(MobStoreError::Internal(format!(
                "remote-turn receipt sequence {} conflicts for run '{run_id}'",
                receipt.obligation.dispatch_sequence
            ))),
            None => {
                receipts.insert(key, receipt.clone());
                Ok(true)
            }
        }
    }

    async fn list_remote_turn_receipts(
        &self,
        run_id: &RunId,
    ) -> Result<Vec<MobRunRemoteTurnReceipt>, MobStoreError> {
        Ok(self
            .remote_turn_receipts
            .read()
            .await
            .iter()
            .filter(|((receipt_run_id, _), _)| receipt_run_id == run_id)
            .map(|(_, receipt)| receipt.clone())
            .collect())
    }

    async fn delete_remote_turn_receipt(
        &self,
        run_id: &RunId,
        dispatch_sequence: u64,
    ) -> Result<bool, MobStoreError> {
        Ok(self
            .remote_turn_receipts
            .write()
            .await
            .remove(&(run_id.clone(), dispatch_sequence))
            .is_some())
    }

    async fn cas_flow_state_with_authority(
        &self,
        run_id: &RunId,
        expected: &flow_run::State,
        next: &flow_run::State,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let mut runs = self.runs.write().await;
        let Some(run) = runs.get_mut(run_id) else {
            return Ok(false);
        };
        if &run.flow_state != expected {
            return Ok(false);
        }
        let next_state = next.clone();
        let next_run = apply_flow_authority_update(run, authority_inputs, move |candidate| {
            candidate.flow_state = next_state;
            Ok(())
        })?;
        *run = next_run;
        Ok(true)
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
        let mut runs = self.runs.write().await;
        let Some(run) = runs.get_mut(run_id) else {
            return Ok(false);
        };
        let current_terminal = mob_machine_run_status_is_terminal(run_id, &run.status)
            .map_err(|error| MobStoreError::Internal(error.to_string()))?;
        if run.status != expected_status
            || current_terminal
            || &run.flow_state != expected_flow_state
        {
            return Ok(false);
        }
        let next_flow_state = next_flow_state.clone();
        let terminal = mob_machine_run_status_is_terminal(run_id, &next_status)
            .map_err(|error| MobStoreError::Internal(error.to_string()))?;
        let next_run = apply_flow_authority_update(run, authority_inputs, move |candidate| {
            candidate.status = next_status;
            candidate.flow_state = next_flow_state;
            if terminal && candidate.completed_at.is_none() {
                candidate.completed_at = Some(Utc::now());
            }
            Ok(())
        })?;
        *run = next_run;
        Ok(true)
    }

    async fn append_step_entry_with_authority(
        &self,
        run_id: &RunId,
        entry: StepLedgerEntry,
        authority: MobRunProvenanceAuthority,
    ) -> Result<(), MobStoreError> {
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        authority
            .validate_step_entry(run, &entry)
            .map_err(|error| MobStoreError::Internal(error.to_string()))?;
        let mut candidate = run.clone();
        candidate.step_ledger.push(entry);
        validate_authorized_run_projection(&candidate)?;
        *run = candidate;
        Ok(())
    }

    async fn append_step_entry_if_absent_with_authority(
        &self,
        run_id: &RunId,
        entry: StepLedgerEntry,
        authority: MobRunProvenanceAuthority,
    ) -> Result<bool, MobStoreError> {
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        authority
            .validate_step_entry(run, &entry)
            .map_err(|error| MobStoreError::Internal(error.to_string()))?;
        let is_duplicate = run.step_ledger.iter().any(|existing| {
            existing.step_id == entry.step_id
                && existing.agent_identity == entry.agent_identity
                && existing.status == entry.status
        });
        if is_duplicate {
            return Ok(false);
        }
        let mut candidate = run.clone();
        candidate.step_ledger.push(entry);
        validate_authorized_run_projection(&candidate)?;
        *run = candidate;
        Ok(true)
    }

    async fn append_failure_entry_with_authority(
        &self,
        run_id: &RunId,
        entry: FailureLedgerEntry,
        authority: MobRunProvenanceAuthority,
    ) -> Result<(), MobStoreError> {
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        authority
            .validate_failure_entry(run, &entry)
            .map_err(|error| MobStoreError::Internal(error.to_string()))?;
        let mut candidate = run.clone();
        candidate.failure_ledger.push(entry);
        validate_authorized_run_projection(&candidate)?;
        *run = candidate;
        Ok(())
    }

    async fn append_failure_entry_if_absent_with_authority(
        &self,
        run_id: &RunId,
        entry: FailureLedgerEntry,
        authority: MobRunProvenanceAuthority,
    ) -> Result<bool, MobStoreError> {
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        authority
            .validate_failure_entry(run, &entry)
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
        let mut candidate = run.clone();
        candidate.failure_ledger.push(entry);
        validate_authorized_run_projection(&candidate)?;
        *run = candidate;
        Ok(true)
    }

    async fn cas_frame_state_with_authority(
        &self,
        run_id: &RunId,
        frame_id: &FrameId,
        expected: Option<&FrameSnapshot>,
        next: FrameSnapshot,
        authority_inputs: Vec<mob_dsl::MobMachineInput>,
    ) -> Result<bool, MobStoreError> {
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        let current = run.frames.get(frame_id);
        match (expected, current) {
            (None, None) => {
                let frame_id = frame_id.clone();
                let next_run =
                    apply_flow_authority_update(run, authority_inputs, move |candidate| {
                        candidate.frames.insert(frame_id, next);
                        Ok(())
                    })?;
                *run = next_run;
                Ok(true)
            }
            (Some(exp), Some(cur)) if exp == cur => {
                let frame_id = frame_id.clone();
                let next_run =
                    apply_flow_authority_update(run, authority_inputs, move |candidate| {
                        candidate.frames.insert(frame_id, next);
                        Ok(())
                    })?;
                *run = next_run;
                Ok(true)
            }
            _ => Ok(false),
        }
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
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        if &run.flow_state != expected_run_state {
            return Ok(false);
        }
        if run.frames.get(frame_id) != Some(expected_frame) {
            return Ok(false);
        }
        let frame_id = frame_id.clone();
        let next_run = apply_flow_authority_update(run, authority_inputs, move |candidate| {
            candidate.flow_state = next_run_state;
            candidate.frames.insert(frame_id, next_frame);
            Ok(())
        })?;
        *run = next_run;
        Ok(true)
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
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        if run.frames.get(frame_id) != Some(expected_frame) {
            return Ok(false);
        }
        let frame_id = frame_id.clone();
        let loop_context = loop_context.map(|(loop_id, iteration)| (loop_id.clone(), iteration));
        let next_run = apply_flow_authority_update(run, authority_inputs, move |candidate| {
            candidate.frames.insert(frame_id, next_frame);
            match loop_context {
                None => {
                    candidate.root_step_outputs.insert(
                        crate::ids::StepId::from(step_output_key.as_str()),
                        step_output,
                    );
                }
                Some((loop_id, iteration)) => {
                    let iteration_index = usize::try_from(iteration).map_err(|_| {
                        MobStoreError::Internal(format!(
                            "loop iteration index {iteration} exceeds usize::MAX on this target"
                        ))
                    })?;
                    let vec = candidate
                        .loop_iteration_outputs
                        .entry(loop_id.clone())
                        .or_default();
                    while vec.len() <= iteration_index {
                        vec.push(IndexMap::new());
                    }
                    vec[iteration_index].insert(
                        crate::ids::StepId::from(step_output_key.as_str()),
                        step_output,
                    );
                }
            }
            Ok(())
        })?;
        *run = next_run;
        Ok(true)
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
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        if &run.flow_state != expected_run_state {
            return Ok(false);
        }
        if run.frames.get(frame_id) != Some(expected_frame) {
            return Ok(false);
        }
        if run.loops.contains_key(loop_instance_id) {
            return Ok(false);
        }
        let frame_id = frame_id.clone();
        let loop_instance_id = loop_instance_id.clone();
        let next_run = apply_flow_authority_update(run, authority_inputs, move |candidate| {
            candidate.flow_state = next_run_state;
            candidate.frames.insert(frame_id, next_frame);
            candidate.loops.insert(loop_instance_id, initial_loop);
            Ok(())
        })?;
        *run = next_run;
        Ok(true)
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
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        if &run.flow_state != expected_run_state {
            return Ok(false);
        }
        if run.loops.get(loop_instance_id) != Some(expected_loop) {
            return Ok(false);
        }
        let loop_instance_id = loop_instance_id.clone();
        let next_run = apply_flow_authority_update(run, authority_inputs, move |candidate| {
            candidate.flow_state = next_run_state;
            candidate.loops.insert(loop_instance_id, next_loop);
            Ok(())
        })?;
        *run = next_run;
        Ok(true)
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
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        if &run.flow_state != expected_run_state {
            return Ok(false);
        }
        if run.loops.get(loop_instance_id) != Some(expected_loop) {
            return Ok(false);
        }
        if run.frames.contains_key(frame_id) {
            return Ok(false);
        }
        let frame_id = frame_id.clone();
        let loop_instance_id = loop_instance_id.clone();
        let next_run = apply_flow_authority_update(run, authority_inputs, move |candidate| {
            candidate.flow_state = next_run_state;
            candidate.loops.insert(loop_instance_id, next_loop);
            candidate.frames.insert(frame_id, initial_frame);
            if !candidate.loop_iteration_ledger.iter().any(|existing| {
                existing.loop_instance_id == ledger_entry.loop_instance_id
                    && existing.iteration == ledger_entry.iteration
                    && existing.frame_id == ledger_entry.frame_id
            }) {
                candidate.loop_iteration_ledger.push(ledger_entry);
            }
            Ok(())
        })?;
        *run = next_run;
        Ok(true)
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
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        if &run.flow_state != expected_run_state {
            return Ok(false);
        }
        if run.loops.get(loop_instance_id) != Some(expected_loop) {
            return Ok(false);
        }
        if run.frames.get(frame_id) != Some(expected_frame) {
            return Ok(false);
        }
        let frame_id = frame_id.clone();
        let loop_instance_id = loop_instance_id.clone();
        let next_run = apply_flow_authority_update(run, authority_inputs, move |candidate| {
            candidate.flow_state = next_run_state;
            candidate.loops.insert(loop_instance_id, next_loop);
            candidate.frames.insert(frame_id, next_frame);
            Ok(())
        })?;
        *run = next_run;
        Ok(true)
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
        let mut runs = self.runs.write().await;
        let run = runs
            .get_mut(run_id)
            .ok_or_else(|| MobStoreError::NotFound(format!("run not found: {run_id}")))?;
        if &run.flow_state != expected_run_state {
            return Ok(false);
        }
        if run.loops.get(loop_instance_id) != Some(expected_loop) {
            return Ok(false);
        }
        if run.frames.get(frame_id) != Some(expected_frame) {
            return Ok(false);
        }
        let frame_id = frame_id.clone();
        let loop_instance_id = loop_instance_id.clone();
        let next_run = apply_flow_authority_update(run, authority_inputs, move |candidate| {
            candidate.flow_state = next_run_state;
            candidate.loops.insert(loop_instance_id, next_loop);
            candidate.frames.insert(frame_id, next_frame);
            Ok(())
        })?;
        *run = next_run;
        Ok(true)
    }
}

/// In-memory spec store with revision CAS semantics.
#[derive(Debug, Default)]
pub struct InMemoryMobSpecStore {
    pub(super) specs: Arc<RwLock<BTreeMap<MobId, (MobDefinition, u64)>>>,
}

impl InMemoryMobSpecStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl MobSpecStore for InMemoryMobSpecStore {
    async fn put_spec(
        &self,
        mob_id: &MobId,
        definition: &MobDefinition,
        revision: Option<u64>,
    ) -> Result<u64, MobStoreError> {
        let mut specs = self.specs.write().await;
        let current_revision = specs.get(mob_id).map_or(0, |(_, rev)| *rev);
        if let Some(expected) = revision
            && expected != current_revision
        {
            return Err(MobStoreError::SpecRevisionConflict {
                mob_id: mob_id.clone(),
                expected: revision,
                actual: current_revision,
            });
        }

        let next_revision = current_revision + 1;
        specs.insert(mob_id.clone(), (definition.clone(), next_revision));
        Ok(next_revision)
    }

    async fn get_spec(
        &self,
        mob_id: &MobId,
    ) -> Result<Option<(MobDefinition, u64)>, MobStoreError> {
        Ok(self.specs.read().await.get(mob_id).cloned())
    }

    async fn list_specs(&self) -> Result<Vec<MobId>, MobStoreError> {
        Ok(self.specs.read().await.keys().cloned().collect())
    }

    async fn delete_spec(
        &self,
        mob_id: &MobId,
        revision: Option<u64>,
    ) -> Result<bool, MobStoreError> {
        let mut specs = self.specs.write().await;
        let Some((_, current_revision)) = specs.get(mob_id) else {
            return Ok(false);
        };

        if let Some(expected) = revision
            && expected != *current_revision
        {
            return Ok(false);
        }

        specs.remove(mob_id);
        Ok(true)
    }
}

/// In-memory forked-participant capability store.
///
/// Same contract as the SQLite backend: insert is unique on both the bearer
/// identity and the request identity, `load_exact` compares the FULL immutable
/// reference, and `commit` is a strict compare-and-swap.
#[derive(Debug, Default, Clone)]
pub struct InMemoryForkedParticipantStore {
    pub(super) records: Arc<RwLock<BTreeMap<String, ForkedParticipantRecord>>>,
}

impl InMemoryForkedParticipantStore {
    /// Create an empty store.
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl ForkedParticipantStore for InMemoryForkedParticipantStore {
    async fn insert_reserved(
        &self,
        record: &ForkedParticipantRecord,
    ) -> Result<ForkedParticipantRecord, MobStoreError> {
        let mut records = self.records.write().await;
        let key = record.capability_id.expose_bearer_token().to_string();
        if records.contains_key(&key) {
            return Err(MobStoreError::CasConflict(
                "forked participant capability already exists".to_string(),
            ));
        }
        if records
            .values()
            .any(|existing| existing.request_id == record.request_id)
        {
            return Err(MobStoreError::CasConflict(format!(
                "forked participant request {} already reserved a capability",
                record.request_id
            )));
        }
        if records
            .values()
            .any(|existing| existing.planned_child_session_id == record.planned_child_session_id)
        {
            return Err(MobStoreError::CasConflict(
                "forked participant child session already reserved".to_string(),
            ));
        }
        let mut stored = record.clone();
        stored.revision = 1;
        records.insert(key, stored.clone());
        Ok(stored)
    }

    async fn load_by_capability_id(
        &self,
        capability_id: &ForkedParticipantCapabilityId,
    ) -> Result<Option<ForkedParticipantRecord>, MobStoreError> {
        Ok(self
            .records
            .read()
            .await
            .get(capability_id.expose_bearer_token())
            .cloned())
    }

    async fn load_by_request_id(
        &self,
        request_id: &ForkedParticipantRequestId,
    ) -> Result<Option<ForkedParticipantRecord>, MobStoreError> {
        Ok(self
            .records
            .read()
            .await
            .values()
            .find(|record| &record.request_id == request_id)
            .cloned())
    }

    async fn load_by_fork_session_id(
        &self,
        fork_session_id: &SessionId,
    ) -> Result<Option<ForkedParticipantRecord>, MobStoreError> {
        Ok(self
            .records
            .read()
            .await
            .values()
            .find(|record| &record.planned_child_session_id == fork_session_id)
            .cloned())
    }

    async fn load_exact(
        &self,
        capability: &ForkedParticipantRef,
    ) -> Result<ForkedParticipantRecord, MobStoreError> {
        let records = self.records.read().await;
        let record = records
            .get(capability.capability_id().expose_bearer_token())
            .cloned()
            .ok_or_else(|| {
                MobStoreError::NotFound(format!(
                    "forked participant capability {} not found",
                    capability.capability_id().correlation_hint()
                ))
            })?;
        forked_participant_exact_reference(record, capability)
    }

    async fn commit(
        &self,
        record: &ForkedParticipantRecord,
    ) -> Result<ForkedParticipantRecord, MobStoreError> {
        let mut records = self.records.write().await;
        let key = record.capability_id.expose_bearer_token().to_string();
        let existing = records.get(&key).ok_or_else(|| {
            MobStoreError::NotFound(format!(
                "forked participant capability {} not found",
                record.capability_id.correlation_hint()
            ))
        })?;
        if existing.revision != record.revision {
            return Err(MobStoreError::CasConflict(format!(
                "forked participant capability {} revision conflict: expected {}, actual {}",
                record.capability_id.correlation_hint(),
                record.revision,
                existing.revision
            )));
        }
        let Some(next_revision) = record.revision.checked_add(1) else {
            return Err(MobStoreError::WriteFailed(format!(
                "forked participant capability {} revision counter is exhausted",
                record.capability_id.correlation_hint()
            )));
        };
        let mut next = record.clone();
        next.revision = next_revision;
        next.updated_at = Utc::now();
        let replaced = records.insert(key, next.clone());
        debug_assert!(
            replaced.is_some(),
            "commit must replace exactly one existing row"
        );
        Ok(next)
    }

    async fn list_all(&self) -> Result<Vec<ForkedParticipantRecord>, MobStoreError> {
        let mut records: Vec<_> = self.records.read().await.values().cloned().collect();
        records.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.request_id.cmp(&right.request_id))
        });
        Ok(records)
    }
}

/// In-memory temporary-council orchestration store.
///
/// Same contract as the SQLite backend: insert is unique on the council id and
/// `commit` is a strict compare-and-swap.
#[derive(Debug, Default, Clone)]
pub struct InMemoryTemporaryCouncilStore {
    records: Arc<RwLock<BTreeMap<String, TemporaryCouncilRecord>>>,
}

impl InMemoryTemporaryCouncilStore {
    /// Create an empty store.
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl TemporaryCouncilStore for InMemoryTemporaryCouncilStore {
    fn durability(&self) -> crate::temporary_council::TemporaryCouncilStoreDurability {
        crate::temporary_council::TemporaryCouncilStoreDurability::ProcessBound
    }

    async fn insert_new(
        &self,
        record: &TemporaryCouncilRecord,
    ) -> Result<TemporaryCouncilRecord, MobStoreError> {
        let mut records = self.records.write().await;
        let key = record.council_id.as_str().to_string();
        if records.contains_key(&key) {
            return Err(MobStoreError::CasConflict(format!(
                "temporary council {key} already exists"
            )));
        }
        let mut stored = record.clone();
        stored.revision = 1;
        records.insert(key, stored.clone());
        Ok(stored)
    }

    async fn load(
        &self,
        council_id: &TemporaryCouncilId,
    ) -> Result<Option<TemporaryCouncilRecord>, MobStoreError> {
        Ok(self.records.read().await.get(council_id.as_str()).cloned())
    }

    async fn commit(
        &self,
        record: &TemporaryCouncilRecord,
    ) -> Result<TemporaryCouncilRecord, MobStoreError> {
        let mut records = self.records.write().await;
        let key = record.council_id.as_str().to_string();
        let existing = records.get(&key).ok_or_else(|| {
            MobStoreError::NotFound(format!("temporary council {key} does not exist"))
        })?;
        if existing.revision != record.revision {
            return Err(MobStoreError::CasConflict(format!(
                "temporary council {key} revision mismatch (expected {}, found {})",
                record.revision, existing.revision
            )));
        }
        let mut next = record.clone();
        next.revision = record.revision.saturating_add(1);
        next.updated_at = Utc::now();
        records.insert(key, next.clone());
        Ok(next)
    }

    async fn list_all(&self) -> Result<Vec<TemporaryCouncilRecord>, MobStoreError> {
        let mut records: Vec<_> = self.records.read().await.values().cloned().collect();
        records.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.council_id.cmp(&right.council_id))
        });
        Ok(records)
    }
}

/// In-memory realm profile store with CAS semantics.
#[derive(Debug, Default)]
pub struct InMemoryRealmProfileStore {
    pub(super) profiles: Arc<RwLock<BTreeMap<String, StoredRealmProfile>>>,
}

impl InMemoryRealmProfileStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl RealmProfileStore for InMemoryRealmProfileStore {
    async fn create(
        &self,
        name: &str,
        profile: &Profile,
    ) -> Result<StoredRealmProfile, MobStoreError> {
        let mut profiles = self.profiles.write().await;
        if profiles.contains_key(name) {
            return Err(MobStoreError::CasConflict(format!(
                "realm profile already exists: {name}"
            )));
        }
        let now = Utc::now();
        let stored = StoredRealmProfile {
            name: name.to_string(),
            profile: profile.clone(),
            revision: 1,
            created_at: now,
            updated_at: now,
        };
        profiles.insert(name.to_string(), stored.clone());
        Ok(stored)
    }

    async fn get(&self, name: &str) -> Result<Option<StoredRealmProfile>, MobStoreError> {
        Ok(self.profiles.read().await.get(name).cloned())
    }

    async fn list(&self) -> Result<Vec<StoredRealmProfile>, MobStoreError> {
        Ok(self.profiles.read().await.values().cloned().collect())
    }

    async fn update(
        &self,
        name: &str,
        profile: &Profile,
        expected_revision: u64,
    ) -> Result<StoredRealmProfile, MobStoreError> {
        let mut profiles = self.profiles.write().await;
        let existing = profiles
            .get(name)
            .ok_or_else(|| MobStoreError::NotFound(format!("realm profile not found: {name}")))?;
        if existing.revision != expected_revision {
            return Err(MobStoreError::CasConflict(format!(
                "realm profile '{name}' revision conflict: expected {expected_revision}, actual {}",
                existing.revision
            )));
        }
        let updated = StoredRealmProfile {
            name: name.to_string(),
            profile: profile.clone(),
            revision: expected_revision + 1,
            created_at: existing.created_at,
            updated_at: Utc::now(),
        };
        profiles.insert(name.to_string(), updated.clone());
        Ok(updated)
    }

    async fn delete(
        &self,
        name: &str,
        expected_revision: u64,
    ) -> Result<StoredRealmProfile, MobStoreError> {
        let mut profiles = self.profiles.write().await;
        let existing = profiles
            .get(name)
            .ok_or_else(|| MobStoreError::NotFound(format!("realm profile not found: {name}")))?;
        if existing.revision != expected_revision {
            return Err(MobStoreError::CasConflict(format!(
                "realm profile '{name}' revision conflict: expected {expected_revision}, actual {}",
                existing.revision
            )));
        }
        let removed = existing.clone();
        profiles.remove(name);
        Ok(removed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{BackendConfig, MobDefinition, WiringRules};
    use crate::event::MobEventKind;
    use crate::identity::{
        DesiredMemberMaterial, DesiredMemberOverlay, DesiredSessionTarget,
        IdentityTargetObservationVersion,
    };
    use crate::ids::{AgentIdentity, Generation, ProfileName};
    use crate::profile::{Profile, ProfileBinding, ToolConfig};
    use crate::run::StepRunStatus;
    use crate::store::{MobExternalDeliveryIdentity, MobExternalDeliveryTargetKind};
    use futures::future::join_all;
    use meerkat_contracts::wire::{
        PortableDefinitionExtract, PortableProfile, PortableSystemPrompt,
    };
    use meerkat_core::lifecycle::InputId;
    use meerkat_core::ops::OperationId;
    use meerkat_core::{ContentInput, Provider, SessionId, SessionLineageId};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicU64, Ordering};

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

    /// A lease release is a CAS on the exact claim: once the holder renewed
    /// the lease, the claim it held before is stale and releases nothing.
    #[tokio::test]
    async fn identity_lease_release_refuses_a_renewed_claim() {
        let clock = Arc::new(TestIdentityClock::new(100));
        let store = InMemoryMobIdentityStore::with_clock(clock.clone());
        let mob_id = MobId::from("identity-lease-release");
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

    /// The identity scans classify only the rows of the page they return:
    /// over more than three pages of host-adopted intents and of created
    /// entries' rows (an unreadable row among each), every page of the
    /// intent scan and of the created identity scan classifies at most its
    /// own rows, and the pages together return every row once.
    ///
    /// RED: classify every row of the mob after the cursor before keeping a
    /// page (the shape before this fix): the first page of each scan
    /// classifies every row.
    #[tokio::test]
    async fn identity_scans_classify_only_the_rows_of_their_page() {
        let store = InMemoryMobIdentityStore::new();
        let mob_id = MobId::from("paged-scan-mob");
        let limit = 4;
        let rows = 3 * limit + 1;
        for index in 0..rows {
            let identity = AgentIdentity::from(format!("intent-{index:02}"));
            let (_, compiled) = crate::identity::identity_adoption_fixture(
                mob_id.clone(),
                identity.clone(),
                &format!("adopt-{index:02}"),
                SessionId::new(),
            );
            store
                .put_raw_identity_row(
                    &mob_id,
                    &identity,
                    serde_json::to_vec(&compiled).expect("encode the intent"),
                )
                .await;
            store
                .put_created_identity(
                    crate::identity::CreatedIdentityRecord::sealed(
                        mob_id.clone(),
                        AgentIdentity::from(format!("made-{index:02}")),
                        1,
                        crate::identity::CreatedIdentityPresence::Present,
                        crate::identity::CreatedIdentityProvenance::new(
                            format!("create-{index:02}"),
                            1,
                        ),
                    )
                    .expect("a sealed created row"),
                )
                .await
                .expect("keep the created row");
        }
        store
            .put_raw_identity_row(
                &mob_id,
                &AgentIdentity::from("intent-unreadable"),
                br#"{"schema_version":1,"future_shape":true}"#.to_vec(),
            )
            .await;
        store
            .put_raw_identity_row(
                &mob_id,
                &AgentIdentity::from("made-later"),
                br#"{"schema_version":3,"a_later_field":true}"#.to_vec(),
            )
            .await;

        let mut intents = std::collections::BTreeSet::new();
        let mut after = None;
        loop {
            let before = store.identity_scan_classifications().await;
            let page = store
                .scan_identity_intents_page(&mob_id, after.as_ref(), limit)
                .await
                .expect("an intent scan page");
            let classified = store.identity_scan_classifications().await - before;
            assert!(
                classified <= limit,
                "an intent scan page classified {classified} rows"
            );
            for identity in page.observations.into_keys() {
                assert!(intents.insert(identity), "a row is returned once");
            }
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        assert_eq!(intents.len(), rows + 1, "every intent row, once");

        let mut created = std::collections::BTreeSet::new();
        let mut after = None;
        loop {
            let before = store.identity_scan_classifications().await;
            let page = store
                .scan_created_identities_page(&mob_id, after.as_ref(), limit)
                .await
                .expect("a created scan page");
            let classified = store.identity_scan_classifications().await - before;
            assert!(
                classified <= limit,
                "a created scan page classified {classified} rows"
            );
            for identity in page.observations.into_keys() {
                assert!(created.insert(identity), "a row is returned once");
            }
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        assert_eq!(created.len(), rows + 1, "every created row, once");
    }

    #[tokio::test]
    async fn identity_adoption_is_atomic_idempotent_and_expected_absent() {
        let store = InMemoryMobIdentityStore::new();
        let mob_id = MobId::from("adoption-mob");
        let identity = AgentIdentity::from("worker-1");
        let session_id = SessionId::new();
        let (request, compiled) = crate::identity::identity_adoption_fixture(
            mob_id.clone(),
            identity.clone(),
            "adopt-1",
            session_id.clone(),
        );

        assert_eq!(
            store
                .adopt_member_identity_declaration(&request, &compiled)
                .await
                .expect("initial adoption"),
            IdentityAdoptionOutcome::Adopted {
                desired_revision: 1
            }
        );
        assert_eq!(
            store
                .adopt_member_identity_declaration(&request, &compiled)
                .await
                .expect("idempotent adoption replay"),
            IdentityAdoptionOutcome::Adopted {
                desired_revision: 1
            }
        );

        let (mut conflicting_request, _) = crate::identity::identity_adoption_fixture(
            mob_id.clone(),
            identity.clone(),
            "adopt-1",
            session_id.clone(),
        );
        conflicting_request.declaration_revision = 2;
        let conflicting_compiled = crate::identity::prepare_identity_adoption_record(
            &conflicting_request,
            match compiled.intent.clone() {
                IdentityIntent::Present { member, .. } => member.material,
                IdentityIntent::Absent { .. } => unreachable!("fixture is present"),
            },
            10,
        )
        .expect("conflicting compiled record");
        assert_eq!(
            store
                .adopt_member_identity_declaration(&conflicting_request, &conflicting_compiled)
                .await
                .expect("request conflict outcome"),
            IdentityAdoptionOutcome::RequestConflict {
                request_id: request.request_id.clone()
            }
        );

        let (second_request, second_compiled) = crate::identity::identity_adoption_fixture(
            mob_id.clone(),
            identity.clone(),
            "adopt-2",
            session_id,
        );
        assert_eq!(
            store
                .adopt_member_identity_declaration(&second_request, &second_compiled)
                .await
                .expect("expected-absent conflict"),
            IdentityAdoptionOutcome::PreconditionConflict { actual_revision: 1 }
        );
        let observed = store
            .observe_identity_intent(&mob_id, &identity)
            .await
            .expect("observe adopted intent");
        assert_eq!(observed, IdentityStoredObservation::Valid(compiled));
    }

    fn external_delivery_intent(key: &str, action: &str) -> MobExternalDeliveryIntent {
        MobExternalDeliveryIntent::new(
            MobId::from("mob"),
            MobExternalDeliveryIdentity::new(
                key,
                uuid::Uuid::from_u128(0xD311_0000_0000_0000_0000_0000_0000_0001).to_string(),
            )
            .expect("valid external delivery identity"),
            MobExternalDeliveryTargetKind::MemberSend,
            action.as_bytes(),
        )
        .expect("valid external delivery intent")
    }

    #[test]
    fn external_delivery_intent_rejects_noncanonical_authority_fields() {
        let mut uppercase_digest = external_delivery_intent("schedule:one", "action-a");
        uppercase_digest.action_digest.replace_range(7..8, "A");
        assert!(matches!(
            uppercase_digest.validate(),
            Err(MobStoreError::Serialization(_))
        ));

        let invalid_mob = MobExternalDeliveryIntent {
            mob_id: MobId::from(" mob"),
            ..external_delivery_intent("schedule:two", "action-b")
        };
        assert!(matches!(
            invalid_mob.validate(),
            Err(MobStoreError::Serialization(_))
        ));
    }

    #[tokio::test]
    async fn external_delivery_ledger_replays_exact_terminal_and_rejects_action_conflict() {
        let store = InMemoryMobEventStore::default();
        let intent = external_delivery_intent("schedule:one", "action-a");
        assert_eq!(
            store.begin_external_delivery(&intent).await.unwrap(),
            MobExternalDeliveryBeginOutcome::Begun
        );
        assert_eq!(
            store.begin_external_delivery(&intent).await.unwrap(),
            MobExternalDeliveryBeginOutcome::ExistingBegun {
                repair: MobExternalDeliveryRepairState::default()
            }
        );
        let first_repair = store
            .schedule_external_delivery_repair(&intent)
            .await
            .unwrap();
        assert!(matches!(
            first_repair,
            MobExternalDeliveryRepairOutcome::Scheduled(MobExternalDeliveryRepairState {
                attempt: 1,
                ..
            })
        ));

        let terminal = MobExternalDeliveryTerminal::failed(&crate::MobError::Internal(
            "Bearer durable-secret".to_string(),
        ));
        assert_eq!(
            store
                .complete_external_delivery(&intent, &terminal)
                .await
                .unwrap(),
            MobExternalDeliveryCompleteOutcome::Completed
        );
        assert_eq!(
            store.begin_external_delivery(&intent).await.unwrap(),
            MobExternalDeliveryBeginOutcome::ExistingTerminal(terminal.clone())
        );
        let encoded_terminal = serde_json::to_string(&terminal).unwrap();
        assert!(!encoded_terminal.contains("durable-secret"));

        let conflict = external_delivery_intent("schedule:one", "action-b");
        assert!(matches!(
            store.begin_external_delivery(&conflict).await,
            Err(MobStoreError::ExternalDeliveryConflict { .. })
        ));
    }

    #[tokio::test]
    async fn external_delivery_realization_is_monotonic_and_requires_sealed_owner_resolution() {
        let store = InMemoryMobEventStore::default();
        let mut intent = external_delivery_intent("schedule:realizing", "flow-a");
        intent.target_kind = MobExternalDeliveryTargetKind::Flow;
        let terminal = MobExternalDeliveryTerminal::failed(&crate::MobError::Internal(
            "owner fenced stale realizer".to_string(),
        ));
        store.begin_external_delivery(&intent).await.unwrap();
        let realization =
            MobExternalDeliveryRealizationCommit::new(intent.clone(), crate::RunId::new()).unwrap();
        assert_eq!(
            store
                .claim_external_delivery_realization(&realization)
                .await
                .unwrap(),
            MobExternalDeliveryClaimOutcome::Claimed
        );
        assert!(matches!(
            store
                .claim_external_delivery_realization(&realization)
                .await
                .unwrap(),
            MobExternalDeliveryClaimOutcome::ExistingRealizing { .. }
        ));
        assert!(matches!(
            store
                .abandon_external_delivery(&intent, &terminal)
                .await
                .unwrap(),
            MobExternalDeliveryAbandonOutcome::ExistingRealizing { .. }
        ));
        let commit = MobExternalDeliveryFencedResolutionCommit::new(
            intent.clone(),
            realization.run_id().clone(),
            terminal.clone(),
        )
        .unwrap();
        assert_eq!(
            store
                .resolve_external_delivery_after_realizer_fenced(&commit)
                .await
                .unwrap(),
            MobExternalDeliveryAbandonOutcome::Abandoned
        );
        assert_eq!(
            store.begin_external_delivery(&intent).await.unwrap(),
            MobExternalDeliveryBeginOutcome::ExistingTerminal(terminal)
        );

        let begun = external_delivery_intent("schedule:begun", "flow-b");
        store.begin_external_delivery(&begun).await.unwrap();
        let begun_commit = MobExternalDeliveryFencedResolutionCommit::new(
            begun,
            crate::RunId::new(),
            MobExternalDeliveryTerminal::failed(&crate::MobError::Internal(
                "not realizing".to_string(),
            )),
        )
        .unwrap();
        assert!(matches!(
            store
                .resolve_external_delivery_after_realizer_fenced(&begun_commit)
                .await,
            Err(MobStoreError::ExternalDeliveryConflict { .. })
        ));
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

    #[tokio::test]
    async fn member_operator_request_key_separates_host_generation_and_member_session() {
        let mob_id = MobId::from("operator-execution-fence-key");
        let store = InMemoryMobRuntimeMetadataStore::new();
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
                    .expect("insert exact execution-fence key"),
                MobMemberOperatorRequestBegin::Started,
            );
        }
        assert!(matches!(
            store
                .begin_member_operator_request(&mob_id, &base)
                .await
                .expect("exact duplicate replays"),
            MobMemberOperatorRequestBegin::Existing(existing) if existing == base
        ));

        for record in [&base, &host_generation_two, &replacement_session] {
            assert_eq!(
                store
                    .load_member_operator_request(&mob_id, &record.key())
                    .await
                    .expect("load exact execution-fence key"),
                Some(record.clone()),
            );
        }
        assert_eq!(
            store
                .list_member_operator_requests(&mob_id)
                .await
                .expect("list distinct execution-fence rows")
                .len(),
            3,
        );
    }

    #[tokio::test]
    async fn member_operator_request_ledger_bounds_keys_and_both_quotas() {
        let mob_id = MobId::from("operator-quota");
        let store = InMemoryMobRuntimeMetadataStore::new();
        let oversized = MobMemberOperatorRequestRecord::pending(
            MobMemberOperatorRequestKey::new(
                "member",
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
            store
                .begin_member_operator_request(&mob_id, &oversized)
                .await
                .is_err(),
            "oversized idempotency keys must fail before persistence"
        );

        for sequence in 0..crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION {
            assert!(matches!(
                store
                    .begin_member_operator_request(
                        &mob_id,
                        &operator_request("member-a", 1, sequence),
                    )
                    .await
                    .expect("row below per-incarnation ceiling"),
                MobMemberOperatorRequestBegin::Started
            ));
        }
        assert!(
            store
                .begin_member_operator_request(
                    &mob_id,
                    &operator_request(
                        "member-a",
                        1,
                        crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION,
                    ),
                )
                .await
                .is_err(),
            "a new key at the per-incarnation ceiling must be rejected"
        );
        assert!(matches!(
            store
                .begin_member_operator_request(&mob_id, &operator_request("member-a", 1, 0),)
                .await
                .expect("duplicates replay even at the ceiling"),
            MobMemberOperatorRequestBegin::Existing(_)
        ));

        for member in 1..4 {
            for sequence in 0..crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION {
                store
                    .begin_member_operator_request(
                        &mob_id,
                        &operator_request(&format!("member-{member}"), 1, sequence),
                    )
                    .await
                    .expect("row below global ceiling");
            }
        }
        assert!(
            store
                .begin_member_operator_request(
                    &mob_id,
                    &operator_request("member-global-overflow", 1, 0),
                )
                .await
                .is_err(),
            "cross-incarnation growth must stop at the per-mob hard ceiling"
        );
        assert!(matches!(
            store
                .begin_member_operator_request(&mob_id, &operator_request("member-3", 1, 0),)
                .await
                .expect("global ceiling still replays existing keys"),
            MobMemberOperatorRequestBegin::Existing(_)
        ));
    }

    #[tokio::test]
    async fn member_operator_prune_reclaims_stale_rows_but_preserves_current_replay_and_caps() {
        use meerkat_contracts::wire::supervisor_bridge::{
            MemberOperatorOutcome, MemberOperatorReply, WireOpaqueJson,
        };

        let mob_id = MobId::from("operator-prune-capacity");
        let store = InMemoryMobRuntimeMetadataStore::new();
        for sequence in 0..crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION {
            store
                .begin_member_operator_request(
                    &mob_id,
                    &operator_request("member-current", 1, sequence),
                )
                .await
                .expect("seed current incarnation to its ceiling");
        }
        let current_pending = operator_request("member-current", 1, 0);
        let current_terminal = current_pending
            .terminal(MemberOperatorReply {
                request_id: current_pending.request_id.clone(),
                outcome: MemberOperatorOutcome::Completed {
                    result: WireOpaqueJson::from_value(&serde_json::json!({"ok": true})),
                },
            })
            .expect("terminalize current replay row");
        assert!(
            store
                .compare_and_put_member_operator_request(
                    &mob_id,
                    &current_pending,
                    &current_terminal,
                )
                .await
                .expect("persist current terminal")
        );
        for stale in 0..3 {
            for sequence in 0..crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION {
                store
                    .begin_member_operator_request(
                        &mob_id,
                        &operator_request(&format!("member-stale-{stale}"), 1, sequence),
                    )
                    .await
                    .expect("seed stale incarnation to the global ceiling");
            }
        }
        assert!(
            store
                .begin_member_operator_request(&mob_id, &operator_request("member-new", 1, 0))
                .await
                .is_err(),
            "the global cap must remain fail closed before actor-authorized pruning"
        );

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
            store
                .prune_stale_member_operator_requests(&mob_id, &authority)
                .await
                .expect("prune stale in-memory incarnations"),
            3 * crate::store::MEMBER_OPERATOR_REQUEST_MAX_PER_INCARNATION as u64,
        );
        assert_eq!(
            store
                .begin_member_operator_request(&mob_id, &current_pending)
                .await
                .expect("current terminal still replays after prune"),
            MobMemberOperatorRequestBegin::Existing(current_terminal),
        );
        assert!(
            store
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
            "pruning must not weaken the current incarnation ceiling"
        );
        assert_eq!(
            store
                .begin_member_operator_request(&mob_id, &operator_request("member-new", 1, 0))
                .await
                .expect("stale rows must free global capacity"),
            MobMemberOperatorRequestBegin::Started,
        );
    }

    fn default_bridge_protocol_version()
    -> meerkat_contracts::wire::supervisor_bridge::BridgeProtocolVersion {
        meerkat_contracts::wire::supervisor_bridge::supervisor_bridge_default_protocol_version()
    }

    fn sample_definition() -> MobDefinition {
        let mut profiles = BTreeMap::new();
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
        definition
    }

    fn sample_run(status: MobRunStatus) -> MobRun {
        MobRun::authority_backed_for_steps(
            RunId::new(),
            MobId::from("mob"),
            FlowId::from("flow-a"),
            [StepId::from("step-1")],
            status,
            serde_json::json!({"a":1}),
        )
        .expect("authority-backed sample run")
    }

    /// Live subscribers must see appends in cursor order: a later append
    /// cannot broadcast while an earlier one, whose cursor is assigned, has
    /// not. The store used to release its write lock before broadcasting, so
    /// a preempted append was overtaken, and a subscriber saw a cursor gap and
    /// fell back to reading the store.
    #[tokio::test(flavor = "current_thread")]
    async fn appends_broadcast_in_cursor_order_under_concurrency() {
        let store = Arc::new(InMemoryMobEventStore::new());
        let mut live = store.subscribe().expect("subscribe");
        let (entered, release) = store.arm_broadcast_test_gate();
        let append = |store: Arc<InMemoryMobEventStore>| async move {
            store
                .append(NewMobEvent {
                    mob_id: MobId::from("mob"),
                    timestamp: None,
                    kind: MobEventKind::MobCompleted,
                })
                .await
                .expect("append")
        };
        let first = tokio::spawn(append(Arc::clone(&store)));
        entered
            .await
            .expect("the first append reaches its broadcast");
        let second = tokio::spawn(append(Arc::clone(&store)));
        // One scheduler turn polls the second append as far as it can get.
        tokio::task::yield_now().await;
        assert!(
            !second.is_finished(),
            "a later append must not complete while an earlier one has not broadcast"
        );
        release.send(()).expect("release the first append");
        let first = first.await.expect("first append task");
        let second = second.await.expect("second append task");
        assert_eq!(second.cursor, first.cursor + 1);
        let delivered = [
            live.recv().await.expect("first broadcast").cursor,
            live.recv().await.expect("second broadcast").cursor,
        ];
        assert_eq!(delivered, [first.cursor, second.cursor]);
    }

    #[tokio::test]
    async fn test_event_store_prune() {
        let store = InMemoryMobEventStore::new();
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

        let removed = store
            .prune(now - chrono::Duration::minutes(1))
            .await
            .unwrap();
        assert_eq!(removed, 1);
        assert_eq!(store.replay_all().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_event_store_subscribe_receives_appended_events() {
        let store = InMemoryMobEventStore::new();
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
    async fn test_event_store_test_support_failures_fail_closed() {
        let store = InMemoryMobEventStore::new();

        store.fail_clear_until_allowed();
        let clear_error = store.clear().await.expect_err("clear should fail closed");
        assert!(
            clear_error
                .to_string()
                .contains("forced mob event store clear failure")
        );
        store.allow_clear();
        store.clear().await.expect("clear recovery should succeed");

        store.fail_member_retired_appends();
        let append_error = store
            .append(NewMobEvent {
                mob_id: MobId::from("mob"),
                timestamp: None,
                kind: MobEventKind::MemberRetired {
                    agent_identity: AgentIdentity::from("worker-1"),
                    generation: Generation::new(1),
                    role: ProfileName::from("worker"),
                    session_archived: false,
                    facts: crate::event::MemberRetiredFacts::default(),
                },
            })
            .await
            .expect_err("member-retired append should fail closed");
        assert!(
            append_error
                .to_string()
                .contains("forced mob event store member retired append failure")
        );

        let stored = store
            .append(NewMobEvent {
                mob_id: MobId::from("mob"),
                timestamp: None,
                kind: MobEventKind::MobCompleted,
            })
            .await
            .expect("unrelated append should still succeed");
        assert!(matches!(stored.kind, MobEventKind::MobCompleted));
    }

    #[tokio::test]
    async fn test_event_store_rejects_step_target_failure_terminal_metadata() {
        let store = InMemoryMobEventStore::new();

        let error = store
            .append(NewMobEvent {
                mob_id: MobId::from("mob"),
                timestamp: None,
                kind: MobEventKind::StepTargetFailed {
                    run_id: RunId::new(),
                    step_id: StepId::from("review"),
                    target: crate::ids::AgentRuntimeId::initial(AgentIdentity::from("reviewer")),
                    reason: "LLM failure terminal turn".to_string(),
                    remote_turn_obligation: None,
                    error_report: None,
                    error: Some(meerkat_core::TurnErrorMetadata::terminal(
                        meerkat_core::TurnTerminalCauseKind::LlmFailure,
                        meerkat_core::TurnTerminalOutcome::Failed,
                        "LLM failure terminal turn",
                    )),
                },
            })
            .await
            .expect_err("terminal metadata without generated mob authority must fail closed");

        assert!(
            error
                .to_string()
                .contains("requires generated mob authority")
        );
    }

    #[tokio::test]
    async fn test_run_store_status_cas_single_winner() {
        let store = Arc::new(InMemoryMobRunStore::new());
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

        let tasks = (0..10).map(|_| {
            let store = Arc::clone(&store);
            let run_id = run_id.clone();
            let expected_flow_state = expected_flow_state.clone();
            let completed_flow_state = completed_flow_state.clone();
            let completed_authority_input = completed_authority_input.clone();
            tokio::spawn(async move {
                store
                    .cas_run_snapshot_with_authority(
                        &run_id,
                        MobRunStatus::Running,
                        &expected_flow_state,
                        MobRunStatus::Completed,
                        &completed_flow_state,
                        vec![completed_authority_input],
                    )
                    .await
                    .unwrap()
            })
        });
        let outcomes = join_all(tasks).await;
        let wins = outcomes
            .into_iter()
            .filter_map(std::result::Result::ok)
            .filter(|cas_result| *cas_result)
            .count();
        assert_eq!(wins, 1);

        let stored = store.get_run(&run_id).await.unwrap().unwrap();
        assert_eq!(stored.status, MobRunStatus::Completed);
        assert!(stored.completed_at.is_some());
    }

    #[tokio::test]
    async fn test_run_store_snapshot_rejects_missing_authority_without_mutation() {
        let store = InMemoryMobRunStore::new();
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

    #[tokio::test]
    async fn test_run_store_step_dedup_and_ledgers() {
        let store = InMemoryMobRunStore::new();
        let run = sample_run(MobRunStatus::Running);
        let run_id = run.run_id.clone();
        let step_id = StepId::from("step-1");
        let expected_flow_state = run.flow_state.clone();
        let (dispatched_flow_state, dispatched_authority_input) = run
            .flow_run_command_projection_for_test(
                crate::run::MobMachineFlowRunCommand::DispatchStep(
                    crate::run::flow_run::inputs::DispatchStep {
                        step_id: step_id.clone(),
                    },
                ),
            )
            .expect("project dispatched step state");
        store.create_run(run).await.unwrap();
        assert!(
            store
                .cas_flow_state_with_authority(
                    &run_id,
                    &expected_flow_state,
                    &dispatched_flow_state,
                    vec![dispatched_authority_input.clone()],
                )
                .await
                .unwrap()
        );
        let dispatched_authority =
            MobRunProvenanceAuthority::from_flow_authority_input(dispatched_authority_input)
                .expect("dispatch input is provenance authority");

        let step_entry = StepLedgerEntry {
            step_id: step_id.clone(),
            agent_identity: AgentIdentity::flow_system_provenance(),
            status: StepRunStatus::Dispatched,
            output: None,
            timestamp: Utc::now(),
        };

        assert!(
            store
                .append_step_entry_if_absent_with_authority(
                    &run_id,
                    step_entry.clone(),
                    dispatched_authority.clone(),
                )
                .await
                .unwrap()
        );
        assert!(
            !store
                .append_step_entry_if_absent_with_authority(
                    &run_id,
                    step_entry,
                    dispatched_authority.clone(),
                )
                .await
                .unwrap()
        );
        store
            .append_step_entry_with_authority(
                &run_id,
                StepLedgerEntry {
                    step_id: step_id.clone(),
                    agent_identity: AgentIdentity::flow_system_provenance(),
                    status: StepRunStatus::Dispatched,
                    output: None,
                    timestamp: Utc::now(),
                },
                dispatched_authority,
            )
            .await
            .expect_err("one dispatch authority must not authorize duplicate step ledger rows");

        let dispatched_run = store.get_run(&run_id).await.unwrap().unwrap();
        let (failed_flow_state, failed_authority_input) = dispatched_run
            .flow_run_command_projection_for_test(crate::run::MobMachineFlowRunCommand::FailStep(
                crate::run::flow_run::inputs::FailStep {
                    step_id: step_id.clone(),
                },
            ))
            .expect("project failed step state");
        assert!(
            store
                .cas_flow_state_with_authority(
                    &run_id,
                    &dispatched_run.flow_state,
                    &failed_flow_state,
                    vec![failed_authority_input.clone()],
                )
                .await
                .unwrap()
        );
        let failed_authority =
            MobRunProvenanceAuthority::from_flow_authority_input(failed_authority_input)
                .expect("fail input is provenance authority");

        let rejected_typed_failure_entry = FailureLedgerEntry {
            step_id: step_id.clone(),
            reason: "failed".to_string(),
            error_report: None,
            error: Some(meerkat_core::TurnErrorMetadata::terminal(
                meerkat_core::TurnTerminalCauseKind::LlmFailure,
                meerkat_core::TurnTerminalOutcome::Failed,
                "LLM failure terminal turn",
            )),
            timestamp: Utc::now(),
        };
        let error = store
            .append_failure_entry_with_authority(
                &run_id,
                rejected_typed_failure_entry,
                failed_authority.clone(),
            )
            .await
            .expect_err("failure ledger terminal metadata must fail closed");
        assert!(
            error
                .to_string()
                .contains("requires generated mob authority")
        );

        let failure_entry = FailureLedgerEntry {
            step_id: step_id.clone(),
            reason: "failed".to_string(),
            error_report: None,
            error: None,
            timestamp: Utc::now(),
        };
        store
            .append_failure_entry_with_authority(
                &run_id,
                failure_entry.clone(),
                failed_authority.clone(),
            )
            .await
            .unwrap();
        store
            .append_failure_entry_with_authority(&run_id, failure_entry, failed_authority)
            .await
            .expect_err("one fail authority must not authorize duplicate failure ledger rows");

        let stored = store.get_run(&run_id).await.unwrap().unwrap();
        assert_eq!(stored.step_ledger.len(), 1);
        assert_eq!(stored.failure_ledger.len(), 1);
    }

    #[tokio::test]
    async fn test_run_store_create_rejects_preset_provenance_ledgers_without_authority() {
        let store = InMemoryMobRunStore::new();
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
    async fn test_spec_store_revision_conflict_behavior() {
        let store = InMemoryMobSpecStore::new();
        let definition = sample_definition();
        let mob_id = MobId::from("mob");

        let rev1 = store.put_spec(&mob_id, &definition, None).await.unwrap();
        assert_eq!(rev1, 1);

        let rev2 = store
            .put_spec(&mob_id, &definition, Some(rev1))
            .await
            .unwrap();
        assert_eq!(rev2, 2);

        let conflict = store
            .put_spec(&mob_id, &definition, Some(1))
            .await
            .unwrap_err();
        assert!(matches!(
            conflict,
            MobStoreError::SpecRevisionConflict {
                expected: Some(1),
                actual: 2,
                ..
            }
        ));

        assert!(!store.delete_spec(&mob_id, Some(1)).await.unwrap());
        assert!(store.delete_spec(&mob_id, Some(2)).await.unwrap());
    }

    #[tokio::test]
    async fn test_runtime_metadata_store_roundtrips_supervisor_and_overlay_records() {
        let store = InMemoryMobRuntimeMetadataStore::new();
        let mob_id = MobId::from("mob-runtime");
        let supervisor = SupervisorAuthorityRecord::generate(default_bridge_protocol_version());
        let supervisor_authority =
            crate::store::supervisor_authority_persistence_authority_for_record(&supervisor)
                .unwrap();
        store
            .put_supervisor_authority(&mob_id, &supervisor, &supervisor_authority)
            .await
            .unwrap();
        assert_eq!(
            store.load_supervisor_authority(&mob_id).await.unwrap(),
            Some(supervisor.clone())
        );

        let overlay = ExternalBindingOverlayRecord {
            agent_identity: crate::AgentIdentity::from("worker-1"),
            generation: crate::Generation::INITIAL,
            fence_token: None,
            direct_member_incarnation: None,
            direct_member_fence: None,
            normalized_member_ref: Some(crate::event::MemberRef::BackendPeer {
                peer_id: "ed25519:test-worker-1".to_string(),
                address: "inproc://worker-1".to_string(),
                bootstrap_token: None,
                session_id: None,
                pubkey: [7u8; 32],
            }),
            bootstrap_token: None,
            status: crate::store::ExternalBindingOverlayStatus::Normalized,
            updated_at: Utc::now(),
        };
        assert!(
            store
                .put_external_binding_overlay_if_absent(&mob_id, &overlay)
                .await
                .unwrap()
        );
        assert!(
            !store
                .put_external_binding_overlay_if_absent(&mob_id, &overlay)
                .await
                .unwrap()
        );
        let overlays = store.list_external_binding_overlays(&mob_id).await.unwrap();
        assert_eq!(overlays, vec![overlay.clone()]);

        store
            .delete_external_binding_overlays(&mob_id)
            .await
            .unwrap();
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
                .list_external_binding_overlays(&mob_id)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .load_supervisor_authority(&mob_id)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn test_runtime_metadata_store_put_supervisor_if_absent_preserves_existing_record() {
        let store = InMemoryMobRuntimeMetadataStore::new();
        let mob_id = MobId::from("mob-runtime");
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
    async fn test_runtime_metadata_store_compare_and_put_supervisor_authority() {
        let store = InMemoryMobRuntimeMetadataStore::new();
        let mob_id = MobId::from("mob-runtime-cas");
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
    async fn test_runtime_metadata_store_roundtrips_mob_host_authority_records() {
        let store = InMemoryMobRuntimeMetadataStore::new();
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

        // Rebind: CAS to the next epoch under a rebind-witnessed authority.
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
        assert_eq!(
            store
                .load_mob_host_authority(&mob_id, "host-peer-b")
                .await
                .unwrap(),
            Some(host_b_rebound.clone())
        );

        // Revoke: delete requires the exact expected record + a revoke
        // witness; other mobs' rows survive, as each mob's rows are isolated.
        let deletion =
            crate::store::mob_host_authority_deletion_authority_for_record(&host_b_rebound)
                .unwrap();
        store
            .put_mob_host_binding_generation_highwater(&mob_id, &host_b_rebound, &deletion)
            .await
            .unwrap();
        assert!(
            !store
                .delete_mob_host_authority(&mob_id, &host_b, &deletion)
                .await
                .unwrap(),
            "stale expected record must not delete"
        );
        assert!(
            store
                .delete_mob_host_authority(&mob_id, &host_b_rebound, &deletion)
                .await
                .unwrap()
        );
        assert!(
            store
                .load_mob_host_authority(&mob_id, "host-peer-b")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .list_mob_host_binding_generation_highwaters(&mob_id)
                .await
                .unwrap(),
            vec![("host-peer-b".to_string(), host_b_rebound.binding_generation)],
            "the non-prunable generation tombstone survives active-row deletion",
        );
        assert_eq!(
            store.list_mob_host_authorities(&other_mob).await.unwrap(),
            vec![host_b],
            "another mob's binding for the same host must survive"
        );
    }

    // -----------------------------------------------------------------------
    // RealmProfileStore contract tests
    // -----------------------------------------------------------------------

    use crate::store::realm_profile::contract_tests;

    // --- Forked participant capability store conformance ---

    use crate::store::forked_participant::contract_tests as forked_participant_contract;

    #[tokio::test]
    async fn forked_participant_insert_and_load_by_every_key() {
        let store = InMemoryForkedParticipantStore::new();
        forked_participant_contract::insert_and_load_by_every_key(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_duplicate_request_id_loses() {
        let store = InMemoryForkedParticipantStore::new();
        forked_participant_contract::duplicate_request_id_loses(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_commit_is_compare_and_swap() {
        let store = InMemoryForkedParticipantStore::new();
        forked_participant_contract::commit_is_compare_and_swap(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_load_exact_rejects_a_tampered_reference() {
        let store = InMemoryForkedParticipantStore::new();
        forked_participant_contract::load_exact_rejects_a_tampered_reference(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_list_all_returns_every_record() {
        let store = InMemoryForkedParticipantStore::new();
        forked_participant_contract::list_all_returns_every_record(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_load_by_fork_session_id_resolves_planned_and_activated() {
        let store = InMemoryForkedParticipantStore::new();
        forked_participant_contract::load_by_fork_session_id_resolves_planned_and_activated(&store)
            .await;
    }

    #[tokio::test]
    async fn forked_participant_fork_session_id_is_unique_across_records() {
        let store = InMemoryForkedParticipantStore::new();
        forked_participant_contract::fork_session_id_is_unique_across_records(&store).await;
    }

    #[tokio::test]
    async fn forked_participant_machine_state_and_cleanup_debt_round_trip() {
        let store = InMemoryForkedParticipantStore::new();
        forked_participant_contract::machine_state_and_cleanup_debt_round_trip(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_create_and_get() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_create_and_get(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_get_nonexistent() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_get_nonexistent(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_create_duplicate_fails() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_create_duplicate_fails(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_update_correct_revision() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_update_with_correct_revision(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_update_wrong_revision() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_update_with_wrong_revision(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_update_nonexistent() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_update_nonexistent(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_delete_correct_revision() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_delete_with_correct_revision(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_delete_wrong_revision() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_delete_with_wrong_revision(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_delete_nonexistent() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_delete_nonexistent(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_list() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_list(&store).await;
    }

    #[tokio::test]
    async fn realm_profile_list_empty() {
        let store = InMemoryRealmProfileStore::new();
        contract_tests::test_list_empty(&store).await;
    }

    #[tokio::test]
    async fn callback_claim_verifier_is_recorded_once_and_kept() {
        let store = InMemoryMobRuntimeMetadataStore::new();
        crate::store::callback_claim_verifier_contract::recorded_once_and_kept(&store).await;
    }

    #[tokio::test]
    async fn callback_claim_verifier_is_deleted_and_recorded_anew() {
        let store = InMemoryMobRuntimeMetadataStore::new();
        crate::store::callback_claim_verifier_contract::deleted_and_recorded_anew(&store).await;
    }

    // --- Temporary council orchestration store conformance ---

    use crate::store::temporary_council::contract_tests as temporary_council_contract;

    #[tokio::test]
    async fn temporary_council_insert_and_load() {
        let store = InMemoryTemporaryCouncilStore::new();
        temporary_council_contract::insert_and_load(&store).await;
    }

    #[tokio::test]
    async fn temporary_council_duplicate_council_id_loses() {
        let store = InMemoryTemporaryCouncilStore::new();
        temporary_council_contract::duplicate_council_id_loses(&store).await;
    }

    #[tokio::test]
    async fn temporary_council_commit_is_compare_and_swap() {
        let store = InMemoryTemporaryCouncilStore::new();
        temporary_council_contract::commit_is_compare_and_swap(&store).await;
    }

    #[tokio::test]
    async fn temporary_council_unfinished_listing_tracks_settlement() {
        let store = InMemoryTemporaryCouncilStore::new();
        temporary_council_contract::unfinished_listing_tracks_settlement(&store).await;
    }

    #[tokio::test]
    async fn temporary_council_convener_survives_insert_load_and_commit() {
        let store = InMemoryTemporaryCouncilStore::new();
        temporary_council_contract::convener_survives_insert_load_and_commit(&store).await;
    }

    // --- Cursor reads of the event log ---

    // A cursor poll finds its first event by binary search: from every
    // cursor, before and after a prune leaves gaps in the cursors, it
    // answers exactly what a scan of the whole log answers.
    #[tokio::test]
    async fn a_poll_from_any_cursor_answers_what_a_scan_answers() {
        let store = InMemoryMobEventStore::new();
        let now = Utc::now();
        for index in 0..12u32 {
            // Every third event is old, so the prune below removes it.
            let timestamp = if index % 3 == 1 {
                now - chrono::Duration::minutes(10)
            } else {
                now
            };
            store
                .append(NewMobEvent {
                    mob_id: MobId::from(if index.is_multiple_of(2) {
                        "mob"
                    } else {
                        "other-mob"
                    }),
                    timestamp: Some(timestamp),
                    kind: MobEventKind::MobCompleted,
                })
                .await
                .expect("append");
        }
        for pruned in [false, true] {
            if pruned {
                let removed = store
                    .prune(now - chrono::Duration::minutes(1))
                    .await
                    .expect("prune");
                assert_eq!(removed, 4, "the prune leaves gaps in the cursors");
            }
            let log = store.replay_all().await.expect("replay the log");
            let last = log.last().map_or(0, |event| event.cursor);
            for after in 0..=last + 1 {
                for limit in [1, 2, 5, 100] {
                    let polled = store
                        .poll(after, limit)
                        .await
                        .expect("poll")
                        .iter()
                        .map(|event| event.cursor)
                        .collect::<Vec<_>>();
                    let scanned = log
                        .iter()
                        .filter(|event| event.cursor > after)
                        .take(limit)
                        .map(|event| event.cursor)
                        .collect::<Vec<_>>();
                    assert_eq!(
                        polled, scanned,
                        "a poll after {after} with limit {limit} (pruned: {pruned})"
                    );
                }
            }
        }
    }

    // The member binding journal tail is the whole journal read from its
    // cursor on, with the same intent rows: from 0 it is the whole journal,
    // past the last cursor it is empty.
    #[tokio::test]
    async fn the_member_binding_journal_tail_is_the_whole_read_from_its_cursor() {
        let events = InMemoryMobEventStore::new();
        let store = InMemoryMobIdentityStore::paired_with_event_store(
            &events,
            Arc::new(crate::store::SystemMobIdentityStoreClock),
        );
        let mob_id = MobId::from("mob");
        for owner in ["mob", "other-mob", "mob", "mob", "other-mob"] {
            events
                .append(NewMobEvent {
                    mob_id: MobId::from(owner),
                    timestamp: None,
                    kind: MobEventKind::MobCompleted,
                })
                .await
                .expect("append");
        }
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
    }
}
