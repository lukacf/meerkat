#![allow(
    clippy::expect_used,
    clippy::large_futures,
    clippy::panic,
    clippy::unwrap_used
)]

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

use chrono::Utc;
use meerkat_core::BlobStore;
use meerkat_core::lifecycle::core_executor::BoundSessionCommit;
use meerkat_core::lifecycle::{
    InputId, RunBoundaryReceipt, RunBoundaryReceiptDraft, RunId, run_primitive::RunApplyBoundary,
};
use meerkat_core::types::SessionId;
use meerkat_runtime::input_state::{
    InputAbandonReason, InputStatePersistenceRecord, InputTerminalOutcome, StoredInputState,
};
use meerkat_runtime::store::load_runtime_state;
use meerkat_runtime::{
    Input, InputDurability, InputHeader, InputOrigin, InputVisibility, LogicalRuntimeId,
    MeerkatMachine, PromptInput, RuntimeDriverError, RuntimeState, RuntimeStore, RuntimeStoreError,
    SerializedSessionSnapshot, SessionServiceRuntimeExt,
};
use meerkat_store::MemoryBlobStore;

fn memory_blob_store() -> Arc<dyn BlobStore> {
    Arc::new(MemoryBlobStore::new())
}

fn make_prompt(text: &str) -> Input {
    Input::Prompt(PromptInput {
        injected_context: Vec::new(),
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: Utc::now(),
            source: InputOrigin::Operator,
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        content: text.into(),
        typed_turn_appends: Vec::new(),
        turn_metadata: None,
    })
}

async fn wait_for_atomic_bool(flag: &AtomicBool, context: &'static str) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if flag.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect(context);
}

async fn wait_for_atomic_usize_at_least(
    value: &AtomicUsize,
    expected: usize,
    context: &'static str,
) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if value.load(Ordering::SeqCst) >= expected {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect(context);
}

async fn wait_for_input_state(
    adapter: &MeerkatMachine,
    sid: &SessionId,
    input_id: &InputId,
    context: &'static str,
    matches: impl Fn(&StoredInputState) -> bool,
) -> StoredInputState {
    wait_for_input_state_within(
        adapter,
        sid,
        input_id,
        Duration::from_secs(2),
        context,
        matches,
    )
    .await
}

/// [`wait_for_input_state`] with an explicit bound, for callers whose predicate
/// is the thing under test rather than incidental setup. Widening the bound can
/// only delay a pass: the predicate is a machine-owned state, so exceeding the
/// bound means the state was never reached, never that the test ran out of
/// patience for a state that would have been wrong anyway.
async fn wait_for_input_state_within(
    adapter: &MeerkatMachine,
    sid: &SessionId,
    input_id: &InputId,
    within: Duration,
    context: &'static str,
    matches: impl Fn(&StoredInputState) -> bool,
) -> StoredInputState {
    tokio::time::timeout(within, async {
        loop {
            if let Some(state) = adapter
                .input_state(sid, input_id)
                .await
                .expect("input state read should succeed")
                && matches(&state)
            {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect(context)
}

async fn wait_for_runtime_state(
    adapter: &MeerkatMachine,
    sid: &SessionId,
    expected: RuntimeState,
    context: &'static str,
) -> RuntimeState {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let state = adapter
                .runtime_state(sid)
                .await
                .expect("runtime state read should succeed");
            if state == expected {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect(context)
}

struct HarnessRuntimeStore {
    inner: meerkat_runtime::store::InMemoryRuntimeStore,
    fail_atomic_apply: AtomicBool,
    fail_recovery_read: AtomicBool,
    fail_durable_tail_recovery_source: AtomicBool,
    fail_commit_machine_lifecycle_now: AtomicBool,
    /// Fail commit_machine_lifecycle after N successful calls (None = never fail).
    fail_commit_machine_lifecycle_after: Option<usize>,
    /// Delay commit_machine_lifecycle after N successful calls (None = never delay).
    delay_commit_machine_lifecycle_after: Option<usize>,
    commit_machine_lifecycle_delay: Duration,
    commit_machine_lifecycle_calls: AtomicUsize,
    load_input_states_delay: Duration,
    fail_persist_input_state_after: Option<usize>,
    persist_input_state_calls: AtomicUsize,
    fail_lifecycle_load_for: Option<LogicalRuntimeId>,
}

impl HarnessRuntimeStore {
    fn new() -> Self {
        Self {
            inner: meerkat_runtime::store::InMemoryRuntimeStore::new(),
            fail_atomic_apply: AtomicBool::new(false),
            fail_recovery_read: AtomicBool::new(false),
            fail_durable_tail_recovery_source: AtomicBool::new(false),
            fail_commit_machine_lifecycle_now: AtomicBool::new(false),
            fail_commit_machine_lifecycle_after: None,
            delay_commit_machine_lifecycle_after: None,
            commit_machine_lifecycle_delay: Duration::ZERO,
            commit_machine_lifecycle_calls: AtomicUsize::new(0),
            load_input_states_delay: Duration::ZERO,
            fail_persist_input_state_after: None,
            persist_input_state_calls: AtomicUsize::new(0),
            fail_lifecycle_load_for: None,
        }
    }

    fn failing_atomic_apply() -> Self {
        Self {
            fail_atomic_apply: AtomicBool::new(true),
            ..Self::new()
        }
    }

    fn set_fail_atomic_apply(&self, fail: bool) {
        self.fail_atomic_apply.store(fail, Ordering::SeqCst);
    }

    #[cfg(feature = "test-support")]
    fn set_fail_recovery_read(&self, fail: bool) {
        self.fail_recovery_read.store(fail, Ordering::SeqCst);
    }

    #[cfg(feature = "test-support")]
    fn set_fail_durable_tail_recovery_source(&self, fail: bool) {
        self.fail_durable_tail_recovery_source
            .store(fail, Ordering::SeqCst);
    }

    fn delayed_recover(delay: Duration) -> Self {
        Self {
            load_input_states_delay: delay,
            ..Self::new()
        }
    }

    fn fail_lifecycle_load_for(runtime_id: LogicalRuntimeId) -> Self {
        Self {
            fail_lifecycle_load_for: Some(runtime_id),
            ..Self::new()
        }
    }

    fn failing_lifecycle_commit() -> Self {
        Self::failing_lifecycle_commit_after(1)
    }

    fn failing_lifecycle_commit_after(successful_calls: usize) -> Self {
        Self {
            fail_commit_machine_lifecycle_after: Some(successful_calls),
            ..Self::new()
        }
    }

    fn failing_terminal_snapshot() -> Self {
        Self {
            // Recovery calls commit_machine_lifecycle once (call 0 succeeds),
            // the terminal event call (call 1) fails.
            fail_commit_machine_lifecycle_after: Some(1),
            ..Self::new()
        }
    }

    fn delayed_terminal_lifecycle_commit(delay: Duration) -> Self {
        Self {
            delay_commit_machine_lifecycle_after: Some(1),
            commit_machine_lifecycle_delay: delay,
            ..Self::new()
        }
    }

    fn commit_machine_lifecycle_calls(&self) -> usize {
        self.commit_machine_lifecycle_calls.load(Ordering::SeqCst)
    }

    fn set_fail_commit_machine_lifecycle_now(&self, fail: bool) {
        self.fail_commit_machine_lifecycle_now
            .store(fail, Ordering::SeqCst);
    }

    async fn before_machine_lifecycle_commit(&self) -> Result<(), RuntimeStoreError> {
        let call_index = self
            .commit_machine_lifecycle_calls
            .fetch_add(1, Ordering::SeqCst);
        if self
            .fail_commit_machine_lifecycle_now
            .load(Ordering::SeqCst)
        {
            return Err(RuntimeStoreError::WriteFailed(
                "synthetic commit_machine_lifecycle failure".to_string(),
            ));
        }
        if self
            .fail_commit_machine_lifecycle_after
            .is_some_and(|fail_after| call_index >= fail_after)
        {
            return Err(RuntimeStoreError::WriteFailed(
                "synthetic commit_machine_lifecycle failure".to_string(),
            ));
        }
        if self
            .delay_commit_machine_lifecycle_after
            .is_some_and(|delay_after| call_index >= delay_after)
            && !self.commit_machine_lifecycle_delay.is_zero()
        {
            tokio::time::sleep(self.commit_machine_lifecycle_delay).await;
        }
        Ok(())
    }
}

struct CountingArchiveHook {
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl meerkat_runtime::MachineSessionArchivePostCommitHook for CountingArchiveHook {
    async fn after_runtime_retire_commit(
        &self,
    ) -> Result<(), meerkat_runtime::RuntimeControlPlaneError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct GatedArchiveHook {
    attempts: AtomicUsize,
    completions: AtomicUsize,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait::async_trait]
impl meerkat_runtime::MachineSessionArchivePostCommitHook for GatedArchiveHook {
    async fn after_runtime_retire_commit(
        &self,
    ) -> Result<(), meerkat_runtime::RuntimeControlPlaneError> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        if attempt == 0 {
            // notify_one stores a permit if the test is not waiting yet.
            self.entered.notify_one();
            self.release.notified().await;
        }
        self.completions.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[async_trait::async_trait]
impl RuntimeStore for HarnessRuntimeStore {
    fn session_authority_ops(&self) -> &dyn meerkat_runtime::store::RuntimeSessionAuthorityOps {
        self.inner.session_authority_ops()
    }

    fn session_persistence_profile(
        &self,
    ) -> meerkat_runtime::store::RuntimeSessionPersistenceProfile {
        if self
            .fail_durable_tail_recovery_source
            .load(Ordering::SeqCst)
        {
            meerkat_runtime::store::RuntimeSessionPersistenceProfile::HeadCanonicalV1
        } else {
            RuntimeStore::session_persistence_profile(&self.inner)
        }
    }

    async fn load_durable_tail_recovery_source(
        &self,
        runtime_id: &LogicalRuntimeId,
    ) -> Result<Option<meerkat_runtime::store::PreparedDurableTailRecoverySource>, RuntimeStoreError>
    {
        if self
            .fail_durable_tail_recovery_source
            .load(Ordering::SeqCst)
        {
            return Err(RuntimeStoreError::ReadFailed(
                "synthetic durable-tail recovery source failure".to_string(),
            ));
        }
        self.inner
            .load_durable_tail_recovery_source(runtime_id)
            .await
    }

    fn supports_compaction_projection_outbox(&self) -> bool {
        self.inner.supports_compaction_projection_outbox()
    }

    async fn list_runtimes_with_recovery_work(
        &self,
    ) -> Result<Vec<LogicalRuntimeId>, RuntimeStoreError> {
        self.inner.list_runtimes_with_recovery_work().await
    }

    fn input_state_batch_cas_implementation_profile(
        &self,
    ) -> meerkat_runtime::store::InputStateBatchCasImplementationProfile {
        self.inner.input_state_batch_cas_implementation_profile()
    }

    async fn commit_prepared_session_boundary(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        request: meerkat_runtime::store::PreparedRuntimeSessionCommit,
    ) -> Result<meerkat_runtime::store::PreparedRuntimeSessionCommitResult, RuntimeStoreError> {
        use meerkat_runtime::store::PreparedRuntimeSessionCommitKind;

        if self.fail_atomic_apply.load(Ordering::SeqCst) {
            return Err(RuntimeStoreError::WriteFailed(
                "synthetic atomic service-turn commit failure".to_string(),
            ));
        }
        if request.kind() == PreparedRuntimeSessionCommitKind::ServiceTurnTerminal
            && self
                .fail_commit_machine_lifecycle_now
                .load(Ordering::SeqCst)
        {
            return Err(RuntimeStoreError::WriteFailed(
                "synthetic atomic service-turn commit failure".to_string(),
            ));
        }
        if matches!(
            request.kind(),
            PreparedRuntimeSessionCommitKind::MachineTerminal
                | PreparedRuntimeSessionCommitKind::Recovery
        ) {
            self.before_machine_lifecycle_commit().await?;
        }
        self.inner
            .commit_prepared_session_boundary(runtime_id, request)
            .await
    }

    async fn observe_machine_lifecycle(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
    ) -> Result<meerkat_runtime::store::MachineLifecycleObservation, RuntimeStoreError> {
        self.inner.observe_machine_lifecycle(runtime_id).await
    }

    async fn compare_and_swap_machine_lifecycle(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        expected: meerkat_runtime::store::MachineLifecycleExpectedVersion,
        replacement: meerkat_runtime::store::MachineLifecycleCommit,
    ) -> Result<meerkat_runtime::store::MachineLifecycleCasOutcome, RuntimeStoreError> {
        self.before_machine_lifecycle_commit().await?;
        self.inner
            .compare_and_swap_machine_lifecycle(runtime_id, expected, replacement)
            .await
    }

    async fn commit_session_snapshot(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        session_delta: SerializedSessionSnapshot,
    ) -> Result<(), RuntimeStoreError> {
        self.inner
            .commit_session_snapshot(runtime_id, session_delta)
            .await
    }

    async fn commit_prepared_whole_blob_rewrite_boundary(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        boundary: meerkat_runtime::store::PreparedWholeBlobRewriteStoreParts,
    ) -> Result<meerkat_runtime::store::WholeBlobStoreAuthority, RuntimeStoreError> {
        self.inner
            .commit_prepared_whole_blob_rewrite_boundary(runtime_id, boundary)
            .await
    }

    async fn atomic_apply(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        session_delta: Option<SerializedSessionSnapshot>,
        receipt: meerkat_core::lifecycle::RunBoundaryReceipt,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: Option<meerkat_core::types::SessionId>,
    ) -> Result<(), RuntimeStoreError> {
        if self.fail_atomic_apply.load(Ordering::SeqCst) {
            return Err(RuntimeStoreError::WriteFailed(
                "synthetic atomic_apply failure".to_string(),
            ));
        }
        self.inner
            .atomic_apply(
                runtime_id,
                session_delta,
                receipt,
                input_updates,
                session_store_key,
            )
            .await
    }

    async fn atomic_apply_with_machine_lifecycle(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        session_delta: SerializedSessionSnapshot,
        receipt: meerkat_core::lifecycle::RunBoundaryReceipt,
        machine_lifecycle: meerkat_runtime::store::MachineLifecycleCommit,
        input_updates: Vec<InputStatePersistenceRecord>,
        session_store_key: meerkat_core::types::SessionId,
    ) -> Result<(), RuntimeStoreError> {
        if self.fail_atomic_apply.load(Ordering::SeqCst)
            || self
                .fail_commit_machine_lifecycle_now
                .load(Ordering::SeqCst)
        {
            return Err(RuntimeStoreError::WriteFailed(
                "synthetic atomic service-turn commit failure".to_string(),
            ));
        }
        self.inner
            .atomic_apply_with_machine_lifecycle(
                runtime_id,
                session_delta,
                receipt,
                machine_lifecycle,
                input_updates,
                session_store_key,
            )
            .await
    }

    async fn load_input_states(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
    ) -> Result<Vec<meerkat_runtime::InputStateRow>, RuntimeStoreError> {
        if !self.load_input_states_delay.is_zero() {
            tokio::time::sleep(self.load_input_states_delay).await;
        }
        self.inner.load_input_states(runtime_id).await
    }

    async fn load_input_states_with_versions(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
    ) -> Result<meerkat_runtime::store::PreparedRecoveryInputSnapshot, RuntimeStoreError> {
        if self.fail_recovery_read.load(Ordering::SeqCst) {
            return Err(RuntimeStoreError::ReadFailed(
                "synthetic cold recovery read failure".to_string(),
            ));
        }
        self.inner.load_input_states_with_versions(runtime_id).await
    }

    async fn load_boundary_receipt(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        run_id: &RunId,
        sequence: u64,
    ) -> Result<Option<meerkat_core::lifecycle::RunBoundaryReceipt>, RuntimeStoreError> {
        self.inner
            .load_boundary_receipt(runtime_id, run_id, sequence)
            .await
    }

    async fn load_session_snapshot(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
    ) -> Result<Option<std::sync::Arc<Vec<u8>>>, RuntimeStoreError> {
        self.inner.load_session_snapshot(runtime_id).await
    }

    async fn load_pending_compaction_projections(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
    ) -> Result<Vec<meerkat_core::CompactionProjectionIntent>, RuntimeStoreError> {
        self.inner
            .load_pending_compaction_projections(runtime_id)
            .await
    }

    async fn mark_compaction_projection_finalized(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        projection: &meerkat_core::CompactionProjectionId,
    ) -> Result<(), RuntimeStoreError> {
        self.inner
            .mark_compaction_projection_finalized(runtime_id, projection)
            .await
    }

    async fn clear_session_snapshot(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
    ) -> Result<(), RuntimeStoreError> {
        self.inner.clear_session_snapshot(runtime_id).await
    }

    async fn replace_session_snapshot_if_current(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        expected_current: &[u8],
        replacement: Vec<u8>,
    ) -> Result<bool, RuntimeStoreError> {
        self.inner
            .replace_session_snapshot_if_current(runtime_id, expected_current, replacement)
            .await
    }

    async fn clear_session_snapshot_if_current(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        expected_current: &[u8],
    ) -> Result<bool, RuntimeStoreError> {
        self.inner
            .clear_session_snapshot_if_current(runtime_id, expected_current)
            .await
    }

    async fn persist_input_state(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        state: &InputStatePersistenceRecord,
    ) -> Result<(), RuntimeStoreError> {
        let call_index = self
            .persist_input_state_calls
            .fetch_add(1, Ordering::SeqCst);
        if self
            .fail_persist_input_state_after
            .is_some_and(|fail_after| call_index >= fail_after)
        {
            return Err(RuntimeStoreError::WriteFailed(
                "synthetic persist_input_state failure".to_string(),
            ));
        }
        self.inner.persist_input_state(runtime_id, state).await
    }

    async fn persist_input_states_atomically(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        states: &[InputStatePersistenceRecord],
    ) -> Result<(), RuntimeStoreError> {
        self.inner
            .persist_input_states_atomically(runtime_id, states)
            .await
    }

    async fn compare_and_swap_input_states_atomically(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        expected: &[StoredInputState],
        replacements: &[InputStatePersistenceRecord],
    ) -> Result<meerkat_runtime::store::InputStateBatchCasOutcome, RuntimeStoreError> {
        self.inner
            .compare_and_swap_input_states_atomically(runtime_id, expected, replacements)
            .await
    }

    async fn compare_and_swap_input_states_atomically_with_fence(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        expected: &[StoredInputState],
        replacements: &[InputStatePersistenceRecord],
        write_fence: Arc<dyn meerkat_runtime::store::RuntimeStoreWriteFence>,
    ) -> Result<meerkat_runtime::store::FencedInputStateBatchCasOutcome, RuntimeStoreError> {
        self.inner
            .compare_and_swap_input_states_atomically_with_fence(
                runtime_id,
                expected,
                replacements,
                write_fence,
            )
            .await
    }

    async fn compare_and_swap_recovery_input_states_atomically(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        expected_revision: meerkat_runtime::store::RecoveryInputSetRevision,
        mutations: &[meerkat_runtime::store::RecoveryInputStateMutation],
    ) -> Result<meerkat_runtime::store::InputStateBatchCasOutcome, RuntimeStoreError> {
        self.inner
            .compare_and_swap_recovery_input_states_atomically(
                runtime_id,
                expected_revision,
                mutations,
            )
            .await
    }

    async fn compare_and_swap_recovery_input_states_atomically_with_fence(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        expected_revision: meerkat_runtime::store::RecoveryInputSetRevision,
        mutations: &[meerkat_runtime::store::RecoveryInputStateMutation],
        write_fence: Arc<dyn meerkat_runtime::store::RuntimeStoreWriteFence>,
    ) -> Result<meerkat_runtime::store::FencedInputStateBatchCasOutcome, RuntimeStoreError> {
        self.inner
            .compare_and_swap_recovery_input_states_atomically_with_fence(
                runtime_id,
                expected_revision,
                mutations,
                write_fence,
            )
            .await
    }

    async fn load_input_state_by_idempotency_key(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        key: &meerkat_runtime::identifiers::IdempotencyKey,
    ) -> Result<Option<meerkat_runtime::store::ExactInputStateObservation>, RuntimeStoreError> {
        self.inner
            .load_input_state_by_idempotency_key(runtime_id, key)
            .await
    }

    async fn load_input_states_by_ids(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        input_ids: &[InputId],
    ) -> Result<Vec<Option<StoredInputState>>, RuntimeStoreError> {
        self.inner
            .load_input_states_by_ids(runtime_id, input_ids)
            .await
    }

    async fn load_pending_terminal_owner_ids_page(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        after: Option<&InputId>,
        limit: usize,
    ) -> Result<Vec<InputId>, RuntimeStoreError> {
        self.inner
            .load_pending_terminal_owner_ids_page(runtime_id, after, limit)
            .await
    }

    async fn load_input_state(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        input_id: &InputId,
    ) -> Result<Option<StoredInputState>, RuntimeStoreError> {
        self.inner.load_input_state(runtime_id, input_id).await
    }

    async fn load_machine_lifecycle_record(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
    ) -> Result<Option<Vec<u8>>, RuntimeStoreError> {
        if self.fail_lifecycle_load_for.as_ref() == Some(runtime_id) {
            return Err(RuntimeStoreError::ReadFailed(
                "synthetic legacy lifecycle load failure".to_string(),
            ));
        }
        self.inner.load_machine_lifecycle_record(runtime_id).await
    }

    async fn commit_machine_lifecycle(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        commit: meerkat_runtime::store::MachineLifecycleCommit,
        input_states: &[InputStatePersistenceRecord],
    ) -> Result<(), RuntimeStoreError> {
        self.before_machine_lifecycle_commit().await?;
        self.inner
            .commit_machine_lifecycle(runtime_id, commit, input_states)
            .await
    }

    async fn commit_unregister_finalization(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        finalization: meerkat_runtime::store::UnregisterFinalizationCommit,
    ) -> Result<(), RuntimeStoreError> {
        self.before_machine_lifecycle_commit().await?;
        self.inner
            .commit_unregister_finalization(runtime_id, finalization)
            .await
    }

    async fn persist_ops_lifecycle(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        snapshot: &meerkat_runtime::PersistedOpsSnapshot,
    ) -> Result<(), RuntimeStoreError> {
        self.inner.persist_ops_lifecycle(runtime_id, snapshot).await
    }

    async fn initialize_ops_lifecycle_if_absent(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
        candidate: &meerkat_runtime::PersistedOpsSnapshot,
    ) -> Result<meerkat_runtime::PersistedOpsSnapshot, RuntimeStoreError> {
        self.inner
            .initialize_ops_lifecycle_if_absent(runtime_id, candidate)
            .await
    }

    async fn load_ops_lifecycle(
        &self,
        runtime_id: &meerkat_runtime::identifiers::LogicalRuntimeId,
    ) -> Result<Option<meerkat_runtime::PersistedOpsSnapshot>, RuntimeStoreError> {
        self.inner.load_ops_lifecycle(runtime_id).await
    }
}

#[tokio::test]
async fn ephemeral_adapter_accept_and_query() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let input = make_prompt("hello");
    let outcome = adapter.accept_input(&sid, input).await.unwrap();
    assert!(outcome.is_accepted());

    let state = adapter.runtime_state(&sid).await.unwrap();
    assert_eq!(state, RuntimeState::Idle);

    let active = adapter.list_active_inputs(&sid).await.unwrap();
    assert_eq!(active.len(), 1);
}

#[tokio::test]
async fn accept_input_without_wake_keeps_idle_runtime_idle() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let input = make_prompt("queued-only");
    let input_id = input.header().id.clone();
    let outcome = adapter
        .accept_input_without_wake(&sid, input)
        .await
        .unwrap();
    assert!(outcome.is_accepted());

    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Idle,
        "queue-only admission must not wake an idle runtime"
    );
    assert_eq!(
        adapter.list_active_inputs(&sid).await.unwrap(),
        vec![input_id],
        "queue-only admission should still stage the input for later processing"
    );
}

#[tokio::test]
async fn persistent_adapter_accept() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, memory_blob_store()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let input = make_prompt("hello");
    let outcome = adapter.accept_input(&sid, input).await.unwrap();
    assert!(outcome.is_accepted());
}

/// `make_prompt` with one inline image whose address is
/// `image_prompt_blob_id(label)`.
fn make_image_prompt(label: &str) -> Input {
    let Input::Prompt(mut prompt) = make_prompt("look") else {
        unreachable!("make_prompt makes a prompt input");
    };
    prompt.content = meerkat_core::types::ContentInput::Blocks(vec![
        meerkat_core::types::ContentBlock::Text {
            text: "look".to_string(),
        },
        meerkat_core::types::ContentBlock::Image {
            media_type: "image/png".to_string(),
            data: meerkat_core::types::ImageData::Inline {
                data: format!("base64-{label}"),
            },
        },
    ]);
    Input::Prompt(prompt)
}

fn image_prompt_blob_id(label: &str) -> meerkat_core::BlobId {
    meerkat_core::blob::content_blob_id("image/png", &format!("base64-{label}"))
}

/// A session whose owner gave its registration the session's own blob
/// store keeps the images of the inputs its driver admits in that store,
/// and nothing of them in the store the machine was made with.
#[tokio::test]
async fn a_session_given_its_own_blob_store_keeps_its_admitted_images_there() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let of_the_machine = Arc::new(MemoryBlobStore::new());
    let of_the_session = Arc::new(MemoryBlobStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, of_the_machine.clone()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    assert!(
        adapter
            .bind_session_blob_store(&sid, of_the_session.clone())
            .await,
        "the registered session has a driver to give the store to"
    );

    let outcome = adapter
        .accept_input(&sid, make_image_prompt("bound"))
        .await
        .unwrap();
    assert!(outcome.is_accepted());

    let blob_id = image_prompt_blob_id("bound");
    assert!(
        of_the_session.exists(&blob_id).await.unwrap(),
        "the admitted input's image must be in the session's own store"
    );
    assert!(
        !of_the_machine.exists(&blob_id).await.unwrap(),
        "the admitted input's image must not be in the machine's store"
    );
}

/// Control: a session nobody gave a store keeps its admitted images in the
/// store the machine was made with, as before; and a session the machine
/// has no registration for has no driver to be given one.
#[tokio::test]
async fn a_session_given_no_blob_store_keeps_its_admitted_images_in_the_machines() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let of_the_machine = Arc::new(MemoryBlobStore::new());
    let of_another_session = Arc::new(MemoryBlobStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, of_the_machine.clone()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    assert!(
        !adapter
            .bind_session_blob_store(&SessionId::new(), of_another_session.clone())
            .await,
        "a session with no registration has no driver"
    );

    let outcome = adapter
        .accept_input(&sid, make_image_prompt("unbound"))
        .await
        .unwrap();
    assert!(outcome.is_accepted());

    let blob_id = image_prompt_blob_id("unbound");
    assert!(of_the_machine.exists(&blob_id).await.unwrap());
    assert!(!of_another_session.exists(&blob_id).await.unwrap());
}

/// A session keeps the store its owner gave it: a session given one before
/// it is registered is made with it, and so is a later registration of the
/// session after its first one is gone.
#[tokio::test]
async fn a_sessions_blob_store_is_kept_for_its_later_registrations() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let of_the_machine = Arc::new(MemoryBlobStore::new());
    let of_the_session = Arc::new(MemoryBlobStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, of_the_machine.clone()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    assert!(
        !adapter
            .bind_session_blob_store(&sid, of_the_session.clone())
            .await,
        "no registration stands yet"
    );
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let outcome = adapter
        .accept_input(&sid, make_image_prompt("first-registration"))
        .await
        .unwrap();
    assert!(outcome.is_accepted());
    let blob_id = image_prompt_blob_id("first-registration");
    assert!(of_the_session.exists(&blob_id).await.unwrap());
    assert!(!of_the_machine.exists(&blob_id).await.unwrap());

    adapter
        .unregister_session(&sid)
        .await
        .expect("unregister session");
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session again");
    let outcome = adapter
        .accept_input(&sid, make_image_prompt("later-registration"))
        .await
        .unwrap();
    assert!(outcome.is_accepted());
    let blob_id = image_prompt_blob_id("later-registration");
    assert!(
        of_the_session.exists(&blob_id).await.unwrap(),
        "the later registration's driver must keep the session's own store"
    );
    assert!(!of_the_machine.exists(&blob_id).await.unwrap());
}

/// A blob store that takes nothing: what a host that must not let an
/// unbound session write the machine's own store makes the machine with.
struct TakesNothingBlobStore;

#[async_trait::async_trait]
impl BlobStore for TakesNothingBlobStore {
    async fn put_image(
        &self,
        _media_type: &str,
        _data: &str,
    ) -> Result<meerkat_core::BlobRef, meerkat_core::BlobStoreError> {
        Err(meerkat_core::BlobStoreError::Unsupported(
            "no owner gave this session a blob store".to_string(),
        ))
    }

    async fn get(
        &self,
        blob_id: &meerkat_core::BlobId,
    ) -> Result<meerkat_core::BlobPayload, meerkat_core::BlobStoreError> {
        Err(meerkat_core::BlobStoreError::NotFound(blob_id.clone()))
    }

    async fn delete(
        &self,
        _blob_id: &meerkat_core::BlobId,
    ) -> Result<(), meerkat_core::BlobStoreError> {
        Ok(())
    }

    fn is_persistent(&self) -> bool {
        false
    }
}

/// On a machine made with a store that takes nothing, a session no owner
/// gave a store is refused an input that carries an image, and nothing of
/// it is kept; an input with no image is admitted as ever; and once the
/// session's owner gives it its store, the image is admitted and kept there.
#[tokio::test]
async fn a_session_given_no_blob_store_is_refused_an_image_where_the_machines_store_takes_none() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let of_the_session = Arc::new(MemoryBlobStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, Arc::new(TakesNothingBlobStore))
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let text = adapter.accept_input(&sid, make_prompt("no image")).await;
    assert!(
        text.as_ref().is_ok_and(|outcome| outcome.is_accepted()),
        "an input with no image needs no blob store: {text:?}"
    );
    let refused = adapter
        .accept_input(&sid, make_image_prompt("unbound"))
        .await;
    assert!(
        refused.is_err(),
        "an image input of a session with no store must be refused: {refused:?}"
    );
    assert_eq!(
        adapter.list_active_inputs(&sid).await.unwrap().len(),
        1,
        "the refused input must not be admitted"
    );

    assert!(
        adapter
            .bind_session_blob_store(&sid, of_the_session.clone())
            .await
    );
    let outcome = adapter
        .accept_input(&sid, make_image_prompt("bound"))
        .await
        .unwrap();
    assert!(outcome.is_accepted());
    assert!(
        of_the_session
            .exists(&image_prompt_blob_id("bound"))
            .await
            .unwrap()
    );
}

/// The store a session's peer attachments are read from is the one its
/// owner gave it, and the machine's own for a session no owner gave one: a
/// blob only the session's store holds is found for that session and not
/// for the other, and a blob only the machine's store holds is found for
/// the other and not for that session.
#[tokio::test]
async fn a_sessions_peer_attachments_are_read_from_the_store_its_owner_gave_it() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let of_the_machine = Arc::new(MemoryBlobStore::new());
    let of_the_session = Arc::new(MemoryBlobStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, of_the_machine.clone()).expect("persistent machine"),
    );
    let given_a_store = SessionId::new();
    let given_none = SessionId::new();
    adapter
        .bind_session_blob_store(&given_a_store, of_the_session.clone())
        .await;
    let in_the_sessions = of_the_session
        .put_image("image/png", "base64-of-the-session")
        .await
        .unwrap()
        .blob_id;
    let in_the_machines = of_the_machine
        .put_image("image/png", "base64-of-the-machine")
        .await
        .unwrap()
        .blob_id;

    let for_the_session = adapter
        .peer_attachment_blob_store_of(&given_a_store)
        .expect("the session's own store");
    assert!(for_the_session.exists(&in_the_sessions).await.unwrap());
    assert!(
        !for_the_session.exists(&in_the_machines).await.unwrap(),
        "a session with a store of its own is not shown the machine's blobs"
    );
    let for_the_other = adapter
        .peer_attachment_blob_store_of(&given_none)
        .expect("the machine's own store");
    assert!(for_the_other.exists(&in_the_machines).await.unwrap());
    assert!(
        !for_the_other.exists(&in_the_sessions).await.unwrap(),
        "a session no owner gave a store is not shown another session's blobs"
    );
}

/// The store a session's sends read what they attach from is asked at each
/// read: made before the session's owner gave the session its store, it
/// finds the machine's blobs; from the moment the owner gives the store it
/// finds that store's and no longer the machine's; and once the machine is
/// gone it finds none.
#[tokio::test]
async fn a_sessions_store_for_its_sends_is_asked_at_each_read() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let of_the_machine = Arc::new(MemoryBlobStore::new());
    let of_the_session = Arc::new(MemoryBlobStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, of_the_machine.clone()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    let in_the_sessions = of_the_session
        .put_image("image/png", "base64-of-the-session")
        .await
        .unwrap()
        .blob_id;
    let in_the_machines = of_the_machine
        .put_image("image/png", "base64-of-the-machine")
        .await
        .unwrap()
        .blob_id;

    let for_sends = adapter.peer_attachment_blob_store_for_sends(&sid);
    assert!(for_sends.exists(&in_the_machines).await.unwrap());
    assert!(!for_sends.exists(&in_the_sessions).await.unwrap());

    adapter
        .bind_session_blob_store(&sid, of_the_session.clone())
        .await;
    assert!(for_sends.exists(&in_the_sessions).await.unwrap());
    assert!(
        for_sends
            .get_with_encoded_limit(&in_the_sessions, usize::MAX)
            .await
            .is_ok()
    );
    assert!(
        !for_sends.exists(&in_the_machines).await.unwrap(),
        "once the session has its own store its sends read no blob of the machine's"
    );

    drop(adapter);
    assert!(matches!(
        for_sends.get(&in_the_sessions).await,
        Err(meerkat_core::BlobStoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn lifecycle_commit_failure_restores_pre_retire_authority() {
    let store = Arc::new(HarnessRuntimeStore::failing_lifecycle_commit());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let runtime_id = LogicalRuntimeId::for_session(&sid);

    let input = make_prompt("retire rollback");
    let input_id = input.id().clone();
    adapter
        .accept_input_without_wake(&sid, input)
        .await
        .expect("input admission should succeed before lifecycle failure");

    let err = meerkat_runtime::traits::RuntimeControlPlane::retire(&*adapter, &runtime_id)
        .await
        .expect_err("retire should surface lifecycle commit failure");
    assert!(
        err.to_string()
            .contains("synthetic commit_machine_lifecycle failure"),
        "unexpected error: {err}",
    );
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Idle,
        "failed retire persistence must restore the pre-retire generated authority",
    );
    assert_eq!(
        adapter.list_active_inputs(&sid).await.unwrap(),
        vec![input_id],
        "failed retire must not abandon active input projection without generated input lifecycle authority",
    );
    assert_ne!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Retired),
        "failed retire must not claim durable retired truth when persistence rejected it",
    );
}

#[tokio::test]
async fn archive_post_commit_hook_does_not_run_before_failed_retire_commit() {
    let store = Arc::new(HarnessRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register hook failure fixture");
    let hook = Arc::new(CountingArchiveHook {
        calls: AtomicUsize::new(0),
    });
    store.set_fail_commit_machine_lifecycle_now(true);
    let failed_lease = adapter
        .prepare_session_archive_lease(&sid)
        .await
        .expect("prepare failed retire lease")
        .expect("registered runtime has archive lease");
    let error = adapter
        .retire_session_with_archive_lease_and_post_commit_hook_before(
            failed_lease,
            hook.clone(),
            meerkat_core::time_compat::Instant::now() + Duration::from_secs(2),
        )
        .await
        .expect_err("durable retire commit failure must surface");
    assert!(
        error
            .to_string()
            .contains("synthetic commit_machine_lifecycle failure")
    );
    assert_eq!(hook.calls.load(Ordering::SeqCst), 0);

    store.set_fail_commit_machine_lifecycle_now(false);
    let retry_adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    retry_adapter
        .register_session(sid.clone())
        .await
        .expect("cold retry reconstructs failed retire registration");
    let retry_lease = retry_adapter
        .prepare_session_archive_lease(&sid)
        .await
        .expect("prepare retry lease")
        .expect("failed commit retains registration");
    retry_adapter
        .retire_session_with_archive_lease_and_post_commit_hook_before(
            retry_lease,
            hook.clone(),
            meerkat_core::time_compat::Instant::now() + Duration::from_secs(2),
        )
        .await
        .expect("retry commits then invokes exact hook");
    assert_eq!(hook.calls.load(Ordering::SeqCst), 1);
}

/// A caller cancelled while the archive's post-commit hook runs detaches the
/// retire instead of cancelling it: once it holds the session gate, the
/// retire runs in its own task, so the hook still runs to completion, once,
/// after durable Retired, and only then is the gate free. A later archive of
/// the retired runtime invokes the hook again, which the hook contract makes
/// idempotent.
#[tokio::test]
async fn a_cancelled_archive_caller_leaves_its_post_commit_hook_to_finish() {
    let store = Arc::new(HarnessRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&sid);
    adapter
        .register_session(sid.clone())
        .await
        .expect("register cancellation fixture");
    let hook = Arc::new(GatedArchiveHook {
        attempts: AtomicUsize::new(0),
        completions: AtomicUsize::new(0),
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let lease = adapter
        .prepare_session_archive_lease(&sid)
        .await
        .expect("prepare gated lease")
        .expect("registered runtime has archive lease");
    let task_adapter = Arc::clone(&adapter);
    let task_hook = Arc::clone(&hook);
    let task = tokio::spawn(async move {
        task_adapter
            .retire_session_with_archive_lease_and_post_commit_hook_before(
                lease,
                task_hook,
                meerkat_core::time_compat::Instant::now() + Duration::from_secs(2),
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), hook.entered.notified())
        .await
        .expect("the archive post-commit hook should start");
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Retired),
        "hook must begin only after durable Retired"
    );
    task.abort();
    let _ = task.await;
    assert_eq!(
        hook.completions.load(Ordering::SeqCst),
        0,
        "the hook still waits for its release"
    );
    hook.release.notify_one();
    let retry_lease = tokio::time::timeout(
        Duration::from_secs(5),
        adapter.prepare_session_archive_lease(&sid),
    )
    .await
    .expect("the detached retire finishes its hook and releases the session gate")
    .expect("prepare an archive lease after the detached retire")
    .expect("the retired runtime keeps its registration");
    assert_eq!(hook.attempts.load(Ordering::SeqCst), 1);
    assert_eq!(
        hook.completions.load(Ordering::SeqCst),
        1,
        "the detached retire completed its hook"
    );
    adapter
        .retire_session_with_archive_lease_and_post_commit_hook_before(
            retry_lease,
            hook.clone(),
            meerkat_core::time_compat::Instant::now() + Duration::from_secs(2),
        )
        .await
        .expect("a later archive of the retired runtime invokes the hook again");
    assert_eq!(hook.attempts.load(Ordering::SeqCst), 2);
    assert_eq!(hook.completions.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn destroy_lifecycle_commit_failure_leaves_live_projection_repair_blocked() {
    let store = Arc::new(HarnessRuntimeStore::failing_lifecycle_commit());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let runtime_id = LogicalRuntimeId::for_session(&sid);

    let input = make_prompt("destroy rollback");
    let input_id = input.id().clone();
    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, input)
        .await
        .expect("input admission should succeed before lifecycle failure");
    assert!(outcome.is_accepted());
    let handle = handle.expect("accepted input should produce a completion handle");

    let err = meerkat_runtime::traits::RuntimeControlPlane::destroy(&*adapter, &runtime_id)
        .await
        .expect_err("destroy should surface lifecycle commit failure");
    assert!(
        err.to_string()
            .contains("synthetic commit_machine_lifecycle failure"),
        "unexpected error: {err}",
    );
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Destroyed,
        "an uncertain destroy commit must leave the staged terminal projection fail-closed",
    );
    assert!(
        adapter.list_active_inputs(&sid).await.unwrap().is_empty(),
        "repair-blocked destroy must not republish pre-destroy input work as live authority",
    );
    assert_ne!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Destroyed),
        "failed destroy must not persist destroyed runtime truth",
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), handle.wait())
            .await
            .is_err(),
        "an uncertain destroy must not claim a durable completion outcome",
    );
    let terminal_input = adapter
        .input_state(&sid, &input_id)
        .await
        .unwrap()
        .expect("repair-blocked projection should retain the staged terminal row");
    assert_eq!(
        terminal_input.seed.phase,
        meerkat_runtime::InputLifecycleState::Abandoned,
        "repair-blocked destroy must expose the input only as its staged terminal projection"
    );
}

#[tokio::test]
async fn service_turn_terminal_atomic_commit_failure_rolls_back_lifecycle_publication() {
    let store = Arc::new(HarnessRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&sid);
    let bindings = adapter
        .prepare_bindings(sid.clone())
        .await
        .expect("prepare runtime bindings");
    let turn_identity = adapter
        .capture_service_turn_identity(&sid)
        .await
        .expect("capture exact service-turn runtime identity");
    let run_id = RunId::new();
    bindings
        .turn_state()
        .start_immediate_append(run_id.clone())
        .expect("start service turn through runtime handle");
    bindings
        .turn_state()
        .primitive_applied(run_id.clone())
        .expect("service turn must reach a generated terminal before commit");
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Running,
        "service turn should put the machine in a running lifecycle before terminal commit"
    );
    let snapshot_before = store.load_session_snapshot(&runtime_id).await.unwrap();

    store.set_fail_commit_machine_lifecycle_now(true);
    let session_commit =
        BoundSessionCommit::sealed(Arc::new(meerkat_core::Session::with_id(sid.clone()))).unwrap();
    let mut commit_lease = adapter
        .prepare_service_turn_commit_lease(&turn_identity)
        .await
        .expect("acquire exact service-turn commit lease");
    let err = adapter
        .commit_service_turn_terminal_receipt_with_lease(&mut commit_lease, session_commit)
        .await
        .expect_err("atomic terminal commit failure should surface");
    assert!(
        err.to_string()
            .contains("synthetic atomic service-turn commit failure"),
        "unexpected error: {err}",
    );

    let snapshot = bindings.turn_state().snapshot();
    assert_eq!(
        snapshot.active_run_id, None,
        "terminal turn snapshots hide the live binding behind terminal_run_id"
    );
    assert_eq!(
        snapshot.turn_phase,
        meerkat_core::turn_execution_authority::TurnPhase::Completed,
        "failed durable commit must preserve the generated terminal that predated it"
    );
    assert_eq!(
        snapshot.terminal_outcome,
        Some(meerkat_core::TurnTerminalOutcome::Completed)
    );
    assert_eq!(snapshot.terminal_run_id.as_ref(), Some(&run_id));
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Attached,
        "the generated terminal predates persistence and returns the live executor to Attached"
    );
    assert!(
        store
            .load_boundary_receipt(&runtime_id, &run_id, 1)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.load_session_snapshot(&runtime_id).await.unwrap(),
        snapshot_before
    );
}

/// A direct service turn is committed by the machine's service-turn commit,
/// not by the runtime loop. When it commits as a completed run, the job ends
/// its boundary carried are taken with it. A hard-failure terminal committed
/// the same way is a failed run and takes nothing: the next run of that
/// session lists the ends again.
#[tokio::test]
async fn a_direct_service_turn_takes_the_ends_it_carried_only_when_it_commits_as_completed() {
    use meerkat_core::ops_lifecycle::{CompletionCursorConsumer, OpsLifecycleRegistry};

    // One session whose direct service turn carries the ends through `END`
    // and then reaches the terminal `fails` asks for; the turn is committed
    // through the service-turn commit. Answers the applied cursor after the
    // commit and where another run of the session lists from.
    const END: u64 = 3;
    async fn commit_one_service_turn(fails: bool) -> (u64, u64, u64) {
        let store = Arc::new(HarnessRuntimeStore::new());
        let adapter = Arc::new(
            MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
                .expect("persistent machine"),
        );
        let sid = SessionId::new();
        let bindings = adapter
            .prepare_bindings(sid.clone())
            .await
            .expect("prepare runtime bindings");
        let registry = Arc::clone(bindings.ops_lifecycle());
        let turn_identity = adapter
            .capture_service_turn_identity(&sid)
            .await
            .expect("capture exact service-turn runtime identity");
        let run_id = RunId::new();
        bindings
            .turn_state()
            .start_immediate_append(run_id.clone())
            .expect("start direct service turn");
        // The turn's boundary places the ends in a request.
        assert_eq!(
            OpsLifecycleRegistry::carry_completion_cursor(registry.as_ref(), &run_id, END)
                .expect("the boundary carries"),
            END
        );
        if fails {
            bindings
                .turn_state()
                .fatal_failure(
                    run_id.clone(),
                    meerkat_core::turn_execution_authority::TurnFailureSource::new(
                        meerkat_core::turn_execution_authority::TurnFailureSourceKind::ToolError,
                        "direct service tool failure",
                    ),
                )
                .expect("terminalize direct service turn through generated authority");
        } else {
            bindings
                .turn_state()
                .primitive_applied(run_id.clone())
                .expect("the service turn reaches its completed terminal");
        }
        let session_commit =
            BoundSessionCommit::sealed(Arc::new(meerkat_core::Session::with_id(sid.clone())))
                .unwrap();
        let mut commit_lease = adapter
            .prepare_service_turn_commit_lease(&turn_identity)
            .await
            .expect("acquire exact service-turn commit lease");
        adapter
            .commit_service_turn_terminal_receipt_with_lease(&mut commit_lease, session_commit)
            .await
            .expect("the service turn commits");
        drop(commit_lease);

        let applied = OpsLifecycleRegistry::completion_cursor(
            registry.as_ref(),
            CompletionCursorConsumer::AgentApplied,
        )
        .expect("the applied cursor is readable")
        .unwrap_or(0);
        let next = OpsLifecycleRegistry::classify_completion_told_through(
            registry.as_ref(),
            &RunId::new(),
        )
        .expect("the registry answers the classification")
        .expect("the runtime registry carries");
        (applied, next.cursor, next.first_told_after)
    }

    assert_eq!(
        commit_one_service_turn(true).await,
        (0, 0, END),
        "a failed service turn takes nothing: the next run lists its ends again"
    );
    assert_eq!(
        commit_one_service_turn(false).await,
        (END, END, END),
        "a completed service turn takes the ends it carried"
    );
}

#[tokio::test]
async fn service_turn_commit_rejects_nonterminal_generated_state_before_publication() {
    let store = Arc::new(HarnessRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&sid);
    let bindings = adapter
        .prepare_bindings(sid.clone())
        .await
        .expect("prepare runtime bindings");
    let turn_identity = adapter
        .capture_service_turn_identity(&sid)
        .await
        .expect("capture exact service-turn runtime identity");
    let run_id = RunId::new();
    bindings
        .turn_state()
        .start_immediate_append(run_id.clone())
        .expect("start nonterminal direct service turn");
    let snapshot_before = store.load_session_snapshot(&runtime_id).await.unwrap();

    let session_commit =
        BoundSessionCommit::sealed(Arc::new(meerkat_core::Session::with_id(sid.clone()))).unwrap();
    let mut commit_lease = adapter
        .prepare_service_turn_commit_lease(&turn_identity)
        .await
        .expect("acquire exact service-turn commit lease");
    let error = adapter
        .commit_service_turn_terminal_receipt_with_lease(&mut commit_lease, session_commit)
        .await
        .expect_err("service commit must not manufacture completion");
    assert!(
        error.to_string().contains("generated terminal"),
        "unexpected nonterminal rejection: {error}"
    );
    let turn = bindings.turn_state().snapshot();
    assert_eq!(turn.active_run_id.as_ref(), Some(&run_id));
    assert_eq!(turn.terminal_run_id, None);
    assert_eq!(
        turn.turn_phase,
        meerkat_core::turn_execution_authority::TurnPhase::ApplyingPrimitive
    );
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Running
    );
    assert!(
        store
            .load_boundary_receipt(&runtime_id, &run_id, 1)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        store.load_session_snapshot(&runtime_id).await.unwrap(),
        snapshot_before
    );
}

#[tokio::test]
async fn failed_service_turn_atomically_commits_snapshot_receipt_and_lifecycle() {
    let store = Arc::new(HarnessRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&sid);
    let bindings = adapter
        .prepare_bindings(sid.clone())
        .await
        .expect("prepare runtime bindings");
    let turn_identity = adapter
        .capture_service_turn_identity(&sid)
        .await
        .expect("capture exact service-turn runtime identity");
    let run_id = RunId::new();
    bindings
        .turn_state()
        .start_immediate_append(run_id.clone())
        .expect("start direct failed service turn");
    bindings
        .turn_state()
        .fatal_failure(
            run_id.clone(),
            meerkat_core::turn_execution_authority::TurnFailureSource::new(
                meerkat_core::turn_execution_authority::TurnFailureSourceKind::ToolError,
                "direct service tool failure",
            ),
        )
        .expect("terminalize direct service turn through generated authority");

    let mut session = meerkat_core::Session::with_id(sid.clone());
    session.push(meerkat_core::types::Message::User(
        meerkat_core::types::UserMessage::text("failed service transcript"),
    ));
    let session = Arc::new(session);
    let session_commit = BoundSessionCommit::sealed(Arc::clone(&session)).unwrap();
    let session_snapshot = session_commit
        .whole_blob_artifact()
        .expect("materialize one exact whole-blob artifact")
        .bytes_arc();
    let mut commit_lease = adapter
        .prepare_service_turn_commit_lease(&turn_identity)
        .await
        .expect("acquire exact service-turn commit lease");
    adapter
        .commit_service_turn_terminal_receipt_with_lease(&mut commit_lease, session_commit)
        .await
        .expect("failed service turn should commit through one atomic runtime transaction");

    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Attached,
        "failed service turn must return to its generated pre-run lifecycle"
    );
    let terminal = bindings.turn_state().snapshot();
    assert_eq!(
        terminal.turn_phase,
        meerkat_core::turn_execution_authority::TurnPhase::Failed
    );
    assert_eq!(terminal.active_run_id, None);
    assert_eq!(terminal.terminal_run_id, Some(run_id.clone()));
    assert_eq!(
        store.load_session_snapshot(&runtime_id).await.unwrap(),
        Some(session_snapshot)
    );
    let receipt = store
        .load_boundary_receipt(&runtime_id, &run_id, 1)
        .await
        .unwrap()
        .expect("failed service turn receipt must be durable");
    assert_eq!(receipt.boundary, RunApplyBoundary::Immediate);
    assert!(receipt.contributing_input_ids.is_empty());
    assert_eq!(receipt.message_count, session.messages().len());
    assert_eq!(
        receipt.conversation_digest,
        Some(
            session
                .transcript_content_digest()
                .expect("digest session messages")
        ),
        "receipt must carry the canonical accumulator digest of the committed session"
    );
    assert!(
        store
            .load_input_states_strict(&runtime_id)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Idle),
        "live Attached is machine-classified as durable Idle"
    );
}

#[tokio::test]
async fn destroy_does_not_publish_destroyed_while_lifecycle_commit_is_in_flight() {
    let store = Arc::new(HarnessRuntimeStore::delayed_terminal_lifecycle_commit(
        Duration::from_millis(250),
    ));
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let runtime_id = LogicalRuntimeId::for_session(&sid);

    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, make_prompt("destroy in flight"))
        .await
        .expect("input admission should succeed before delayed destroy");
    assert!(outcome.is_accepted());
    let handle = handle.expect("accepted input should produce a completion handle");

    let baseline_commits = store.commit_machine_lifecycle_calls();
    let destroy_adapter = Arc::clone(&adapter);
    let destroy_runtime_id = runtime_id.clone();
    let destroy_task = tokio::spawn(async move {
        meerkat_runtime::traits::RuntimeControlPlane::destroy(
            &*destroy_adapter,
            &destroy_runtime_id,
        )
        .await
    });

    wait_for_atomic_usize_at_least(
        &store.commit_machine_lifecycle_calls,
        baseline_commits + 1,
        "destroy lifecycle commit should enter delayed store call",
    )
    .await;

    assert_ne!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Destroyed,
        "in-flight durable destroy commit must not publish visible Destroyed state"
    );
    assert_ne!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Destroyed),
        "in-flight durable destroy commit must not publish durable Destroyed state"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(50), handle.wait())
            .await
            .is_err(),
        "destroy must not terminate completion waiters before durable commit"
    );

    destroy_task
        .await
        .expect("destroy task should not panic")
        .expect("delayed destroy should eventually commit");
    wait_for_runtime_state(
        &adapter,
        &sid,
        RuntimeState::Destroyed,
        "destroy should publish after durable commit",
    )
    .await;
}

#[tokio::test]
async fn async_stop_lifecycle_commit_failure_does_not_publish_stopped() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;

    struct StopRecordingExecutor {
        stop_called: Arc<AtomicBool>,
        cleanup_called: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for StopRecordingExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Err(CoreExecutorError::apply_failed_runtime_turn(
                "unexpected apply during stop regression",
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            self.stop_called.store(true, Ordering::SeqCst);
            Ok(())
        }

        async fn cleanup_after_runtime_stop_terminalized(
            &mut self,
        ) -> Result<(), CoreExecutorError> {
            self.cleanup_called.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    let store = Arc::new(HarnessRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let stop_called = Arc::new(AtomicBool::new(false));
    let cleanup_called = Arc::new(AtomicBool::new(false));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(StopRecordingExecutor {
                stop_called: Arc::clone(&stop_called),
                cleanup_called: Arc::clone(&cleanup_called),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");
    store.set_fail_commit_machine_lifecycle_now(true);

    let stop_error = adapter
        .stop_runtime_executor(&sid, "async stop lifecycle failure")
        .await
        .expect_err("durable stop failure must reach the exact stop acknowledgement");
    assert!(
        stop_error
            .to_string()
            .contains("synthetic commit_machine_lifecycle failure"),
        "stop acknowledgement must retain the durable commit failure: {stop_error}"
    );
    wait_for_atomic_bool(&stop_called, "stop effect should reach executor").await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(
        !cleanup_called.load(Ordering::SeqCst),
        "post-stop cleanup must not run when durable stop terminalization fails"
    );
    assert!(
        adapter.contains_session(&sid).await,
        "failed durable stop terminalization must not unregister the session"
    );
    assert_ne!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Stopped,
        "failed durable stop commit must not publish visible Stopped state"
    );
    assert_ne!(
        load_runtime_state(store.as_ref(), &LogicalRuntimeId::for_session(&sid))
            .await
            .unwrap(),
        Some(RuntimeState::Stopped),
        "failed durable stop commit must not publish durable Stopped state"
    );
}

#[tokio::test]
async fn async_stop_does_not_publish_stopped_while_lifecycle_commit_is_in_flight() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;

    struct StopRecordingExecutor {
        stop_called: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for StopRecordingExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Err(CoreExecutorError::apply_failed_runtime_turn(
                "unexpected apply during stop publish regression",
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            self.stop_called.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    let store = Arc::new(HarnessRuntimeStore::delayed_terminal_lifecycle_commit(
        Duration::from_millis(250),
    ));
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let stop_called = Arc::new(AtomicBool::new(false));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(StopRecordingExecutor {
                stop_called: Arc::clone(&stop_called),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let baseline_commits = store.commit_machine_lifecycle_calls();
    let stop_adapter = Arc::clone(&adapter);
    let stop_sid = sid.clone();
    let stop_task = tokio::spawn(async move {
        stop_adapter
            .stop_runtime_executor(&stop_sid, "delayed async stop")
            .await
    });

    wait_for_atomic_bool(&stop_called, "stop effect should reach executor").await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while store.commit_machine_lifecycle_calls() <= baseline_commits {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("stop lifecycle commit should enter the delayed store call");

    assert_ne!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Stopped,
        "in-flight durable stop commit must not publish visible Stopped state"
    );

    stop_task
        .await
        .expect("stop task should not panic")
        .expect("delayed stop should eventually commit");
    wait_for_runtime_state(
        &adapter,
        &sid,
        RuntimeState::Stopped,
        "stop should publish after durable commit",
    )
    .await;
}

#[tokio::test]
async fn cold_reregister_replaces_destroyed_process_projection_with_idle_shell() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let sid = SessionId::new();

    let adapter = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            memory_blob_store(),
        )
        .expect("persistent machine"),
    );
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let runtime_id = LogicalRuntimeId::for_session(&sid);
    meerkat_runtime::traits::RuntimeControlPlane::destroy(&*adapter, &runtime_id)
        .await
        .expect("destroy should succeed before adapter restart");
    drop(adapter);

    let restarted = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            memory_blob_store(),
        )
        .expect("persistent machine"),
    );
    restarted
        .register_session(sid.clone())
        .await
        .expect("destroyed process phase is observation, not cold authority");
    assert_eq!(
        restarted.runtime_state(&sid).await.unwrap(),
        RuntimeState::Idle
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Idle),
        "cold re-registration must publish a fresh unbound Idle shell",
    );
}

#[tokio::test]
async fn cold_reregister_ignores_legacy_session_uuid_runtime_state_alias() {
    let sid = SessionId::new();
    let legacy_runtime_alias = LogicalRuntimeId::legacy_session_uuid_alias(&sid);
    let store = Arc::new(HarnessRuntimeStore::fail_lifecycle_load_for(
        legacy_runtime_alias,
    ));

    let adapter = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            memory_blob_store(),
        )
        .expect("persistent machine"),
    );
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Idle,
        "cold re-registration must not let the legacy runtime-state alias drive lifecycle",
    );
}

#[tokio::test]
async fn cold_reregister_prefers_canonical_runtime_state_over_stale_legacy_alias() {
    let sid = SessionId::new();
    let legacy_runtime_alias = LogicalRuntimeId::legacy_session_uuid_alias(&sid);
    let store = Arc::new(HarnessRuntimeStore::fail_lifecycle_load_for(
        legacy_runtime_alias,
    ));

    let adapter = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            memory_blob_store(),
        )
        .expect("persistent machine"),
    );
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Idle,
        "cold re-registration must not let stale legacy runtime state override canonical state when both aliases exist",
    );
}

#[tokio::test]
async fn control_plane_receipt_lookup_ignores_legacy_storage_alias() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let sid = SessionId::new();
    let canonical_runtime_id = LogicalRuntimeId::for_session(&sid);
    let legacy_runtime_alias = LogicalRuntimeId::legacy_session_uuid_alias(&sid);
    let run_id = RunId::new();
    let receipt = RunBoundaryReceipt {
        run_id: run_id.clone(),
        boundary: RunApplyBoundary::RunStart,
        contributing_input_ids: Vec::new(),
        conversation_digest: None,
        message_count: 0,
        sequence: 0,
        owner_contributions: Vec::new(),
    };
    store
        .atomic_apply(
            &legacy_runtime_alias,
            None,
            receipt.clone(),
            Vec::new(),
            None,
        )
        .await
        .expect("seed legacy boundary receipt alias");

    let adapter = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            memory_blob_store(),
        )
        .expect("persistent machine"),
    );
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let loaded = meerkat_runtime::traits::RuntimeControlPlane::load_boundary_receipt(
        adapter.as_ref(),
        &canonical_runtime_id,
        &run_id,
        0,
    )
    .await
    .expect("canonical runtime id should be accepted");
    assert!(
        loaded.is_none(),
        "canonical control-plane lookup must not read legacy receipt storage"
    );

    let raw_alias_err = meerkat_runtime::traits::RuntimeControlPlane::load_boundary_receipt(
        adapter.as_ref(),
        &legacy_runtime_alias,
        &run_id,
        0,
    )
    .await
    .expect_err("raw session UUID alias must not resolve as a runtime control-plane id");
    assert!(matches!(
        raw_alias_err,
        meerkat_runtime::traits::RuntimeControlPlaneError::NotFound(_)
    ));
}

#[tokio::test]
async fn unregistered_session_errors() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let result = adapter.accept_input(&sid, make_prompt("hi")).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn unregister_removes_driver() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    adapter
        .unregister_session(&sid)
        .await
        .expect("session should unregister cleanly");

    let result = adapter.runtime_state(&sid).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn recycle_preserves_ephemeral_queued_work() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let first = make_prompt("first");
    let first_id = first.id().clone();
    let second = make_prompt("second");
    let second_id = second.id().clone();
    adapter.accept_input(&sid, first).await.unwrap();
    adapter.accept_input(&sid, second).await.unwrap();

    let runtime_id = LogicalRuntimeId::for_session(&sid);
    let report = meerkat_runtime::RuntimeControlPlane::recycle(&*adapter, &runtime_id)
        .await
        .unwrap();
    assert_eq!(report.inputs_transferred, 2);

    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Idle
    );
    let active_ids = adapter.list_active_inputs(&sid).await.unwrap();
    assert_eq!(active_ids, vec![first_id.clone(), second_id.clone()]);

    let first_state = adapter.input_state(&sid, &first_id).await.unwrap().unwrap();
    let second_state = adapter
        .input_state(&sid, &second_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        first_state.seed.phase,
        meerkat_runtime::InputLifecycleState::Queued
    );
    assert_eq!(
        second_state.seed.phase,
        meerkat_runtime::InputLifecycleState::Queued
    );
}

#[tokio::test]
async fn recycle_preserves_persistent_queued_work() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, memory_blob_store()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let first = make_prompt("first");
    let first_id = first.id().clone();
    let second = make_prompt("second");
    let second_id = second.id().clone();
    adapter.accept_input(&sid, first).await.unwrap();
    adapter.accept_input(&sid, second).await.unwrap();

    let runtime_id = LogicalRuntimeId::for_session(&sid);
    let report = meerkat_runtime::RuntimeControlPlane::recycle(&*adapter, &runtime_id)
        .await
        .unwrap();
    assert_eq!(report.inputs_transferred, 2);

    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Idle
    );
    let active_ids = adapter.list_active_inputs(&sid).await.unwrap();
    assert_eq!(active_ids, vec![first_id.clone(), second_id.clone()]);

    let first_state = adapter.input_state(&sid, &first_id).await.unwrap().unwrap();
    let second_state = adapter
        .input_state(&sid, &second_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        first_state.seed.phase,
        meerkat_runtime::InputLifecycleState::Queued
    );
    assert_eq!(
        second_state.seed.phase,
        meerkat_runtime::InputLifecycleState::Queued
    );
}

#[tokio::test]
async fn recycle_lifecycle_commit_failure_preserves_generated_recycle_authority() {
    let store = Arc::new(HarnessRuntimeStore::failing_lifecycle_commit_after(2));
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let runtime_id = LogicalRuntimeId::for_session(&sid);

    meerkat_runtime::traits::RuntimeControlPlane::retire(&*adapter, &runtime_id)
        .await
        .expect("retire should commit before recycle failure");
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Retired
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Retired)
    );

    let err = meerkat_runtime::traits::RuntimeControlPlane::recycle(&*adapter, &runtime_id)
        .await
        .expect_err("recycle should surface lifecycle commit failure");
    assert!(
        err.to_string()
            .contains("synthetic commit_machine_lifecycle failure"),
        "unexpected error: {err}",
    );
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Idle,
        "failed recycle must preserve the generated Recycle transition",
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Retired),
        "failed recycle must not persist idle runtime truth",
    );
}

#[tokio::test]
async fn recycle_keeps_waiters_for_preserved_pending_input() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};

    struct NoResultExecutor;
    #[async_trait::async_trait]
    impl CoreExecutor for NoResultExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }
        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, make_prompt("survive recycle"))
        .await
        .unwrap();
    assert!(outcome.is_accepted());
    let handle = handle.expect("accepted input should produce a completion handle");

    let runtime_id = LogicalRuntimeId::for_session(&sid);
    let report = meerkat_runtime::RuntimeControlPlane::recycle(&*adapter, &runtime_id)
        .await
        .unwrap();
    assert_eq!(report.inputs_transferred, 1);

    adapter
        .register_session_with_executor(sid.clone(), Box::new(NoResultExecutor))
        .await
        .expect("runtime executor registration should succeed");

    let result = tokio::time::timeout(Duration::from_secs(1), handle.wait())
        .await
        .expect("completion should resolve after recycle + executor attach")
        .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult
        ),
        "recycle should preserve pending waiter linkage for active input, got {result:?}"
    );
}

#[tokio::test]
async fn recycle_attached_runtime_wakes_preserved_queued_work() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::{PeerConvention, PeerInput, ResponseProgressPhase};

    struct CountingExecutor {
        apply_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for CountingExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.apply_calls.fetch_add(1, Ordering::SeqCst);
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    fn make_progress_input(label: &str) -> Input {
        Input::Peer(PeerInput {
            directed_interaction_id: None,
            objective_id: None,
            system_prompts: Vec::new(),
            injected_context: Vec::new(),
            sender_taint: None,
            header: InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: InputId::new(),
                timestamp: Utc::now(),
                source: InputOrigin::Peer {
                    peer_id: "peer-1".into(),
                    display_identity: None,
                    runtime_id: None,
                },
                durability: InputDurability::Ephemeral,
                visibility: InputVisibility::default(),
                idempotency_key: None,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            convention: Some(PeerConvention::ResponseProgress {
                request_id: format!("req-{label}"),
                phase: ResponseProgressPhase::InProgress,
            }),
            content: format!("progress-{label}").into(),
            payload: Some(serde_json::json!({ "label": label })),
            handling_mode: None,
            in_reply_to: None,
        })
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let apply_calls = Arc::new(AtomicUsize::new(0));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(CountingExecutor {
                apply_calls: Arc::clone(&apply_calls),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, make_progress_input("recycle-attached"))
        .await
        .unwrap();
    assert!(outcome.is_accepted());
    let handle = handle.expect("queued progress input should expose a completion handle");

    let runtime_id = LogicalRuntimeId::for_session(&sid);
    let report = meerkat_runtime::RuntimeControlPlane::recycle(&*adapter, &runtime_id)
        .await
        .unwrap();
    assert_eq!(report.inputs_transferred, 1);

    let result = tokio::time::timeout(Duration::from_secs(1), handle.wait())
        .await
        .expect("attached runtime should wake and drain recycled queued work")
        .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult
        ),
        "attached recycle should preserve and drain queued work, got {result:?}"
    );
    assert_eq!(
        apply_calls.load(Ordering::SeqCst),
        1,
        "recycle should wake the existing loop exactly once for preserved queued work"
    );
    let runtime_state = wait_for_runtime_state(
        &adapter,
        &sid,
        RuntimeState::Attached,
        "attached recycle should return the existing loop to Attached",
    )
    .await;
    assert_eq!(runtime_state, RuntimeState::Attached);
}

#[tokio::test]
async fn unregister_session_terminates_pending_completion_waiters() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, make_prompt("pending on unregister"))
        .await
        .unwrap();
    assert!(outcome.is_accepted());
    let handle = handle.expect("accepted input should produce a completion handle");

    adapter
        .unregister_session(&sid)
        .await
        .expect("session should unregister cleanly");

    let result = handle
        .wait()
        .await
        .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::RuntimeTerminated { ref reason, .. }
            if reason == "runtime session unregistered"
        ),
        "unregister should explicitly terminate pending waiters, got {result:?}"
    );
}

/// Test that accept_input with a RuntimeLoop triggers input processing.
#[tokio::test]
async fn accept_with_executor_triggers_loop() {
    use meerkat_core::lifecycle::RunId;
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use std::sync::atomic::{AtomicBool, Ordering};

    // Track whether apply was called
    let apply_called = Arc::new(AtomicBool::new(false));
    let apply_called_clone = apply_called.clone();

    struct TestExecutor {
        called: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for TestExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.called.store(true, Ordering::SeqCst);
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let executor = Box::new(TestExecutor {
        called: apply_called_clone,
    });
    adapter
        .register_session_with_executor(sid.clone(), executor)
        .await
        .expect("runtime executor registration should succeed");

    // Accept input — should trigger the loop
    let input = make_prompt("hello from executor test");
    let outcome = adapter.accept_input(&sid, input).await.unwrap();
    assert!(outcome.is_accepted());

    wait_for_atomic_bool(
        &apply_called,
        "CoreExecutor::apply() should have been called by the RuntimeLoop",
    )
    .await;

    // After processing, the input should be consumed and the runtime back to Attached
    // (executor is still connected, so Attached not Idle).
    let state = wait_for_runtime_state(
        &adapter,
        &sid,
        RuntimeState::Attached,
        "RuntimeLoop should settle back to Attached after committing the executor output",
    )
    .await;
    assert_eq!(state, RuntimeState::Attached);

    // The input should be consumed (terminal)
    let active = adapter.list_active_inputs(&sid).await.unwrap();
    assert!(active.is_empty(), "All inputs should be consumed");
}

#[tokio::test]
async fn runtime_comms_terminal_response_wake_drains_requester_queue() {
    use meerkat_comms::runtime::comms_runtime::CommsRuntime as InprocCommsRuntime;
    use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
    use meerkat_core::comms::{
        CommsCommand, PeerAddress, PeerName, PeerRoute, PeerTransport, TrustedPeerDescriptor,
    };
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_core::{HandlingMode, InteractionId, PeerCorrelationId, ResponseStatus};
    use meerkat_runtime::PeerConvention;
    use meerkat_runtime::meerkat_machine::dsl as mm_dsl;
    use tokio::sync::Notify;
    use uuid::Uuid;

    // Wall-clock ceiling only: the assertions below poll explicit recorder
    // and ledger state, so loaded-runner scheduling is not mistaken for a
    // two-second product liveness contract.
    const LOADED_CI_CONVERGENCE_TIMEOUT: Duration = Duration::from_secs(15);

    struct BlockingRecordingExecutor {
        calls: Arc<AtomicUsize>,
        first_apply_started: Arc<Notify>,
        release_first_apply: Arc<Notify>,
        terminal_notice_request_ids: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for BlockingRecordingExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if call == 1 {
                self.first_apply_started.notify_one();
                self.release_first_apply.notified().await;
            }

            let boundary = match &primitive {
                RunPrimitive::StagedInput(staged) => {
                    for append in &staged.appends {
                        if let meerkat_core::lifecycle::run_primitive::CoreRenderable::SystemNotice {
                            blocks,
                            ..
                        } = &append.content
                        {
                            for block in blocks {
                                if let meerkat_core::types::SystemNoticeBlock::Comms {
                                    kind:
                                        meerkat_core::types::CommsNoticeKind::ResponseTerminal,
                                    request_id: Some(request_id),
                                    ..
                                } = block
                                {
                                    self.terminal_notice_request_ids
                                        .lock()
                                        .expect("terminal_notice_request_ids mutex")
                                        .push(request_id.clone());
                                }
                            }
                        }
                    }
                    staged.boundary
                }
                RunPrimitive::ImmediateAppend(_) => RunApplyBoundary::Immediate,
                _ => RunApplyBoundary::RunStart,
            };

            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    fn descriptor_for_runtime(
        runtime: &InprocCommsRuntime,
    ) -> Result<TrustedPeerDescriptor, String> {
        Ok(TrustedPeerDescriptor {
            peer_id: runtime.public_key().to_peer_id(),
            name: PeerName::new(runtime.participant_name().to_string())?,
            address: PeerAddress::new(PeerTransport::Inproc, runtime.participant_name()),
            pubkey: *runtime.public_key().as_bytes(),
        })
    }

    let suffix = Uuid::new_v4().simple().to_string();
    let name_a = format!("runtime-requester-{suffix}");
    let name_b = format!("runtime-responder-{suffix}");
    let requester_comms =
        Arc::new(InprocCommsRuntime::inproc_only(&name_a).expect("requester comms runtime"));
    let responder_comms =
        Arc::new(InprocCommsRuntime::inproc_only(&name_b).expect("responder comms runtime"));
    let requester_descriptor =
        descriptor_for_runtime(requester_comms.as_ref()).expect("requester descriptor");
    let responder_descriptor =
        descriptor_for_runtime(responder_comms.as_ref()).expect("responder descriptor");

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let bindings = adapter
        .prepare_bindings(sid.clone())
        .await
        .expect("prepare runtime bindings");
    bindings
        .install_peer_comms_on(requester_comms.as_ref())
        .expect("install requester peer-comms handle");
    requester_comms.install_peer_request_response_authority(
        meerkat_comms::PeerRequestResponseAuthority::new(
            Arc::clone(bindings.peer_interaction()),
            Arc::clone(bindings.interaction_stream()),
        ),
    );
    let responder_adapter = Arc::new(MeerkatMachine::ephemeral());
    let responder_sid = SessionId::new();
    let responder_bindings = responder_adapter
        .prepare_bindings(responder_sid.clone())
        .await
        .expect("prepare responder runtime bindings");
    responder_bindings
        .install_peer_comms_on(responder_comms.as_ref())
        .expect("install responder peer-comms handle");
    responder_comms.install_peer_request_response_authority(
        meerkat_comms::PeerRequestResponseAuthority::new(
            Arc::clone(responder_bindings.peer_interaction()),
            Arc::clone(responder_bindings.interaction_stream()),
        ),
    );

    let requester_for_trust: Arc<dyn CoreCommsRuntime> = requester_comms.clone();
    adapter
        .stage_add_direct_peer_endpoint(
            &sid,
            mm_dsl::PeerEndpoint::from(&responder_descriptor),
            requester_for_trust,
        )
        .await
        .expect("requester generated trust should apply");
    let responder_for_trust: Arc<dyn CoreCommsRuntime> = responder_comms.clone();
    responder_adapter
        .stage_add_direct_peer_endpoint(
            &responder_sid,
            mm_dsl::PeerEndpoint::from(&requester_descriptor),
            responder_for_trust,
        )
        .await
        .expect("responder generated trust should apply");

    let calls = Arc::new(AtomicUsize::new(0));
    let first_apply_started = Arc::new(Notify::new());
    let release_first_apply = Arc::new(Notify::new());
    let terminal_notice_request_ids = Arc::new(std::sync::Mutex::new(Vec::new()));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(BlockingRecordingExecutor {
                calls: Arc::clone(&calls),
                first_apply_started: Arc::clone(&first_apply_started),
                release_first_apply: Arc::clone(&release_first_apply),
                terminal_notice_request_ids: Arc::clone(&terminal_notice_request_ids),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let requester_for_drain: Arc<dyn CoreCommsRuntime> = requester_comms.clone();
    assert!(
        adapter
            .update_peer_ingress_context(&sid, true, Some(requester_for_drain))
            .await
            .expect("update peer ingress context"),
        "host-mode requester should spawn comms drain"
    );

    // This test exercises response-terminal wake behavior, not request
    // transport. Seed the exact generated correlation authority directly;
    // PeerRequest is DurableRuntime ingress and cannot be consumed by the
    // volatile response handoff used below.
    let request_id = Uuid::new_v4();
    bindings
        .peer_interaction()
        .request_sent(
            PeerCorrelationId::from_uuid(request_id),
            responder_comms.public_key().to_peer_id(),
        )
        .expect("seed requester outbound request state");
    responder_bindings
        .peer_interaction()
        .request_received(
            PeerCorrelationId::from_uuid(request_id),
            meerkat_core::types::HandlingMode::Queue,
            requester_comms.public_key().to_peer_id(),
        )
        .expect("seed responder inbound request state");

    // Hold the requester only after the outbound request lifecycle is durable.
    // The contract under test is that the terminal response wakes this busy
    // requester, not that request admission can bypass its active apply.
    adapter
        .accept_input(&sid, make_prompt("keep requester busy"))
        .await
        .expect("accept blocking prompt");
    tokio::time::timeout(Duration::from_secs(2), first_apply_started.notified())
        .await
        .expect("first apply should start");

    CoreCommsRuntime::send(
        responder_comms.as_ref(),
        CommsCommand::PeerResponse {
            objective_id: None,
            content_taint: None,
            to: PeerRoute::with_display_name(
                requester_comms.public_key().to_peer_id(),
                PeerName::new(name_a.clone()).expect("requester peer name"),
            ),
            in_reply_to: InteractionId(request_id),
            status: ResponseStatus::Completed,
            result: serde_json::json!({"probe_reply": true}),
            blocks: None,
            handling_mode: Some(HandlingMode::Steer),
        },
    )
    .await
    .expect("send terminal response");

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let active_ids = adapter
                .list_active_inputs(&sid)
                .await
                .expect("active inputs");
            for input_id in active_ids {
                if let Some(state) = adapter
                    .input_state(&sid, &input_id)
                    .await
                    .expect("input state")
                    && matches!(
                        state.state.persisted_input.as_ref(),
                        Some(Input::Peer(meerkat_runtime::PeerInput {
                            convention: Some(PeerConvention::ResponseTerminal { .. }),
                            ..
                        }))
                    )
                {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("terminal response should queue while requester is running");

    // Point-to-point test handshake: `notify_one` stores a permit if the
    // executor was preempted between announcing start and awaiting release.
    release_first_apply.notify_one();
    let terminal_notice_request_ids_for_wait = Arc::clone(&terminal_notice_request_ids);
    tokio::time::timeout(LOADED_CI_CONVERGENCE_TIMEOUT, async move {
        loop {
            let terminal_was_applied = !terminal_notice_request_ids_for_wait
                .lock()
                .expect("terminal_notice_request_ids mutex")
                .is_empty();
            if terminal_was_applied {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("WakeLoop should drain queued peer_response_terminal");

    let request_ids = terminal_notice_request_ids
        .lock()
        .expect("terminal_notice_request_ids mutex")
        .clone();
    assert_eq!(
        request_ids,
        vec![request_id.to_string()],
        "terminal response should render through one typed durable SystemNotice append"
    );
    // `terminal_notice_request_ids` is recorded from inside `CoreExecutor::apply`,
    // before the runtime loop commits the returned receipt and consumes the
    // staged input. Observe the authoritative input ledger instead of racing
    // that post-apply commit under a loaded test runner.
    tokio::time::timeout(LOADED_CI_CONVERGENCE_TIMEOUT, async {
        loop {
            let active_ids = adapter
                .list_active_inputs(&sid)
                .await
                .expect("active inputs after drain");
            let mut terminal_still_active = false;
            for input_id in active_ids {
                if let Some(state) = adapter
                    .input_state(&sid, &input_id)
                    .await
                    .expect("input state")
                    && matches!(
                        state.state.persisted_input.as_ref(),
                        Some(Input::Peer(meerkat_runtime::PeerInput {
                            convention: Some(PeerConvention::ResponseTerminal { .. }),
                            ..
                        }))
                    )
                {
                    terminal_still_active = true;
                    break;
                }
            }
            if !terminal_still_active {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("queued peer_response_terminal must leave the active ledger after WakeLoop");
    assert!(
        calls.load(Ordering::SeqCst) >= 2,
        "requester executor should run once for prompt and once for terminal response"
    );
}

/// Test that a failed executor never strands the input in APC.
#[tokio::test]
async fn failed_executor_does_not_strand_input_in_apc() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;
    use meerkat_runtime::input_state::InputLifecycleState;
    struct FailingExecutor {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for FailingExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(CoreExecutorError::apply_failed_runtime_turn("LLM error"))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(FailingExecutor {
                calls: Arc::clone(&calls),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let input = make_prompt("hello failing");
    let input_id = input.id().clone();
    adapter.accept_input(&sid, input).await.unwrap();

    let is = wait_for_input_state(
        &adapter,
        &sid,
        &input_id,
        "failed executor should leave the input in a non-in-flight state",
        |state| {
            !matches!(
                state.seed.phase,
                InputLifecycleState::Staged | InputLifecycleState::AppliedPendingConsumption
            )
        },
    )
    .await;

    wait_for_atomic_usize_at_least(
        &calls,
        1,
        "failing executor should receive at least one apply attempt",
    )
    .await;
    // Observe the post-failure state, rather than the initial queued state or
    // a subsequent retry's transient Running phase.
    let state = wait_for_runtime_state(
        &adapter,
        &sid,
        RuntimeState::Attached,
        "failed executor should return to Attached",
    )
    .await;
    assert_eq!(state, RuntimeState::Attached);

    // Input should roll back or abandon after retry exhaustion, but never
    // remain stuck in an in-flight lifecycle state.
    assert!(
        matches!(
            is.seed.phase,
            InputLifecycleState::Queued | InputLifecycleState::Abandoned
        ),
        "Failed execution should roll input back or abandon it after retry budget exhaustion, not strand it in AppliedPendingConsumption"
    );
}

#[tokio::test]
async fn failed_executor_stops_retrying_after_stage_budget_exhausted() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;
    use meerkat_runtime::input_state::InputLifecycleState;

    struct CountingFailExecutor {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for CountingFailExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(CoreExecutorError::apply_failed_runtime_turn("always fails"))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(CountingFailExecutor {
                calls: Arc::clone(&calls),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let input = make_prompt("hello failing forever");
    let input_id = input.id().clone();
    adapter.accept_input(&sid, input).await.unwrap();

    wait_for_atomic_usize_at_least(
        &calls,
        1,
        "failing executor should be called before retry-budget assertions",
    )
    .await;
    // The budget is exhausted only by attempts that actually accrue. Waiting
    // for "any non-in-flight phase" would also accept a rolled-back input that
    // parked in Queued after a single attempt, which is the disarmed-member
    // defect wearing a passing assertion.
    let state = wait_for_input_state(
        &adapter,
        &sid,
        &input_id,
        "failed input should terminalize typed once its stage budget is spent",
        |state| state.seed.phase == InputLifecycleState::Abandoned,
    )
    .await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "retry budget should be spent exactly once per stage attempt"
    );
    assert_eq!(state.seed.attempt_count, 3);
    assert_eq!(
        state.seed.terminal_outcome,
        Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::MaxAttemptsExhausted { attempts: 3 },
        }),
        "the generated retry policy owns the terminal outcome"
    );

    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "failed inputs must not keep spinning through fresh run ids"
    );
}

/// Field regression (production deployment, 2026-08-12): a turn failed,
/// its staged input was rolled back to Queued, and nothing re-armed the runtime
/// loop. The input sat queued for 21 minutes with zero further attempts and
/// zero refusals; only an app restart - which wakes on
/// `!active_input_ids().is_empty()` at attachment commit - re-staged it. A
/// sibling input on the same member moved 288 seconds after its own rollback,
/// but only because an unrelated input arrived and woke the loop: the wake was
/// incidental, never owned by the rollback.
///
/// The particular provider error that failed that turn is irrelevant. This
/// drives a deliberately generic turn failure and then supplies NO further
/// stimulus: no second input, no wake, no completion traffic, no restart. The
/// machine's own stage-attempt policy must carry the input to a typed terminal.
#[tokio::test]
async fn generic_turn_failure_re_arms_its_own_rolled_back_input_without_external_stimulus() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;
    use meerkat_runtime::input_state::InputLifecycleState;

    struct GenericTurnFailureExecutor {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for GenericTurnFailureExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(CoreExecutorError::apply_failed_runtime_turn(
                "generic turn failure",
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(GenericTurnFailureExecutor {
                calls: Arc::clone(&calls),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let input = make_prompt("generic failure with nothing else happening");
    let input_id = input.id().clone();
    adapter.accept_input(&sid, input).await.unwrap();

    // Nothing else touches this session from here on.
    let state = wait_for_input_state(
        &adapter,
        &sid,
        &input_id,
        "a failed turn must own the re-arm for the input it rolled back; \
         without it the input parks in Queued until unrelated activity wakes the loop",
        |state| state.seed.phase == InputLifecycleState::Abandoned,
    )
    .await;

    assert_eq!(
        state.seed.attempt_count, 3,
        "every re-arm must accrue a machine-owned stage attempt"
    );
    assert_eq!(
        state.seed.terminal_outcome,
        Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::MaxAttemptsExhausted { attempts: 3 },
        }),
        "the generated retry policy owns the terminal, not the shell"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "the re-arm must be bounded by the machine's stage-attempt budget"
    );

    // The budget is the bound: once the lane is empty the loop parks for real.
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "a terminalized input must not keep spinning through fresh run ids"
    );
    assert!(
        adapter.list_active_inputs(&sid).await.unwrap().is_empty(),
        "a terminalized input must not remain active work"
    );
}

/// Sibling of the re-arm regression: the caller's completion waiter must still
/// resolve on the attempt that failed, AND the durable input must still reach a
/// typed terminal. Converting "caller hangs, input queued forever" into
/// "caller hangs, input abandoned" would be a worse lie than the defect.
#[tokio::test]
async fn generic_turn_failure_resolves_its_completion_waiter_and_terminalizes_the_input() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;
    use meerkat_runtime::input_state::InputLifecycleState;

    struct GenericTurnFailureExecutor;

    #[async_trait::async_trait]
    impl CoreExecutor for GenericTurnFailureExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Err(CoreExecutorError::apply_failed_runtime_turn(
                "generic turn failure",
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(sid.clone(), Box::new(GenericTurnFailureExecutor))
        .await
        .expect("runtime executor registration should succeed");

    let input = make_prompt("generic failure with a waiting caller");
    let input_id = input.id().clone();
    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, input)
        .await
        .unwrap();
    assert!(outcome.is_accepted());

    let result = tokio::time::timeout(
        Duration::from_secs(2),
        handle
            .expect("accepted input should carry a completion handle")
            .wait(),
    )
    .await
    .expect("completion waiter must resolve after a failed turn")
    .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::AbandonedWithError { .. }
                | meerkat_runtime::completion::CompletionOutcome::Abandoned { .. }
        ),
        "a failed turn must report typed failure metadata to its caller, got {result:?}"
    );

    let state = wait_for_input_state(
        &adapter,
        &sid,
        &input_id,
        "a resolved caller waiter must not leave the durable input parked in Queued",
        |state| state.seed.phase == InputLifecycleState::Abandoned,
    )
    .await;
    assert_eq!(
        state.seed.terminal_outcome,
        Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::MaxAttemptsExhausted { attempts: 3 },
        }),
    );
}

/// Wake coalescing contract. `wake_tx` is a bounded `mpsc(16)` written with
/// `try_send`, so wakes are silently dropped when the channel is full and
/// merged whenever several arrive while the loop is inside `process_queue`.
/// That is only sound because ONE wake drains the queue to empty. Prompts never
/// batch with each other (the generated queue batcher breaks after a prompt),
/// so these three inputs are three separate runs from exactly one wake.
#[tokio::test]
async fn one_wake_drains_every_queued_input_so_a_merged_wake_cannot_park_work() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::input_state::InputLifecycleState;

    struct CountingExecutor {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for CountingExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(CountingExecutor {
                calls: Arc::clone(&calls),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let mut input_ids = Vec::new();
    for index in 0..3 {
        let input = make_prompt(&format!("queued without a wake {index}"));
        input_ids.push(input.id().clone());
        adapter
            .accept_input_without_wake(&sid, input)
            .await
            .expect("queued-only admission should succeed");
    }

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "queued-only admission must not process work before a wake"
    );

    assert!(
        adapter
            .wake_runtime_if_active_inputs(&sid)
            .await
            .expect("wake should reach the attached loop"),
        "a single wake must be delivered while queued work exists"
    );

    for input_id in &input_ids {
        let state = wait_for_input_state(
            &adapter,
            &sid,
            input_id,
            "one wake must drain every queued input; a dropped or merged wake \
             must not leave queued work parked",
            |state| state.seed.phase == InputLifecycleState::Consumed,
        )
        .await;
        assert_eq!(state.seed.phase, InputLifecycleState::Consumed);
    }
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "each prompt is its own run, all reached from one wake"
    );
}

/// FIFO head contract for the re-arm: work queued behind a failing head must
/// still make progress, and the head itself must still terminalize typed. The
/// backlog input is the last external stimulus in this test.
#[tokio::test]
async fn queued_backlog_progresses_while_the_failing_head_terminalizes() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::input_state::InputLifecycleState;

    struct HeadFailsExecutor {
        head_id: InputId,
        head_calls: Arc<AtomicUsize>,
        backlog_calls: Arc<AtomicUsize>,
        first_apply_started: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for HeadFailsExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            if primitive.contributing_input_ids().contains(&self.head_id) {
                if self.head_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    self.first_apply_started.notify_one();
                    // Hold the head's first run open long enough for the
                    // backlog input to be admitted behind it.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                return Err(CoreExecutorError::apply_failed_runtime_turn(
                    "generic turn failure",
                ));
            }
            self.backlog_calls.fetch_add(1, Ordering::SeqCst);
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let head = make_prompt("failing head");
    let head_id = head.id().clone();
    let head_calls = Arc::new(AtomicUsize::new(0));
    let backlog_calls = Arc::new(AtomicUsize::new(0));
    let first_apply_started = Arc::new(tokio::sync::Notify::new());

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(HeadFailsExecutor {
                head_id: head_id.clone(),
                head_calls: Arc::clone(&head_calls),
                backlog_calls: Arc::clone(&backlog_calls),
                first_apply_started: Arc::clone(&first_apply_started),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    adapter.accept_input(&sid, head).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), first_apply_started.notified())
        .await
        .expect("the head run should start before the backlog input is queued");

    let backlog = make_prompt("backlog behind the failing head");
    let backlog_id = backlog.id().clone();
    adapter.accept_input(&sid, backlog).await.unwrap();

    let backlog_state = wait_for_input_state(
        &adapter,
        &sid,
        &backlog_id,
        "work queued behind a failing head must still drain",
        |state| state.seed.phase == InputLifecycleState::Consumed,
    )
    .await;
    assert_eq!(backlog_state.seed.phase, InputLifecycleState::Consumed);

    let head_state = wait_for_input_state(
        &adapter,
        &sid,
        &head_id,
        "the failing head must terminalize typed instead of parking in Queued \
         once the backlog behind it is empty",
        |state| state.seed.phase == InputLifecycleState::Abandoned,
    )
    .await;
    assert_eq!(
        head_state.seed.terminal_outcome,
        Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::MaxAttemptsExhausted { attempts: 3 },
        }),
    );
    assert_eq!(
        head_calls.load(Ordering::SeqCst),
        3,
        "the head must consume exactly its machine-owned stage budget"
    );
    assert_eq!(
        backlog_calls.load(Ordering::SeqCst),
        1,
        "the backlog input must run exactly once"
    );
}

#[tokio::test]
async fn failed_executor_continues_processing_backlog() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::input_state::InputLifecycleState;

    struct FailThenSucceedExecutor {
        calls: Arc<AtomicUsize>,
        first_apply_started: Arc<tokio::sync::Notify>,
        release_first: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for FailThenSucceedExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            if call == 0 {
                // Hold the failing run until the backlog input is queued
                // behind it.
                self.first_apply_started.notify_one();
                self.release_first.notified().await;
                return Err(CoreExecutorError::apply_failed_runtime_turn(
                    "first run fails",
                ));
            }
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let first_apply_started = Arc::new(tokio::sync::Notify::new());
    let release_first = Arc::new(tokio::sync::Notify::new());
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(FailThenSucceedExecutor {
                calls: Arc::clone(&calls),
                first_apply_started: Arc::clone(&first_apply_started),
                release_first: Arc::clone(&release_first),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    // The failed head rolls back to the queue and is retried AFTER the backlog
    // behind it: the runs are first (fails), second, first again. So "second
    // is Consumed and the runtime is Attached" does not mean the head has
    // settled: the runtime is Attached between the backlog's run and the
    // head's retry, and the retry can stage the head right after that read.
    // The head's own completion waiter resolves on the failed attempt, so the
    // test joins the retry through an idempotent duplicate instead, which
    // returns a waiter for the in-flight input or none once it is terminal.
    let head_key = meerkat_runtime::identifiers::IdempotencyKey::new("failed-head");
    let mut first = make_prompt("first");
    if let Input::Prompt(ref mut prompt) = first {
        prompt.header.idempotency_key = Some(head_key.clone());
    }
    let first_id = first.id().clone();
    let second = make_prompt("second");
    let second_id = second.id().clone();
    adapter.accept_input(&sid, first).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), first_apply_started.notified())
        .await
        .expect("first apply should start before the backlog input is queued");
    let (second_outcome, second_completion) = adapter
        .accept_input_with_completion(&sid, second)
        .await
        .unwrap();
    assert!(second_outcome.is_accepted());
    release_first.notify_one();

    let second_result = tokio::time::timeout(
        Duration::from_secs(10),
        second_completion
            .expect("the queued backlog input carries a completion waiter")
            .wait(),
    )
    .await
    .expect("runtime loop should keep draining queued backlog after a failed run")
    .expect("the backlog completion waiter resolves");
    assert!(
        matches!(
            second_result,
            meerkat_runtime::completion::CompletionOutcome::Completed(_)
                | meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult
        ),
        "the backlog input completes, got {second_result:?}"
    );
    let second_state = adapter
        .input_state(&sid, &second_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second_state.seed.phase, InputLifecycleState::Consumed);

    let mut head_duplicate = make_prompt("first, joined");
    if let Input::Prompt(ref mut prompt) = head_duplicate {
        prompt.header.idempotency_key = Some(head_key);
    }
    let (head_outcome, head_retry) = adapter
        .accept_input_with_completion(&sid, head_duplicate)
        .await
        .unwrap();
    assert!(
        head_outcome.is_deduplicated(),
        "the duplicate joins the failed head instead of queueing new work"
    );
    if let Some(head_retry) = head_retry {
        tokio::time::timeout(Duration::from_secs(10), head_retry.wait())
            .await
            .expect("the failed head's retry should settle")
            .expect("the head's retry completion waiter resolves");
    }
    let first_state = adapter.input_state(&sid, &first_id).await.unwrap().unwrap();
    assert_eq!(
        first_state.seed.phase,
        InputLifecycleState::Consumed,
        "the initially failed input is retried after the backlog drained and succeeds"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "the head fails once, the backlog runs once, then the head's retry runs once"
    );
    let runtime_state = wait_for_runtime_state(
        &adapter,
        &sid,
        RuntimeState::Attached,
        "runtime should return to Attached after draining queued backlog",
    )
    .await;
    assert_eq!(runtime_state, RuntimeState::Attached);
}

#[tokio::test]
async fn ensure_session_with_executor_upgrades_registered_session() {
    use meerkat_core::lifecycle::RunId;
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::input_state::InputLifecycleState;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct SuccessExecutor {
        called: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for SuccessExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.called.store(true, Ordering::SeqCst);
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let apply_called = Arc::new(AtomicBool::new(false));
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let input = make_prompt("upgrade me");
    let input_id = input.id().clone();
    let outcome = adapter.accept_input(&sid, input).await.unwrap();
    assert!(outcome.is_accepted());

    adapter
        .ensure_session_with_executor(
            sid.clone(),
            Box::new(SuccessExecutor {
                called: Arc::clone(&apply_called),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    wait_for_atomic_bool(
        &apply_called,
        "upgrading an already-registered session should attach a live loop",
    )
    .await;

    let is = wait_for_input_state(
        &adapter,
        &sid,
        &input_id,
        "the pre-upgrade queued input should be processed once the loop is attached",
        |state| state.seed.phase == InputLifecycleState::Consumed,
    )
    .await;
    assert_eq!(
        is.seed.phase,
        InputLifecycleState::Consumed,
        "the pre-upgrade queued input should be processed once the loop is attached"
    );

    let state = adapter.runtime_state(&sid).await.unwrap();
    assert_eq!(state, RuntimeState::Attached);

    let active = adapter.list_active_inputs(&sid).await.unwrap();
    assert!(active.is_empty(), "queued work should drain after upgrade");
}

#[tokio::test]
async fn ensure_session_with_executor_upgrades_racy_registration() {
    use meerkat_core::lifecycle::RunId;
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::input_state::InputLifecycleState;

    struct SuccessExecutor {
        called: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for SuccessExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.called.store(true, Ordering::SeqCst);
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let store = Arc::new(HarnessRuntimeStore::delayed_recover(Duration::from_millis(
        75,
    )));
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, memory_blob_store()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    let apply_called = Arc::new(AtomicBool::new(false));

    let ensure_task = {
        let adapter = Arc::clone(&adapter);
        let sid = sid.clone();
        let apply_called = Arc::clone(&apply_called);
        tokio::spawn(async move {
            adapter
                .ensure_session_with_executor(
                    sid,
                    Box::new(SuccessExecutor {
                        called: apply_called,
                    }),
                )
                .await
                .expect("runtime executor registration should succeed");
        })
    };

    tokio::time::sleep(Duration::from_millis(10)).await;
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    ensure_task.await.unwrap();

    let input = make_prompt("race upgrade");
    let input_id = input.id().clone();
    adapter.accept_input(&sid, input).await.unwrap();

    wait_for_atomic_bool(
        &apply_called,
        "the racy registration path should still attach a live runtime loop",
    )
    .await;
    let state = wait_for_input_state(
        &adapter,
        &sid,
        &input_id,
        "racy registration path should process accepted input",
        |state| state.seed.phase == InputLifecycleState::Consumed,
    )
    .await;
    assert_eq!(state.seed.phase, InputLifecycleState::Consumed);
}

#[tokio::test]
async fn ensure_session_with_executor_repairs_stale_attached_driver() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::input_state::InputLifecycleState;

    struct PanicOnceOnStopExecutor {
        stop_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for PanicOnceOnStopExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            assert!(
                self.stop_calls.fetch_add(1, Ordering::SeqCst) != 0,
                "synthetic stop panic to kill the loop and leave driver attached"
            );
            Ok(())
        }
    }

    struct RecordingExecutor {
        called: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for RecordingExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.called.store(true, Ordering::SeqCst);
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let stop_calls = Arc::new(AtomicUsize::new(0));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(PanicOnceOnStopExecutor {
                stop_calls: Arc::clone(&stop_calls),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Attached
    );

    let stop_error = adapter
        .stop_runtime_executor(&sid, "stale attachment repair test")
        .await
        .expect_err("a panicked stop hook must fail closed without a cleanup acknowledgement");
    assert!(
        stop_error
            .to_string()
            .contains("runtime loop exited without acknowledging required stop cleanup"),
        "unexpected stop error: {stop_error}"
    );

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            match adapter
                .hard_cancel_current_run(&sid, "stale attachment repair probe")
                .await
            {
                Err(RuntimeDriverError::NotReady { .. }) => break,
                _ => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        }
    })
    .await
    .expect("runtime loop should die and leave a stale attached driver state behind");
    assert!(
        !adapter
            .session_has_executor(&sid)
            .await
            .expect("dead-attachment viability query"),
        "generated Active plus a closed attachment is not a viable executor"
    );
    adapter
        .stop_runtime_executor(&sid, "explicitly acknowledge repaired stale stop")
        .await
        .expect("explicit stop retry should consume the retained coordinator failure");

    let apply_called = Arc::new(AtomicBool::new(false));
    adapter
        .ensure_session_with_executor(
            sid.clone(),
            Box::new(RecordingExecutor {
                called: Arc::clone(&apply_called),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let input = make_prompt("repair stale attachment");
    let input_id = input.id().clone();
    adapter.accept_input(&sid, input).await.unwrap();

    // Wait for the OUTCOME, not for the proxy that precedes it.
    //
    // `RecordingExecutor::apply` sets `apply_called` on ENTRY and only then
    // returns the output the runtime still has to process before the input
    // reaches `Consumed` and the runtime reaches `Attached`. Waiting on the
    // flag and asserting the phase immediately afterwards therefore races the
    // repair it is trying to observe: the flag says "apply was entered", and
    // the assertion reads "the repair committed". Those are different facts
    // with a window between them, and on a loaded runner the read lands inside
    // it - observed on a shard where this same commit had already passed the
    // identical lane minutes earlier.
    //
    // The bound is not the bug and raising it would not fix this: the old
    // 1s applied to reaching the proxy, which is fast and was never what
    // timed out. Poll the durable post-condition instead, so the test passes
    // as soon as the repair is real and fails only if it never becomes real.
    tokio::time::timeout(Duration::from_mins(1), async {
        loop {
            let state = adapter.input_state(&sid, &input_id).await.unwrap();
            let runtime_state = adapter.runtime_state(&sid).await.unwrap();
            if state.is_some_and(|state| state.seed.phase == InputLifecycleState::Consumed)
                && runtime_state == RuntimeState::Attached
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("ensuring with executor should repair the stale attached driver");

    assert!(
        apply_called.load(Ordering::SeqCst),
        "the repair must have run the executor, not merely reached the end state"
    );
    let state = adapter.input_state(&sid, &input_id).await.unwrap().unwrap();
    assert_eq!(state.seed.phase, InputLifecycleState::Consumed);
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Attached
    );
}

#[tokio::test]
async fn stop_runtime_executor_keeps_attachment_live_until_stop_completes() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use tokio::sync::Notify;

    struct BlockingStopExecutor {
        stop_entered: Arc<Notify>,
        release_stop: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for BlockingStopExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            self.stop_entered.notify_one();
            self.release_stop.notified().await;
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let stop_entered = Arc::new(Notify::new());
    let release_stop = Arc::new(Notify::new());

    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(BlockingStopExecutor {
                stop_entered: Arc::clone(&stop_entered),
                release_stop: Arc::clone(&release_stop),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let stop_adapter = Arc::clone(&adapter);
    let stop_sid = sid.clone();
    let stop_task = tokio::spawn(async move {
        stop_adapter
            .stop_runtime_executor(&stop_sid, "ownership-stop")
            .await
            .expect("stop command should send successfully");
    });

    stop_entered.notified().await;
    assert!(
        !stop_task.is_finished(),
        "stop must remain pending until executor stop and required cleanup acknowledge"
    );

    assert!(
        adapter.session_has_live_executor_attachment(&sid).await,
        "attachment should remain published while stop is still in progress"
    );

    release_stop.notify_one();
    tokio::time::timeout(Duration::from_secs(1), stop_task)
        .await
        .expect("stop should acknowledge after executor release")
        .expect("stop task should not panic");

    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if adapter.runtime_state(&sid).await.unwrap() == RuntimeState::Stopped {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("runtime should reach Stopped after the blocking stop control is released");
    assert!(
        !adapter.session_has_live_executor_attachment(&sid).await,
        "attachment should be removed after stop completes"
    );

    let err = adapter
        .hard_cancel_current_run(&sid, "stopped runtime interrupt probe")
        .await
        .expect_err("stopped runtime should no longer expose a live attachment");
    assert!(matches!(
        err,
        RuntimeDriverError::NotReady {
            state: RuntimeState::Stopped
        }
    ));
}

#[tokio::test]
async fn stop_terminalization_converges_after_destroy_commits_while_stop_hook_is_in_flight() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use tokio::sync::Notify;

    struct DestroyRacingStopExecutor {
        stop_entered: Arc<Notify>,
        release_stop: Arc<Notify>,
        cleanup_calls: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for DestroyRacingStopExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            self.stop_entered.notify_one();
            self.release_stop.notified().await;
            Ok(())
        }

        async fn cleanup_after_runtime_stop_terminalized(
            &mut self,
        ) -> Result<(), CoreExecutorError> {
            self.cleanup_calls.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    let store = Arc::new(HarnessRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&sid);
    let stop_entered = Arc::new(Notify::new());
    let release_stop = Arc::new(Notify::new());
    let cleanup_calls = Arc::new(AtomicUsize::new(0));

    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(DestroyRacingStopExecutor {
                stop_entered: Arc::clone(&stop_entered),
                release_stop: Arc::clone(&release_stop),
                cleanup_calls: Arc::clone(&cleanup_calls),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let stop_adapter = Arc::clone(&adapter);
    let stop_sid = sid.clone();
    let stop_task = tokio::spawn(async move {
        stop_adapter
            .stop_runtime_executor(&stop_sid, "destroy race")
            .await
    });
    tokio::time::timeout(Duration::from_secs(1), stop_entered.notified())
        .await
        .expect("executor should accept the stop hook");

    tokio::time::timeout(
        Duration::from_secs(1),
        meerkat_runtime::traits::RuntimeControlPlane::destroy(&*adapter, &runtime_id),
    )
    .await
    .expect("destroy must commit while the accepted stop hook remains in flight")
    .expect("destroy should commit");
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Destroyed
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Destroyed),
        "destroy must be durable before stop terminalization resumes"
    );
    assert!(
        !stop_task.is_finished(),
        "stop acknowledgement still requires terminalization and executor cleanup"
    );

    release_stop.notify_one();
    tokio::time::timeout(Duration::from_secs(1), stop_task)
        .await
        .expect("stop should converge after the executor hook is released")
        .expect("stop task should not panic")
        .expect("destroyed terminalization should absorb the late executor exit");
    wait_for_atomic_usize_at_least(
        &cleanup_calls,
        1,
        "destroyed stop terminalization must run required executor cleanup",
    )
    .await;
    assert_eq!(cleanup_calls.load(Ordering::SeqCst), 1);
    assert!(
        !adapter
            .session_has_executor(&sid)
            .await
            .expect("executor attachment query"),
        "cleanup convergence must retire the destroyed executor attachment"
    );
    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Destroyed
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Destroyed),
        "late stop terminalization must not overwrite absorbing destroy authority"
    );
}

#[cfg(feature = "test-support")]
#[tokio::test]
async fn completed_boundary_commit_failure_stops_executor_without_false_durable_terminal() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::input_state::InputLifecycleState;

    struct SuccessExecutor {
        stop_called: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for SuccessExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            self.stop_called.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    let store = Arc::new(HarnessRuntimeStore::failing_atomic_apply());
    let runtime_store: Arc<dyn RuntimeStore> = store.clone();
    let adapter = Arc::new(
        MeerkatMachine::persistent(runtime_store, memory_blob_store()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    let stop_called = Arc::new(AtomicBool::new(false));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(SuccessExecutor {
                stop_called: Arc::clone(&stop_called),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let degraded_registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("registered runtime should expose an exact registration witness");

    let input = make_prompt("loop boundary failure");
    let input_id = input.id().clone();
    adapter.accept_input(&sid, input).await.unwrap();

    wait_for_atomic_bool(
        &stop_called,
        "boundary commit failures should stop the dead executor path",
    )
    .await;
    assert_ne!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Stopped,
        "an uncertain boundary commit must not publish a false live Stopped terminal"
    );
    let state = adapter.input_state(&sid, &input_id).await.unwrap().unwrap();
    assert_ne!(
        state.seed.phase,
        InputLifecycleState::Abandoned,
        "an uncertain boundary commit must not publish a false input terminal"
    );

    // The original boundary fault has ended, but the first supported cold
    // recovery proof is independently unavailable. Disposal must preserve the
    // degraded process shell until that exact recovery read succeeds.
    store.set_fail_atomic_apply(false);
    store.set_fail_recovery_read(true);
    let repair_blocked = tokio::time::timeout(
        Duration::from_secs(2),
        adapter.recover_or_discard_reload_required_registration_if_current(&degraded_registration),
    )
    .await
    .expect("failed durable recovery proof should return without a timing-dependent retry")
    .expect_err("degraded disposal must not remove a shell before cold recovery succeeds");
    assert!(
        adapter.contains_session(&sid).await,
        "failed durable recovery proof must retain the exact degraded registration"
    );
    assert!(
        repair_blocked
            .to_string()
            .contains("synthetic cold recovery read failure"),
        "the supported cold recovery failure must remain observable: {repair_blocked}"
    );

    store.set_fail_recovery_read(false);
    store.set_fail_durable_tail_recovery_source(true);
    let tail_repair_blocked = tokio::time::timeout(
        Duration::from_secs(2),
        adapter.recover_or_discard_reload_required_registration_if_current(&degraded_registration),
    )
    .await
    .expect("durable-tail recovery failure should return without timing-dependent retry")
    .expect_err("cold successor publication must wait for exact durable-tail reconciliation");
    assert!(
        tail_repair_blocked
            .to_string()
            .contains("synthetic durable-tail recovery source failure"),
        "durable-tail failure must remain observable: {tail_repair_blocked}"
    );
    assert!(
        adapter.contains_session(&sid).await,
        "failed durable-tail recovery must retain the degraded registration"
    );

    store.set_fail_durable_tail_recovery_source(false);
    let (successor_published, release_discard_owner) =
        adapter.arm_reload_required_discard_after_successor_publication_test_hook(sid.clone());
    let cancelled_adapter = Arc::clone(&adapter);
    let cancelled_witness = degraded_registration.clone();
    let cancelled_waiter = tokio::spawn(async move {
        cancelled_adapter
            .recover_or_discard_reload_required_registration_if_current(&cancelled_witness)
            .await
    });
    tokio::time::timeout(Duration::from_secs(2), successor_published)
        .await
        .expect("owned recovery worker should publish its cold successor")
        .expect("successor-publication test hook should remain live");
    cancelled_waiter.abort();
    let _ = cancelled_waiter.await;
    release_discard_owner
        .send(())
        .expect("release owned recovery worker after waiter cancellation");

    let disposition = tokio::time::timeout(
        Duration::from_secs(2),
        adapter.recover_or_discard_reload_required_registration_if_current(&degraded_registration),
    )
    .await
    .expect("retry should observe the owned worker's completed replacement")
    .expect("cancelled-waiter retry should preserve durable authority");
    assert_eq!(
        disposition,
        meerkat_runtime::ReloadRequiredRegistrationDisposition::NotCurrent,
        "the detached owner must finish replacement after its first waiter is cancelled"
    );
    assert!(
        adapter.contains_session(&sid).await,
        "exact disposal must atomically publish the recovered cold successor"
    );
    let cold_successor = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("exact disposal publishes a cold successor witness");
    assert_ne!(
        cold_successor, degraded_registration,
        "the degraded witness must not identify the recovered successor"
    );
    assert!(
        adapter
            .registration_is_current_without_runtime_owner(&cold_successor)
            .await,
        "the recovered successor must retain no process-local runtime owner"
    );

    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(SuccessExecutor {
                stop_called: Arc::new(AtomicBool::new(false)),
            }),
        )
        .await
        .expect("the recovered cold successor should accept a new executor");
    assert_eq!(
        adapter
            .recover_or_discard_reload_required_registration_if_current(&degraded_registration,)
            .await
            .expect("stale degraded witness should be an idempotent observation"),
        meerkat_runtime::ReloadRequiredRegistrationDisposition::NotCurrent,
        "an old witness must not remove a same-session successor"
    );
    assert!(
        adapter.contains_session(&sid).await,
        "stale degraded cleanup must leave the successor registered"
    );
}

/// The non-mob half of the same durability contract, driven by the same real
/// store fault and with no explicit disposal call anywhere in the test.
///
/// The test above proves disposal works when a caller explicitly asks for it.
/// Nothing proved that an ordinary session ever gets that ask. A mob member
/// does, through the retire ladder in
/// crates/meerkat-mob/src/runtime/provisioner.rs:2207. A CLI or RPC session has no
/// such ladder, so the only caller it will ever have is registration itself -
/// and registration used to answer a durability skew by handing the caller
/// back a demand for a cold reload that only registration could mint. One
/// durable fact, two consequences, decided by who owned the caller.
///
/// Built on the real fault deliberately. The reroute is guarded on the runtime
/// loop's teardown state, and a hand-aborted loop is exactly how one would
/// accidentally pin a state production never reaches.
#[tokio::test]
async fn degraded_registration_cold_reloads_through_the_ordinary_registration_path() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;

    struct SuccessExecutor {
        stop_called: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for SuccessExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            self.stop_called.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    let store = Arc::new(HarnessRuntimeStore::failing_atomic_apply());
    let runtime_store: Arc<dyn RuntimeStore> = store.clone();
    let adapter = Arc::new(
        MeerkatMachine::persistent(runtime_store, memory_blob_store()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    let stop_called = Arc::new(AtomicBool::new(false));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(SuccessExecutor {
                stop_called: Arc::clone(&stop_called),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");
    let degraded_registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("registered runtime should expose an exact registration witness");

    adapter
        .accept_input(&sid, make_prompt("loop boundary failure"))
        .await
        .unwrap();
    wait_for_atomic_bool(
        &stop_called,
        "boundary commit failures should stop the dead executor path",
    )
    .await;

    // Settle on the wedge itself rather than on the stop hook that precedes
    // it, so this test pins a state instead of a moment. Both readings are the
    // machine's own health vocabulary: the session owes a cold reload it
    // cannot mint, and it is still registered pointing at a runtime loop that
    // teardown refused to clear. Without this the test could race ahead of the
    // loop's exit and report a scheduling accident as a verdict.
    tokio::time::timeout(Duration::from_secs(10), async {
        while !(adapter.reload_required_session_count() == Some(1)
            && adapter.dead_runtime_loop_session_count() == Some(1))
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect(
        "a failed boundary commit must leave exactly the wedge this test exists for: one \
         session owing a cold reload and still holding a dead runtime loop",
    );

    // The transient store fault is over. Durable truth is readable again, so a
    // cold reload can succeed - which is precisely why leaving the session
    // unusable would be a bookkeeping verdict rather than a real terminal.
    store.set_fail_atomic_apply(false);

    // The act under test, and the whole test: the ordinary registration entry
    // point, called exactly as a CLI resume or an RPC re-attach calls it.
    let recovered_stop_called = Arc::new(AtomicBool::new(false));
    tokio::time::timeout(
        Duration::from_secs(10),
        adapter.register_session_with_executor(
            sid.clone(),
            Box::new(SuccessExecutor {
                stop_called: Arc::clone(&recovered_stop_called),
            }),
        ),
    )
    .await
    .expect("registration must not park on a degraded shell's disposal protocol")
    .expect(
        "registration owns the cold reload a durability-degraded session demands; refusing it \
         here strands every non-mob session on a fault the machine can already recover from",
    );

    let cold_successor = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("the recovered registration must expose an exact witness");
    assert_ne!(
        cold_successor, degraded_registration,
        "recovery must publish a replacement registration cold-loaded from durable truth, not \
         republish the unreadable shell as healthy"
    );
    // `reload_required_session_count` is a HEALTH accessor: it reads the session
    // map with `try_read` and returns None when it cannot get a reading, so that
    // a health probe can never block the runtime it is measuring. None therefore
    // means "no measurement was taken", NOT "zero sessions owe a reload" - the
    // exact distinction this release exists to enforce - and a single sample
    // cannot prove anything about the successor. Sampling once made this test
    // fail roughly one run in three, always with `left: None`, which reads as
    // "the successor cannot execute" when it actually means "nobody looked".
    //
    // Await real readings from both nonblocking accessors, then assert on them.
    // A genuine nonzero still fails.
    let mut reload_required = None;
    let mut dead_runtime_loops = None;
    for _ in 0..200 {
        reload_required = adapter.reload_required_session_count();
        dead_runtime_loops = adapter.dead_runtime_loop_session_count();
        if reload_required.is_some() && dead_runtime_loops.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        reload_required,
        Some(0),
        "the successor must be able to execute against durable state"
    );
    assert_eq!(
        dead_runtime_loops,
        Some(0),
        "and it must carry a live runtime loop rather than inherit the corpse"
    );

    // The successor is a working session, not merely a registered one.
    adapter
        .accept_input(&sid, make_prompt("post-recovery turn"))
        .await
        .expect("the recovered session must accept ordinary work again");
}

#[tokio::test]
async fn persistent_machine_rejects_missing_durability_reload_cleanup_capability_before_publish() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError, CoreExecutorPostStopCleanupHandle,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;

    struct UnsupportedCleanupHandle;

    #[async_trait::async_trait]
    impl CoreExecutorPostStopCleanupHandle for UnsupportedCleanupHandle {
        async fn cleanup_after_runtime_stop_terminalized(&self) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    struct UnsupportedPersistentExecutor;

    #[async_trait::async_trait]
    impl CoreExecutor for UnsupportedPersistentExecutor {
        fn machine_managed_post_stop_unregister(&self) -> bool {
            true
        }

        fn post_stop_cleanup_handle(&self) -> Option<Arc<dyn CoreExecutorPostStopCleanupHandle>> {
            Some(Arc::new(UnsupportedCleanupHandle))
        }

        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            unreachable!("unsupported persistent executor must not publish")
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            unreachable!("unsupported persistent executor must not publish")
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            unreachable!("unsupported persistent executor must not publish")
        }
    }

    let store = Arc::new(HarnessRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let error = adapter
        .register_session_with_executor(sid.clone(), Box::new(UnsupportedPersistentExecutor))
        .await
        .expect_err("persistent attachment without degraded cleanup capability must fail");
    assert!(matches!(
        error,
        RuntimeDriverError::ValidationFailed { ref reason }
            if reason.contains("explicit non-terminal durability-reload cleanup capability")
    ));
    assert!(
        !adapter
            .session_has_executor(&sid)
            .await
            .expect("rejected registration has no executor"),
        "capability rejection must happen before executor publication"
    );
}

#[tokio::test]
async fn completed_boundary_commit_failure_marks_completion_authority_unavailable() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::completion::CompletionWaitError;

    struct SuccessExecutor;

    #[async_trait::async_trait]
    impl CoreExecutor for SuccessExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let store = Arc::new(HarnessRuntimeStore::failing_atomic_apply());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, memory_blob_store()).expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(sid.clone(), Box::new(SuccessExecutor))
        .await
        .expect("runtime executor registration should succeed");

    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, make_prompt("loop boundary waiter failure"))
        .await
        .expect("accept should succeed");
    assert!(outcome.is_accepted());
    let handle = handle.expect("accepted input should expose a completion handle");

    let error = tokio::time::timeout(Duration::from_secs(1), handle.wait())
        .await
        .expect("completion waiter should resolve when the runtime loop exits")
        .expect_err("an uncertain durable boundary cannot mint a completion outcome");
    // A rejected boundary commit rolled back, so the waiter fails as a
    // rolled-back boundary carrying the commit's rejection; its public
    // observation stays unavailable completion authority.
    assert!(
        matches!(
            error,
            CompletionWaitError::BoundaryRolledBack { ref detail, .. }
                if detail.contains("synthetic atomic service-turn commit failure")
        ),
        "boundary commit failure should fail the waiter as a rolled-back boundary, got {error:?}"
    );
    assert!(
        matches!(
            error.wait_failure_observation(),
            Some(
                meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailureObservation::AuthorityUnavailable
            )
        ),
        "a rolled-back boundary is observed as unavailable completion authority, got {error:?}"
    );
}

#[tokio::test]
async fn completed_run_runtime_loop_skips_terminal_lifecycle_snapshot_writer() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};

    struct SuccessExecutor {
        adapter: Arc<MeerkatMachine>,
        session_id: SessionId,
        stop_called: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for SuccessExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            self.stop_called.store(true, Ordering::SeqCst);
            self.adapter
                .unregister_session(&self.session_id)
                .await
                .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))?;
            Ok(())
        }
    }

    let store = Arc::new(HarnessRuntimeStore::failing_terminal_snapshot());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let stop_called = Arc::new(AtomicBool::new(false));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(SuccessExecutor {
                adapter: Arc::clone(&adapter),
                session_id: sid.clone(),
                stop_called: Arc::clone(&stop_called),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, make_prompt("loop skips terminal lifecycle snapshot"))
        .await
        .unwrap();
    assert!(outcome.is_accepted());
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        handle
            .expect("accepted input should expose a completion handle")
            .wait(),
    )
    .await
    .expect("completion waiter should resolve")
    .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult
        ),
        "completed runtime loop should not trip the old terminal lifecycle writer, got {result:?}"
    );
    assert_eq!(
        store.commit_machine_lifecycle_calls(),
        1,
        "completed runtime loop must not use the old post-receipt lifecycle snapshot writer"
    );
    assert!(
        !stop_called.load(Ordering::SeqCst),
        "old terminal snapshot failure path should not stop the executor"
    );
}

// ─── Phase A gate tests ───

/// Gate A2: Dedup on terminal input returns (Deduplicated, None) — no hang.
#[tokio::test]
async fn dedup_terminal_input_returns_none_handle() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_core::types::{RunResult, Usage};
    use meerkat_runtime::identifiers::IdempotencyKey;

    struct ResultExecutor;
    #[async_trait::async_trait]
    impl CoreExecutor for ResultExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            let run_result = RunResult {
                reasoning_effort: None,
                text: "done".into(),
                session_id: SessionId::new(),
                usage: Usage::default(),
                turns: 1,
                tool_calls: 0,
                terminal_cause_kind: None,
                structured_output: None,
                extraction_error: None,
                schema_warnings: None,
                skill_diagnostics: None,
                run_usage: None,
                request_usage: Vec::new(),
            };
            Ok(CoreApplyOutput::with_run_result(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                run_result,
            ))
        }
        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(sid.clone(), Box::new(ResultExecutor))
        .await
        .expect("runtime executor registration should succeed");

    // Accept first input with idempotency key
    let key = IdempotencyKey::new("gate-a2");
    let mut input1 = make_prompt("first");
    if let Input::Prompt(ref mut p) = input1 {
        p.header.idempotency_key = Some(key.clone());
    }
    let (outcome1, handle1) = adapter
        .accept_input_with_completion(&sid, input1)
        .await
        .unwrap();
    assert!(outcome1.is_accepted());
    assert!(handle1.is_some(), "accepted input should have a handle");

    // Wait for it to complete
    let result = handle1
        .unwrap()
        .wait()
        .await
        .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::Completed(_)
        ),
        "first input should complete successfully"
    );

    // Now send duplicate — input is already terminal (Consumed)
    let mut input2 = make_prompt("duplicate");
    if let Input::Prompt(ref mut p) = input2 {
        p.header.idempotency_key = Some(key);
    }
    let (outcome2, handle2) = adapter
        .accept_input_with_completion(&sid, input2)
        .await
        .unwrap();
    assert!(
        outcome2.is_deduplicated(),
        "second input with same key should be deduplicated"
    );
    assert!(
        handle2.is_none(),
        "dedup on terminal input should return None handle"
    );
}

/// Gate A3: Dedup on in-flight input returns (Deduplicated, Some(handle))
/// that resolves when the original completes.
#[tokio::test]
async fn dedup_inflight_input_returns_handle_that_resolves() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_core::types::{RunResult, Usage};
    use meerkat_runtime::identifiers::IdempotencyKey;

    struct SlowExecutor;
    #[async_trait::async_trait]
    impl CoreExecutor for SlowExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            // Simulate slow execution so duplicate arrives while in-flight
            tokio::time::sleep(Duration::from_millis(200)).await;
            let run_result = RunResult {
                reasoning_effort: None,
                text: "slow done".into(),
                session_id: SessionId::new(),
                usage: Usage::default(),
                turns: 1,
                tool_calls: 0,
                terminal_cause_kind: None,
                structured_output: None,
                extraction_error: None,
                schema_warnings: None,
                skill_diagnostics: None,
                run_usage: None,
                request_usage: Vec::new(),
            };
            Ok(CoreApplyOutput::with_run_result(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                run_result,
            ))
        }
        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(sid.clone(), Box::new(SlowExecutor))
        .await
        .expect("runtime executor registration should succeed");

    // Accept first input with idempotency key
    let key = IdempotencyKey::new("gate-a3");
    let mut input1 = make_prompt("original");
    if let Input::Prompt(ref mut p) = input1 {
        p.header.idempotency_key = Some(key.clone());
    }
    let (outcome1, handle1) = adapter
        .accept_input_with_completion(&sid, input1)
        .await
        .unwrap();
    assert!(outcome1.is_accepted());

    // Wait briefly so the input is in-flight (Staged/Running), not yet terminal
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Send duplicate while original is still running
    let mut input2 = make_prompt("duplicate");
    if let Input::Prompt(ref mut p) = input2 {
        p.header.idempotency_key = Some(key);
    }
    let (outcome2, handle2) = adapter
        .accept_input_with_completion(&sid, input2)
        .await
        .unwrap();
    assert!(
        outcome2.is_deduplicated(),
        "second input should be deduplicated"
    );
    assert!(
        handle2.is_some(),
        "dedup on in-flight input should return Some(handle)"
    );

    // Both handles should resolve when the original completes
    let result1 = handle1
        .unwrap()
        .wait()
        .await
        .expect("original completion waiter should resolve");
    let result2 = handle2
        .unwrap()
        .wait()
        .await
        .expect("deduplicated completion waiter should resolve");
    assert!(
        matches!(result1, meerkat_runtime::completion::CompletionOutcome::Completed(ref r) if r.text == "slow done"),
        "original handle should complete with result"
    );
    assert!(
        matches!(result2, meerkat_runtime::completion::CompletionOutcome::Completed(ref r) if r.text == "slow done"),
        "duplicate handle should also complete with same result"
    );
}

/// Gate A4 (part 1): resolve_without_result sends CompletedWithoutResult
/// when executor returns no terminal result.
#[tokio::test]
async fn completion_handle_resolves_without_result() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};

    struct NoResultExecutor;
    #[async_trait::async_trait]
    impl CoreExecutor for NoResultExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                // No RunResult
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }
        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(sid.clone(), Box::new(NoResultExecutor))
        .await
        .expect("runtime executor registration should succeed");

    let input = make_prompt("context append");
    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, input)
        .await
        .unwrap();
    assert!(outcome.is_accepted());

    let result = handle
        .unwrap()
        .wait()
        .await
        .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult
        ),
        "executor returning no terminal result should resolve as CompletedWithoutResult, got {result:?}"
    );
}

#[tokio::test]
async fn completion_handle_resolves_cancelled_executor_separately() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;

    struct CancelledExecutor;
    #[async_trait::async_trait]
    impl CoreExecutor for CancelledExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Err(CoreExecutorError::Cancelled)
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(sid.clone(), Box::new(CancelledExecutor))
        .await
        .expect("runtime executor registration should succeed");

    let input = make_prompt("cancelled");
    let input_id = input.id().clone();
    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, input)
        .await
        .unwrap();
    assert!(outcome.is_accepted());

    let result = handle
        .unwrap()
        .wait()
        .await
        .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::Cancelled
        ),
        "executor cancellation should resolve as Cancelled, got {result:?}"
    );

    let state = adapter
        .input_state(&sid, &input_id)
        .await
        .unwrap()
        .expect("cancelled input state should remain observable");
    assert_eq!(
        state.seed.phase,
        meerkat_runtime::InputLifecycleState::Abandoned,
        "cancelled run must not requeue staged contributors"
    );
    assert_eq!(
        state.seed.terminal_outcome,
        Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::Cancelled,
        }),
        "cancelled run must preserve a cancellation-specific input terminal"
    );
    assert!(
        adapter.list_active_inputs(&sid).await.unwrap().is_empty(),
        "cancelled run must not leave active/requeued work"
    );
    let snapshot = adapter
        .meerkat_machine_spine_snapshot(&sid)
        .await
        .expect("snapshot should exist for cancelled runtime");
    assert_eq!(snapshot.control.phase, RuntimeState::Attached);
    let admitted = snapshot
        .inputs
        .admission_order
        .iter()
        .find(|entry| entry.input_id == input_id)
        .expect("cancelled input should remain in admission diagnostics");
    assert_eq!(
        admitted.lifecycle,
        Some(meerkat_runtime::InputLifecycleState::Abandoned)
    );
    assert_eq!(
        admitted.terminal_outcome.clone(),
        Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::Cancelled,
        })
    );
}

#[tokio::test]
async fn persistent_cancelled_executor_persists_cancelled_terminal_not_failed_requeued() {
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;

    struct CancelledExecutor;
    #[async_trait::async_trait]
    impl CoreExecutor for CancelledExecutor {
        async fn apply(
            &mut self,
            _run_id: RunId,
            _primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Err(CoreExecutorError::Cancelled)
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(store.clone() as Arc<dyn RuntimeStore>, memory_blob_store())
            .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&sid);
    adapter
        .register_session_with_executor(sid.clone(), Box::new(CancelledExecutor))
        .await
        .expect("runtime executor registration should succeed");

    let input = make_prompt("persistent cancelled");
    let input_id = input.id().clone();
    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, input)
        .await
        .unwrap();
    assert!(outcome.is_accepted());

    let result = handle
        .unwrap()
        .wait()
        .await
        .expect("completion waiter should resolve");
    assert!(matches!(
        result,
        meerkat_runtime::completion::CompletionOutcome::Cancelled
    ));

    assert_eq!(
        adapter.runtime_state(&sid).await.unwrap(),
        RuntimeState::Attached,
        "cancelled persistent run should publish pre-run phase after durable commit"
    );
    assert_eq!(
        load_runtime_state(store.as_ref(), &runtime_id)
            .await
            .unwrap(),
        Some(RuntimeState::Idle),
        "persistent storage maps live Attached back to Idle for recovery"
    );
    let stored = store
        .load_input_state(&runtime_id, &input_id)
        .await
        .unwrap()
        .expect("cancelled input state should be durable");
    assert_eq!(
        stored.seed.phase,
        meerkat_runtime::InputLifecycleState::Abandoned
    );
    assert_eq!(
        stored.seed.terminal_outcome,
        Some(InputTerminalOutcome::Abandoned {
            reason: InputAbandonReason::Cancelled,
        }),
        "durable input terminal must be cancelled, not failed/requeued"
    );
    assert!(
        adapter.list_active_inputs(&sid).await.unwrap().is_empty(),
        "persistent cancelled run must not requeue staged contributors"
    );
}

/// Gate A5: reset_runtime resolves all pending waiters.
#[tokio::test]
async fn reset_runtime_resolves_pending_waiters() {
    // Register without executor so inputs queue but don't process
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let input = make_prompt("pending");
    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, input)
        .await
        .unwrap();
    assert!(outcome.is_accepted());
    assert!(handle.is_some());

    // Reset the runtime
    adapter.reset_runtime(&sid).await.unwrap();

    // Handle should resolve as terminated
    let result = handle
        .unwrap()
        .wait()
        .await
        .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::RuntimeTerminated { .. }
        ),
        "reset should resolve pending waiters as terminated, got {result:?}"
    );
}

/// Gate A6: retire_runtime without loop resolves waiters.
#[tokio::test]
async fn retire_without_loop_resolves_waiters() {
    // Register without executor (no RuntimeLoop)
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let input = make_prompt("will be retired");
    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, input)
        .await
        .unwrap();
    assert!(outcome.is_accepted());
    assert!(handle.is_some());

    // Retire without loop attached
    adapter.retire_runtime(&sid).await.unwrap();

    // Handle should resolve as terminated since no loop will drain
    let result = handle
        .unwrap()
        .wait()
        .await
        .expect("completion waiter should resolve");
    assert!(
        matches!(
            result,
            meerkat_runtime::completion::CompletionOutcome::RuntimeTerminated { .. }
        ),
        "retire without loop should resolve pending waiters as terminated, got {result:?}"
    );
}

#[tokio::test]
async fn unregister_session_aborts_spawned_drain_and_clears_suppression() {
    use meerkat_core::agent::CommsRuntime;
    use tokio::sync::Notify;

    struct IdleDrainRuntime {
        notify: Arc<Notify>,
    }

    impl IdleDrainRuntime {
        fn new() -> Self {
            Self {
                notify: Arc::new(Notify::new()),
            }
        }
    }

    #[async_trait::async_trait]
    impl CommsRuntime for IdleDrainRuntime {
        fn inbox_notify(&self) -> Arc<Notify> {
            Arc::clone(&self.notify)
        }

        async fn claim_classified_inbox_interaction(
            &self,
        ) -> Result<
            Option<meerkat_core::interaction::PeerIngressQueueClaim>,
            meerkat_core::agent::CommsCapabilityError,
        > {
            Ok(None)
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let comms: Arc<dyn CommsRuntime> = Arc::new(IdleDrainRuntime::new());
    let spawned = adapter
        .update_peer_ingress_context(&sid, true, Some(comms))
        .await
        .expect("update peer ingress context");
    assert!(spawned, "registered host-mode session should spawn a drain");

    // Give the drain task time to start before unregistering.
    tokio::time::sleep(Duration::from_millis(50)).await;

    adapter
        .unregister_session(&sid)
        .await
        .expect("session should unregister cleanly");
    // The session was just unregistered; the wait verdict may be a typed
    // NotFound rejection from the machine rather than success — both prove
    // the drain is no longer running, which is what this test pins below.
    let _ = adapter.wait_comms_drain(&sid).await;
    // Ephemeral unregister fully removes the session: there is no durable store
    // to retain a Destroyed marker (unlike the persistent cold-reregister and
    // recovery-contract paths, which DO preserve canonical Destroyed truth via
    // the store). A subsequent runtime_state lookup therefore resolves to
    // NotFound — the session is gone — rather than a retained NotReady/Destroyed.
    assert!(matches!(
        adapter.runtime_state(&sid).await,
        Err(RuntimeDriverError::NotFound { .. })
    ));
}

#[tokio::test]
async fn idle_non_host_sessions_do_not_spawn_background_comms_drains() {
    use meerkat_core::agent::CommsRuntime;
    use tokio::sync::Notify;

    struct IdleDrainRuntime {
        notify: Arc<Notify>,
    }

    impl IdleDrainRuntime {
        fn new() -> Self {
            Self {
                notify: Arc::new(Notify::new()),
            }
        }
    }

    #[async_trait::async_trait]
    impl CommsRuntime for IdleDrainRuntime {
        fn inbox_notify(&self) -> Arc<Notify> {
            Arc::clone(&self.notify)
        }

        async fn claim_classified_inbox_interaction(
            &self,
        ) -> Result<
            Option<meerkat_core::interaction::PeerIngressQueueClaim>,
            meerkat_core::agent::CommsCapabilityError,
        > {
            Ok(None)
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let comms: Arc<dyn CommsRuntime> = Arc::new(IdleDrainRuntime::new());
    let spawned = adapter
        .update_peer_ingress_context(&sid, false, Some(comms))
        .await
        .expect("update peer ingress context");

    assert!(
        !spawned,
        "idle non-host sessions must not leave a background comms drain alive"
    );
}

#[tokio::test]
async fn attached_sessions_do_not_spawn_comms_drains_without_keep_alive() {
    use meerkat_core::agent::CommsRuntime;
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use tokio::sync::Notify;

    struct IdleDrainRuntime {
        notify: Arc<Notify>,
    }

    impl IdleDrainRuntime {
        fn new() -> Self {
            Self {
                notify: Arc::new(Notify::new()),
            }
        }
    }

    #[async_trait::async_trait]
    impl CommsRuntime for IdleDrainRuntime {
        fn inbox_notify(&self) -> Arc<Notify> {
            Arc::clone(&self.notify)
        }

        async fn claim_classified_inbox_interaction(
            &self,
        ) -> Result<
            Option<meerkat_core::interaction::PeerIngressQueueClaim>,
            meerkat_core::agent::CommsCapabilityError,
        > {
            Ok(None)
        }
    }

    struct NoopExecutor;

    #[async_trait::async_trait]
    impl CoreExecutor for NoopExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(sid.clone(), Box::new(NoopExecutor))
        .await
        .expect("runtime executor registration should succeed");

    let comms: Arc<dyn CommsRuntime> = Arc::new(IdleDrainRuntime::new());
    let spawned = adapter
        .update_peer_ingress_context(&sid, false, Some(comms))
        .await
        .expect("update peer ingress context");

    assert!(
        !spawned,
        "attached sessions should not spawn a comms drain when keep_alive is disabled"
    );

    adapter
        .unregister_session(&sid)
        .await
        .expect("session should unregister cleanly");
}

/// Test that BoundaryApplied fires with correct receipt on success.
#[tokio::test]
async fn successful_execution_fires_boundary_applied() {
    use meerkat_core::lifecycle::RunId;
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
    use meerkat_runtime::input_state::InputLifecycleState;

    struct SuccessExecutor;

    #[async_trait::async_trait]
    impl CoreExecutor for SuccessExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session_with_executor(sid.clone(), Box::new(SuccessExecutor))
        .await
        .expect("runtime executor registration should succeed");

    let input = make_prompt("hello success");
    let input_id = input.id().clone();
    adapter.accept_input(&sid, input).await.unwrap();

    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    // Input should have gone through full lifecycle: Queued → Staged → Applied → APC → Consumed
    let is = adapter.input_state(&sid, &input_id).await.unwrap().unwrap();
    assert_eq!(
        is.seed.phase,
        InputLifecycleState::Consumed,
        "Successful execution should consume the input"
    );

    // Runtime should be back to Attached (executor still connected)
    let state = adapter.runtime_state(&sid).await.unwrap();
    assert_eq!(state, RuntimeState::Attached);
}

// --- session_has_executor tests ---

#[tokio::test]
async fn registered_session_is_not_executor_ready() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let _bindings = adapter.prepare_bindings(sid.clone()).await.unwrap();

    assert!(
        adapter.contains_session(&sid).await,
        "prepare_bindings should register the session"
    );
    assert!(
        !adapter
            .session_has_executor(&sid)
            .await
            .expect("session_has_executor should resolve"),
        "prepare_bindings alone should not attach an executor"
    );
}

#[tokio::test]
async fn executor_attached_session_is_executor_ready() {
    use meerkat_core::lifecycle::RunId;
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};

    struct NoopExecutor;
    #[async_trait::async_trait]
    impl CoreExecutor for NoopExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: RunApplyBoundary::RunStart,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }
        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    let _bindings = adapter.prepare_bindings(sid.clone()).await.unwrap();

    assert!(
        !adapter
            .session_has_executor(&sid)
            .await
            .expect("session_has_executor should resolve"),
        "before executor attachment"
    );

    adapter
        .ensure_session_with_executor(sid.clone(), Box::new(NoopExecutor))
        .await
        .expect("runtime executor registration should succeed");

    assert!(
        adapter
            .session_has_executor(&sid)
            .await
            .expect("session_has_executor should resolve"),
        "after executor attachment"
    );
}

#[tokio::test]
async fn session_has_executor_false_for_unknown() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let unknown = SessionId::new();
    assert!(
        !adapter
            .session_has_executor(&unknown)
            .await
            .expect("session_has_executor should resolve"),
        "unknown session should not have an executor"
    );
}

/// Executor that drives a real turn to its completed terminal and only then
/// fails its runtime completion.
///
/// Nothing about the machine state is hand-built. The executor applies the same
/// generated turn inputs an agent applies (`PrimitiveApplied` ->
/// `LlmReturnedToolCalls(0)` -> `BoundaryComplete`) through the session's own
/// `TurnStateHandle` from `prepare_bindings`, so `BoundaryCompleteCompleted`
/// fires on the exact shared authority the runtime loop reads. The failure it
/// then returns is what an ordinary run-boundary persistence failure looks like
/// from the loop's side: `AgentEvent::TurnCompleted` has already been published
/// to the host, the model call and the tools have already run, and only the
/// save after them failed.
struct CompletedTerminalThenFailingExecutor {
    turn_state: Arc<dyn meerkat_core::handles::TurnStateHandle>,
    calls: Arc<AtomicUsize>,
}

const COMPLETED_TERMINAL_FAILURE_DETAIL: &str =
    "run-boundary session save failed after the turn completed";

#[async_trait::async_trait]
impl meerkat_core::lifecycle::CoreExecutor for CompletedTerminalThenFailingExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        _primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
    ) -> Result<
        meerkat_core::lifecycle::core_executor::CoreApplyOutput,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.turn_state
            .primitive_applied(run_id.clone())
            .expect("the runtime loop signals turn start before apply, so the primitive applies");
        self.turn_state
            .llm_returned_tool_calls(run_id.clone(), 0)
            .expect("a zero-tool-call answer must reach the draining boundary");
        self.turn_state
            .apply_turn_input(
                meerkat_core::turn_execution_authority::TurnExecutionInput::BoundaryComplete {
                    run_id,
                },
            )
            .expect("the completed boundary must reach the machine");
        Err(
            meerkat_core::lifecycle::core_executor::CoreExecutorError::apply_failed_runtime_turn(
                COMPLETED_TERMINAL_FAILURE_DETAIL,
            ),
        )
    }

    async fn cancel_after_boundary(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }
}

async fn completed_terminal_then_failing_session(
    calls: Arc<AtomicUsize>,
) -> (Arc<MeerkatMachine>, SessionId) {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    // The production binding route: the executor drives the same handle a
    // factory-built agent would be handed for this session.
    let bindings = adapter
        .prepare_bindings(sid.clone())
        .await
        .expect("session runtime bindings should prepare");
    let turn_state = Arc::clone(bindings.turn_state());
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(CompletedTerminalThenFailingExecutor { turn_state, calls }),
        )
        .await
        .expect("runtime executor registration should succeed");
    (adapter, sid)
}

/// Field regression (production deployment, 0.8.23). A run whose turn reached a
/// `Completed` terminal and whose runtime-level completion then failed was
/// refused as an incoherent terminal pair. That refusal corrupted the recovery
/// carrier, which ended the runtime loop task, and the session could not run
/// another turn for the remaining life of the process. The host had already
/// been told `AgentEvent::TurnCompleted`, and the completion waiter was never
/// resolved, so a watchdog keyed on turn completion was actively defeated
/// rather than merely uninformed.
#[tokio::test]
async fn completed_terminal_then_failed_runtime_completion_resolves_a_typed_terminal() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (adapter, sid) = completed_terminal_then_failing_session(Arc::clone(&calls)).await;

    let (outcome, handle) = adapter
        .accept_input_with_completion(
            &sid,
            make_prompt("the turn completes and only its persistence fails"),
        )
        .await
        .expect("input should be accepted");
    assert!(outcome.is_accepted());

    let result = tokio::time::timeout(
        Duration::from_secs(5),
        handle
            .expect("accepted input should carry a completion handle")
            .wait(),
    )
    .await
    .expect(
        "a run that completed its turn and then failed its runtime completion must still resolve \
         its caller; hanging here is the field defect",
    )
    .expect("completion waiter should resolve");

    match result {
        meerkat_runtime::completion::CompletionOutcome::AbandonedWithError { reason, error } => {
            assert_eq!(
                error.kind,
                meerkat_core::TurnTerminalCauseKind::RuntimeApplyFailure,
                "the host must receive the typed runtime-apply failure, not silence behind an \
                 AgentEvent::TurnCompleted that lied"
            );
            assert!(
                reason.contains(COMPLETED_TERMINAL_FAILURE_DETAIL),
                "the typed terminal must carry the executor's own failure cause, got {reason}"
            );
        }
        other => panic!("expected a typed runtime-apply-failure terminal, got {other:?}"),
    }
}

/// The carrier fix removes the accidental guard that used to suppress replay:
/// before it, the loop died at the corrupt carrier and never reached the
/// failed-batch backlog. `failed_run_contributor_disposition` classifies from
/// the typed error alone, so an ordinary post-turn persistence failure is
/// `Replayed` and its contributor returns to the work lane. Restaging it
/// re-appends the same content and re-runs the whole turn - a second model call
/// with tools free to fire again, for work whose effects already happened.
///
/// The run must therefore be handed off rather than retried.
///
/// The replay window is closed by a positive signal, never by a sleep. A sleep
/// does not bound something that has not happened yet; it only bounds how long
/// the test was willing to wait for it. The version of this test that slept
/// 400ms did detect the regression, but not because of the sleep: on a build
/// without the teardown routing the restages all land before the completion
/// waiter resolves, so the count was already wrong when the sleep started.
/// Nothing in the test asserted that ordering, and it is not a contract - move
/// the caller's resolution earlier and the same assertion becomes a pure race
/// against a wall clock.
///
/// The signal used instead is the machine's own retirement of the session: once
/// the `MeerkatMachine` no longer holds a registration for this session there
/// is no runtime loop, no executor and no work lane left that could stage the
/// contributor, so the apply count is final rather than merely not-yet-moved.
/// `ListActiveInputs` reports that absence as
/// `RuntimeDriverError::NotReady { state: RuntimeState::Destroyed }`.
///
/// That signal cannot be satisfied early on a regressed build, and this was
/// measured rather than assumed. With the teardown routing removed, the session
/// stays registered and `Attached` with its executor still claimed for as long
/// as the test polls, so the wait cannot pass; the build without the fix can
/// only go red. Load moves how long the red takes to arrive, never whether it
/// arrives.
#[tokio::test]
async fn completed_terminal_then_failed_runtime_completion_refuses_to_replay_the_turn() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (adapter, sid) = completed_terminal_then_failing_session(Arc::clone(&calls)).await;

    let (outcome, handle) = adapter
        .accept_input_with_completion(
            &sid,
            make_prompt("one user instruction, executed exactly once"),
        )
        .await
        .expect("input should be accepted");
    assert!(outcome.is_accepted());

    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        handle
            .expect("accepted input should carry a completion handle")
            .wait(),
    )
    .await
    .expect("the caller must be resolved before the replay window is measured");

    // Generous on purpose: a longer bound can only delay a pass, and the only
    // way to exceed it is for the retirement never to happen, which is the
    // regression itself.
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            // Fail on the replay itself rather than on the wait expiring, so a
            // regressed build reports the count that proves the defect instead
            // of a bare timeout.
            assert_eq!(
                calls.load(Ordering::SeqCst),
                1,
                "the turn was executed again while the shell was still being retired; a run \
                 whose effects already ran must never re-enter the work lane"
            );
            match adapter.list_active_inputs(&sid).await {
                // The session registration is gone: nothing is left that could
                // stage the contributor, so the apply count below is final.
                Err(RuntimeDriverError::NotReady {
                    state: RuntimeState::Destroyed,
                }) => break,
                // Still registered, teardown in flight, or mid-lifecycle. Keep
                // waiting for the retirement rather than sampling a clock.
                Ok(_) | Err(RuntimeDriverError::NotReady { .. }) => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(other) => {
                    panic!("unexpected error while waiting for the shell to be retired: {other}")
                }
            }
        }
    })
    .await
    .expect(
        "the post-mutation failure must retire the session instead of releasing its contributor \
         to the retry lane; a session still registered here means the turn is queued to run a \
         second time",
    );

    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "a turn whose effects already ran must not be executed a second time"
    );
}

/// What a host experiences on the far side of the fail-closed handoff.
///
/// The post-mutation failure hands the runtime loop off to the unregister saga
/// instead of retrying the turn, so the measurable question is whether the
/// shell is actually retired and whether an ordinary host - one with no mob
/// provisioner to call a recovery/discard route for it - can rebuild the
/// session afterwards. Wedging here would be the same class of defect as the
/// one being fixed, one branch later.
///
/// This also measures, rather than assumes, what the still-queued contributor
/// does on the rebuilt session: that number is the deferred replay this fix
/// does not close.
#[tokio::test]
async fn completed_terminal_then_failed_runtime_completion_retires_the_shell_and_rebuilds() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let adapter = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            memory_blob_store(),
        )
        .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let bindings = adapter
        .prepare_bindings(sid.clone())
        .await
        .expect("session runtime bindings should prepare");
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(CompletedTerminalThenFailingExecutor {
                turn_state: Arc::clone(bindings.turn_state()),
                calls: Arc::clone(&calls),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, make_prompt("persisted user instruction"))
        .await
        .expect("input should be accepted");
    assert!(outcome.is_accepted());
    // Kept so the contributor can be read back by identity below. Its
    // machine-owned stage-attempt count is what makes the "no replay"
    // assertions final instead of merely early.
    let contributor_input_id = match &outcome {
        meerkat_runtime::accept::AcceptOutcome::Accepted { input_id, .. } => input_id.clone(),
        other => panic!("an accepted input is the premise of this test, got {other:?}"),
    };
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        handle
            .expect("accepted input should carry a completion handle")
            .wait(),
    )
    .await
    .expect("the caller must be resolved before teardown is observed");

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if !adapter
                .session_has_executor(&sid)
                .await
                .expect("session_has_executor should resolve")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect(
        "the fail-closed handoff must retire the exact executor; holding it is the wedge this \
         change exists to remove",
    );

    // An ordinary host rebuilds by asking for bindings again. There is no mob
    // provisioner in this shape, so this is the whole recovery affordance.
    let rebuilt_calls = Arc::new(AtomicUsize::new(0));
    let rebuilt = Arc::clone(&adapter);
    let mut last_rebind_error = None;
    let rebuilt_bindings = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match rebuilt.prepare_bindings(sid.clone()).await {
                Ok(bindings) => break bindings,
                Err(error) => {
                    last_rebind_error = Some(error.to_string());
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "an ordinary host must be able to rebind the torn-down session; last error: {last_rebind_error:?}"
        )
    });
    rebuilt
        .register_session_with_executor(
            sid.clone(),
            Box::new(CompletedTerminalThenFailingExecutor {
                turn_state: Arc::clone(rebuilt_bindings.turn_state()),
                calls: Arc::clone(&rebuilt_calls),
            }),
        )
        .await
        .expect("a cold host must be able to re-attach an executor");

    // Positive signal, not a sleep. The contributor's own terminal is the fact
    // that closes the replay window: an input in a terminal lifecycle phase
    // cannot be staged again, so no later apply can be pending behind this
    // read. `attempt_count` is the machine's own count of stage attempts, so a
    // replay cannot hide inside the wait either - restaging would have to move
    // the input back through `Staged` and leave the count above 1. Waiting on a
    // clock instead would assert that nothing happened yet, which is not the
    // same claim and is satisfied by a machine that is merely busy.
    let contributor = wait_for_input_state_within(
        &rebuilt,
        &sid,
        &contributor_input_id,
        Duration::from_secs(20),
        "the already-executed contributor must reach a machine-owned terminal; while it is \
         non-terminal it is still stageable and no count read here is final",
        |state| state.seed.phase == meerkat_runtime::InputLifecycleState::Abandoned,
    )
    .await;
    assert_eq!(
        contributor.seed.attempt_count, 1,
        "the contributor was staged more than once; the machine's own attempt count is the \
         witness that the turn whose effects already ran was handed off rather than replayed"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the retired shell must not have retried the turn whose effects already ran"
    );
    assert!(
        rebuilt
            .list_active_inputs(&sid)
            .await
            .expect("the rebuilt session should report its active work")
            .is_empty(),
        "the teardown must not leave the already-executed contributor as active work for the \
         rebuilt session to pick up"
    );
    assert_eq!(
        rebuilt_calls.load(Ordering::SeqCst),
        0,
        "the rebuilt session must not re-execute the turn the torn-down shell already ran"
    );
}

/// Baseline for the cold-rebuild question the sibling test raises. A session
/// unregistered through the ordinary public route, with no runtime-loop failure
/// anywhere near it, behaves the same way under a second `MeerkatMachine` over
/// the same store. Whatever that behaviour is, it is a property of cold
/// re-registration and not of the post-mutation teardown routing.
#[tokio::test]
async fn cold_rebind_after_plain_unregister_is_the_pre_existing_baseline() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            memory_blob_store(),
        )
        .expect("persistent machine"),
    );
    let sid = SessionId::new();
    adapter
        .prepare_bindings(sid.clone())
        .await
        .expect("session runtime bindings should prepare");
    adapter
        .unregister_session(&sid)
        .await
        .expect("ordinary unregister should succeed");

    let cold = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            memory_blob_store(),
        )
        .expect("persistent machine"),
    );
    assert!(
        cold.prepare_bindings(sid.clone()).await.is_ok(),
        "a second host over the same store must be able to bind an unregistered session"
    );
    assert!(
        adapter.prepare_bindings(sid.clone()).await.is_ok(),
        "the same host must be able to rebind a session it unregistered"
    );
}

/// The terminal publication capability a directed input requires. A session
/// with active directed work refuses to abandon it without one, so a directed
/// shape cannot be built without recording what is published.
#[derive(Default)]
struct RecordingTerminalPublisher {
    events: std::sync::Mutex<Vec<meerkat_core::event::AgentEvent>>,
}

impl RecordingTerminalPublisher {
    fn events(&self) -> Vec<meerkat_core::event::AgentEvent> {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait::async_trait]
impl meerkat_core::lifecycle::CoreExecutorPublicationHandle for RecordingTerminalPublisher {
    async fn publish_interaction_terminals(
        &self,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        self.events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(events);
        events
            .iter()
            .enumerate()
            .map(|(index, event)| {
                meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt::try_new(
                    event,
                    index as u64 + 1,
                )
            })
            .collect()
    }
}

/// [`CompletedTerminalThenFailingExecutor`] with the publication capability a
/// directed input needs. Same turn, same failure, same detail.
struct DirectedCompletedTerminalThenFailingExecutor {
    turn_state: Arc<dyn meerkat_core::handles::TurnStateHandle>,
    calls: Arc<AtomicUsize>,
    publisher: Arc<RecordingTerminalPublisher>,
}

#[async_trait::async_trait]
impl meerkat_core::lifecycle::CoreExecutor for DirectedCompletedTerminalThenFailingExecutor {
    fn publication_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPublicationHandle>> {
        Some(Arc::clone(&self.publisher) as Arc<_>)
    }

    async fn publish_interaction_terminals(
        &mut self,
        events: &[meerkat_core::event::AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        meerkat_core::lifecycle::CoreExecutorPublicationHandle::publish_interaction_terminals(
            self.publisher.as_ref(),
            events,
        )
        .await
    }

    async fn apply(
        &mut self,
        run_id: RunId,
        _primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
    ) -> Result<
        meerkat_core::lifecycle::core_executor::CoreApplyOutput,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.turn_state
            .primitive_applied(run_id.clone())
            .expect("the runtime loop signals turn start before apply, so the primitive applies");
        self.turn_state
            .llm_returned_tool_calls(run_id.clone(), 0)
            .expect("a zero-tool-call answer must reach the draining boundary");
        self.turn_state
            .apply_turn_input(
                meerkat_core::turn_execution_authority::TurnExecutionInput::BoundaryComplete {
                    run_id,
                },
            )
            .expect("the completed boundary must reach the machine");
        Err(
            meerkat_core::lifecycle::core_executor::CoreExecutorError::apply_failed_runtime_turn(
                COMPLETED_TERMINAL_FAILURE_DETAIL,
            ),
        )
    }

    async fn cancel_after_boundary(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }
}

/// What a DIRECTED caller observes on the post-completion failure class, held
/// to what the code does rather than to what would be nice.
///
/// The two recipient classes do not observe the same thing, and the difference
/// is not cosmetic. A non-directed waiter is resolved by the failed run itself
/// and receives `AbandonedWithError` carrying
/// `TurnTerminalCauseKind::RuntimeApplyFailure` and the executor's own
/// apply-failure detail (the sibling test above asserts exactly that).
///
/// A directed caller receives neither. `failed_run_contributor_disposition`
/// classifies an ordinary post-turn persistence failure as `Replayed`, so the
/// contributor is requeued rather than terminalized; the failed-run realization
/// therefore computes an empty terminal recipient set and stages no interaction
/// terminal outbox for the run at all. What the directed caller eventually sees
/// is produced by the teardown that follows, not by the run: the unregister
/// path stages a runless runtime-termination batch, so the interaction terminal
/// is `InteractionFailed { reason: Abandoned { detail: "runtime session
/// unregistered" } }` and the completion waiter resolves `RuntimeTerminated`
/// with `TurnTerminalCauseKind::FatalFailure`.
///
/// The negative assertions are the point. A directed caller keying off the
/// typed cause cannot distinguish this from any other teardown, and the
/// operator-facing detail that names the actual failure never reaches it. That
/// gap is real and is recorded here rather than described as delivered.
#[tokio::test]
async fn directed_caller_on_post_completion_failure_observes_teardown_not_the_run_terminal() {
    let store = Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let publisher = Arc::new(RecordingTerminalPublisher::default());
    let adapter = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            memory_blob_store(),
        )
        .expect("persistent machine"),
    );
    let sid = SessionId::new();
    let bindings = adapter
        .prepare_bindings(sid.clone())
        .await
        .expect("session runtime bindings should prepare");
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(DirectedCompletedTerminalThenFailingExecutor {
                turn_state: Arc::clone(bindings.turn_state()),
                calls: Arc::clone(&calls),
                publisher: Arc::clone(&publisher),
            }),
        )
        .await
        .expect("runtime executor registration should succeed");

    let interaction_uuid = meerkat_core::time_compat::new_uuid_v7();
    let input = meerkat_runtime::mob_adapter::create_tracked_flow_step_input(
        "directed-step",
        meerkat_core::types::ContentInput::Text("directed user instruction".to_string()),
        "directed-flow",
        None,
        &interaction_uuid.to_string(),
    )
    .expect("a tracked flow step is the ordinary directed shape");
    let input_id = input.id().clone();
    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, input)
        .await
        .expect("input should be accepted");
    assert!(outcome.is_accepted());

    // Generous on purpose: a longer bound can only delay a pass, and the only
    // way to exceed it is for the directed caller never to be resolved, which
    // would itself be the wedge.
    let resolved = tokio::time::timeout(
        Duration::from_secs(20),
        handle
            .expect("accepted directed input should carry a completion handle")
            .wait(),
    )
    .await
    .expect("a directed caller must be resolved by the teardown; hanging here is a wedge")
    .expect("completion waiter should resolve");

    match resolved {
        meerkat_runtime::completion::CompletionOutcome::RuntimeTerminated { reason, error } => {
            assert_eq!(
                reason, "runtime session unregistered",
                "the directed caller is resolved by the teardown, not by the failed run"
            );
            assert_eq!(
                error.kind,
                meerkat_core::TurnTerminalCauseKind::FatalFailure,
                "the directed caller does not receive the run's RuntimeApplyFailure cause"
            );
            assert!(
                !reason.contains(COMPLETED_TERMINAL_FAILURE_DETAIL),
                "the executor's own failure detail does not travel to the directed caller"
            );
        }
        other => panic!(
            "directed callers observe runtime termination on this class, not a run terminal; got \
             {other:?}"
        ),
    }

    let events = publisher.events();
    assert_eq!(
        events.len(),
        1,
        "exactly one interaction terminal reaches the directed caller, and it comes from the \
         teardown; got {events:?}"
    );
    match &events[0] {
        meerkat_core::event::AgentEvent::InteractionFailed {
            reason: meerkat_core::event::InteractionFailureReason::Abandoned { detail },
            ..
        } => {
            assert_eq!(
                detail, "runtime session unregistered",
                "the abandonment names the teardown, not the run-boundary persistence failure"
            );
            assert!(
                !detail.contains(COMPLETED_TERMINAL_FAILURE_DETAIL),
                "no interaction terminal outbox is staged for the failed run, so its detail \
                 cannot be what the directed caller reads"
            );
        }
        other => panic!("unexpected directed interaction terminal: {other:?}"),
    }

    let stored = adapter
        .input_state(&sid, &input_id)
        .await
        .expect("the directed input state should load")
        .expect("the directed input should still be recorded");
    assert_eq!(
        stored.seed.attempt_count, 1,
        "the directed contributor must not have been staged a second time either"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "a turn whose effects already ran must not be executed a second time"
    );
}

/// Count the runless-input-terminal hints `machine` tells its host.
fn count_runless_input_terminal_hints(machine: &MeerkatMachine) -> Arc<AtomicUsize> {
    let told = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&told);
    machine.set_runless_input_terminal_hint(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }));
    told
}

/// Response-progress peer input: a second one with the same supersession key
/// coalesces the first while it is still queued.
fn response_progress(label: &str) -> Input {
    Input::Peer(meerkat_runtime::input::PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: Utc::now(),
            source: InputOrigin::Peer {
                peer_id: "peer-1".into(),
                display_identity: None,
                runtime_id: None,
            },
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: None,
            supersession_key: Some(meerkat_runtime::identifiers::SupersessionKey::new(
                "same-window",
            )),
            correlation_id: None,
            requester: None,
        },
        convention: Some(meerkat_runtime::input::PeerConvention::ResponseProgress {
            request_id: format!("request-{label}"),
            phase: meerkat_runtime::input::ResponseProgressPhase::InProgress,
        }),
        content: format!("progress {label}").into(),
        payload: None,
        handling_mode: None,
        in_reply_to: None,
    })
}

/// An exact cancellation that abandons a queued input tells the host once,
/// and the abandoned terminal is readable; cancelling an absent input and an
/// admission that displaces nothing tell nothing.
#[tokio::test]
async fn an_exact_cancellation_of_a_queued_input_tells_the_host_once() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let told = count_runless_input_terminal_hints(&adapter);

    // No executor serves the session, so the input stays queued.
    let input = make_prompt("queued until cancelled");
    let input_id = input.id().clone();
    assert!(
        adapter
            .accept_input(&sid, input)
            .await
            .unwrap()
            .is_accepted()
    );
    assert_eq!(
        told.load(Ordering::SeqCst),
        0,
        "an admission that displaces nothing tells nothing"
    );

    assert!(
        !adapter
            .cancel_input_if_present(&sid, &InputId::new(), "nothing to cancel")
            .await
            .expect("cancelling an absent input"),
        "an absent input is not observed"
    );
    assert_eq!(
        told.load(Ordering::SeqCst),
        0,
        "an absent input tells nothing"
    );

    assert!(
        adapter
            .cancel_input_if_present(&sid, &input_id, "operator cancelled")
            .await
            .expect("cancelling the queued input"),
        "the queued input is observed"
    );
    assert_eq!(
        told.load(Ordering::SeqCst),
        1,
        "the abandoned input tells the host once"
    );
    let stored = adapter
        .input_state(&sid, &input_id)
        .await
        .expect("read the cancelled input")
        .expect("the cancelled input is recorded");
    assert!(
        matches!(
            stored.seed.terminal_outcome,
            Some(InputTerminalOutcome::Abandoned { .. })
        ),
        "the abandoned terminal is readable: {:?}",
        stored.seed.terminal_outcome
    );
}

/// A queued cancel point that abandons queued inputs tells the host once,
/// after those abandonments committed, and every abandoned terminal is
/// readable; a cancel point that finds nothing queued tells nothing.
#[tokio::test]
async fn a_queued_cancel_point_tells_the_host_once() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let told = count_runless_input_terminal_hints(&adapter);

    // No executor serves the session, so admitted inputs stay queued.
    let mut queued = Vec::new();
    for text in ["queued first", "queued second"] {
        let input = make_prompt(text);
        queued.push(input.id().clone());
        assert!(
            adapter
                .accept_input(&sid, input)
                .await
                .unwrap()
                .is_accepted()
        );
    }
    assert_eq!(told.load(Ordering::SeqCst), 0, "admission tells nothing");

    let cancel_point = adapter
        .abandon_queued_inputs_at_cancel_point(&sid, "operator cancelled the queue")
        .await
        .expect("cancel point")
        .expect("registered session");
    assert_eq!(cancel_point.queued_inputs, queued);
    assert_eq!(
        told.load(Ordering::SeqCst),
        1,
        "the committed abandonments tell the host once"
    );
    for input_id in &queued {
        let stored = adapter
            .input_state(&sid, input_id)
            .await
            .expect("read the abandoned input")
            .expect("the abandoned input is recorded");
        assert_eq!(
            stored.seed.terminal_outcome,
            Some(InputTerminalOutcome::Abandoned {
                reason: InputAbandonReason::Cancelled,
            }),
            "the abandoned terminal is readable"
        );
    }

    let nothing = adapter
        .abandon_queued_inputs_at_cancel_point(&sid, "nothing left to cancel")
        .await
        .expect("cancel point")
        .expect("registered session");
    assert!(nothing.queued_inputs.is_empty());
    assert_eq!(
        told.load(Ordering::SeqCst),
        1,
        "a cancel point that abandons nothing tells nothing"
    );
}

/// An admission that coalesces a queued input tells the host once, and the
/// coalesced terminal is readable.
#[tokio::test]
async fn a_coalescing_admission_tells_the_host_once() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let told = count_runless_input_terminal_hints(&adapter);

    let first = response_progress("first");
    let first_id = first.id().clone();
    assert!(
        adapter
            .accept_input(&sid, first)
            .await
            .unwrap()
            .is_accepted()
    );
    assert_eq!(
        told.load(Ordering::SeqCst),
        0,
        "the first admission displaces nothing"
    );

    let second = response_progress("second");
    let second_id = second.id().clone();
    assert!(
        adapter
            .accept_input(&sid, second)
            .await
            .unwrap()
            .is_accepted()
    );
    // The coalesced terminal is told by the admission's boundary work, once
    // that work has released the session's mutation gate.
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while told.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("coalescing the queued input tells the host");
    assert_eq!(
        told.load(Ordering::SeqCst),
        1,
        "coalescing the queued input tells the host once"
    );
    let stored = adapter
        .input_state(&sid, &first_id)
        .await
        .expect("read the coalesced input")
        .expect("the coalesced input is recorded");
    assert_eq!(
        stored.seed.terminal_outcome,
        Some(InputTerminalOutcome::Coalesced {
            aggregate_id: second_id
        }),
        "the coalesced terminal is readable"
    );
}

/// An attention continuation as its constructor builds it, for the
/// projection `key` names and the binding `binding` names.
fn built_attention_continuation(key: &str, binding: &str) -> Input {
    use meerkat_core::lifecycle::run_primitive::{
        ConversationAppend, ConversationAppendRole, CoreRenderable,
    };

    Input::Continuation(meerkat_runtime::ContinuationInput::workgraph_attention(
        meerkat_runtime::identifiers::IdempotencyKey::new(key),
        meerkat_runtime::identifiers::SupersessionKey::new(binding),
        meerkat_core::service::TurnToolOverlay {
            dispatch_context: [(
                "workgraph.attention_projection".to_string(),
                serde_json::json!({ "projection": key }),
            )]
            .into_iter()
            .collect(),
            ..meerkat_core::service::TurnToolOverlay::default()
        },
        ConversationAppend {
            runtime_source: None,
            role: ConversationAppendRole::SystemNotice,
            content: CoreRenderable::Text {
                text: format!("attention turn for {key}"),
            },
            identity: None,
        },
    ))
}

/// The same attention continuation handed over twice is one input: the
/// second admission under the projection's key is answered as a duplicate
/// of the first, which stays queued.
#[tokio::test]
async fn an_attention_continuation_handed_over_twice_is_one_input() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    // No executor serves the session, so the input stays queued.
    let first = built_attention_continuation("projection-1", "binding-1");
    let first_id = first.id().clone();
    assert!(
        adapter
            .accept_input(&sid, first)
            .await
            .expect("the first hand-over is admitted")
            .is_accepted()
    );

    let again = built_attention_continuation("projection-1", "binding-1");
    let outcome = adapter
        .accept_input(&sid, again)
        .await
        .expect("the second hand-over is answered");
    assert!(
        outcome.is_deduplicated(),
        "the second hand-over of one projection is a duplicate: {outcome:?}"
    );
    assert_eq!(
        adapter
            .list_active_inputs(&sid)
            .await
            .expect("list the active inputs"),
        vec![first_id],
        "one input waits"
    );
}

/// Two attention continuations of one binding, for two projections of it,
/// carry the binding's key: the later one supersedes the earlier one that
/// still waits, so one continuation waits, for the newest projection.
#[tokio::test]
async fn a_later_attention_continuation_supersedes_an_earlier_one_that_waits() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let earlier = built_attention_continuation("projection-1", "binding-1");
    let later = built_attention_continuation("projection-2", "binding-1");
    assert_eq!(
        earlier.header().supersession_key,
        Some(meerkat_runtime::identifiers::SupersessionKey::new(
            "binding-1"
        )),
        "a continuation carries its binding's key"
    );
    assert_eq!(
        earlier.header().supersession_key,
        later.header().supersession_key,
        "both are continuations of one binding"
    );
    let earlier_id = earlier.id().clone();
    let later_id = later.id().clone();

    // No executor serves the session, so an admitted input stays queued.
    for input in [earlier, later] {
        assert!(
            adapter
                .accept_input(&sid, input)
                .await
                .expect("the hand-over is answered")
                .is_accepted()
        );
    }
    let earlier_state = adapter
        .input_state(&sid, &earlier_id)
        .await
        .expect("read the earlier continuation")
        .expect("the earlier continuation is recorded");
    assert_eq!(
        earlier_state.seed.terminal_outcome,
        Some(InputTerminalOutcome::Superseded {
            superseded_by: later_id.clone()
        }),
        "the later continuation supersedes the earlier one that waits"
    );
    assert_eq!(
        adapter
            .list_active_inputs(&sid)
            .await
            .expect("list the active inputs"),
        vec![later_id],
        "one continuation waits, for the newest projection"
    );
}

/// Superseding a waiting attention continuation tells the host once, as a
/// coalescing admission does.
#[tokio::test]
async fn superseding_a_waiting_attention_continuation_tells_the_host_once() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let told = count_runless_input_terminal_hints(&adapter);

    assert!(
        adapter
            .accept_input(
                &sid,
                built_attention_continuation("projection-1", "binding-1")
            )
            .await
            .expect("the first hand-over is answered")
            .is_accepted()
    );
    assert_eq!(
        told.load(Ordering::SeqCst),
        0,
        "the first admission displaces nothing"
    );
    assert!(
        adapter
            .accept_input(
                &sid,
                built_attention_continuation("projection-2", "binding-1")
            )
            .await
            .expect("the second hand-over is answered")
            .is_accepted()
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while told.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("superseding the waiting continuation tells the host");
    assert_eq!(
        told.load(Ordering::SeqCst),
        1,
        "superseding the waiting continuation tells the host once"
    );

    // A third continuation of the binding supersedes the second. Its
    // admission's boundary work follows the second's, so a second telling
    // of the first supersession would be counted by now: two supersessions
    // are two tellings.
    assert!(
        adapter
            .accept_input(
                &sid,
                built_attention_continuation("projection-3", "binding-1")
            )
            .await
            .expect("the third hand-over is answered")
            .is_accepted()
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while told.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("superseding the second continuation tells the host");
    assert_eq!(
        told.load(Ordering::SeqCst),
        2,
        "each supersession tells the host once"
    );
}

/// Attention continuations of two bindings do not supersede each other:
/// both wait.
#[tokio::test]
async fn attention_continuations_of_two_bindings_both_wait() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let one = built_attention_continuation("projection-1", "binding-1");
    let other = built_attention_continuation("projection-2", "binding-2");
    let one_id = one.id().clone();
    let other_id = other.id().clone();
    for input in [one, other] {
        assert!(
            adapter
                .accept_input(&sid, input)
                .await
                .expect("the hand-over is answered")
                .is_accepted()
        );
    }
    let active = adapter
        .list_active_inputs(&sid)
        .await
        .expect("list the active inputs");
    assert!(
        active.len() == 2 && active.contains(&one_id) && active.contains(&other_id),
        "both continuations wait: {active:?}"
    );
    for id in [&one_id, &other_id] {
        let state = adapter
            .input_state(&sid, id)
            .await
            .expect("read the continuation")
            .expect("the continuation is recorded");
        assert_eq!(
            state.seed.terminal_outcome, None,
            "a continuation of another binding supersedes nothing"
        );
    }
}

/// The waiter of an attention continuation that a later one supersedes is
/// answered: it is not left waiting for a turn that never comes.
#[tokio::test]
async fn the_waiter_of_a_superseded_attention_continuation_is_answered() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    let earlier = built_attention_continuation("projection-1", "binding-1");
    let earlier_id = earlier.id().clone();
    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, earlier)
        .await
        .expect("the first hand-over is answered");
    assert!(outcome.is_accepted());
    let handle = handle.expect("an accepted continuation carries its completion");

    let later = built_attention_continuation("projection-2", "binding-1");
    let later_id = later.id().clone();
    assert!(
        adapter
            .accept_input(&sid, later)
            .await
            .expect("the second hand-over is answered")
            .is_accepted()
    );

    let answered = tokio::time::timeout(Duration::from_secs(5), handle.wait())
        .await
        .expect("the superseded continuation's waiter is answered");
    assert!(
        matches!(
            &answered,
            Err(meerkat_runtime::completion::CompletionWaitError::Superseded { superseded_by })
                if superseded_by == &later_id
        ),
        "the waiter is answered that the later continuation superseded its input: {answered:?}"
    );
    let state = adapter
        .input_state(&sid, &earlier_id)
        .await
        .expect("read the earlier continuation")
        .expect("the earlier continuation is recorded");
    assert_eq!(
        state.seed.terminal_outcome,
        Some(InputTerminalOutcome::Superseded {
            superseded_by: later_id
        }),
        "the earlier continuation ended superseded"
    );
}

/// An executor that records, for every turn it is asked for, the inputs the
/// turn carries and whether the turn carries an attention projection, and
/// holds its first turn until it is told to end it.
struct RecordsTurnsAndHoldsTheFirst {
    turns: Arc<std::sync::Mutex<Vec<RecordedTurn>>>,
    first_turn_started: Arc<tokio::sync::Notify>,
    first_turn_may_end: Arc<tokio::sync::Notify>,
}

/// One turn the executor was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedTurn {
    inputs: Vec<InputId>,
    /// The projection named in the turn's tool overlay, when it carries one.
    projection: Option<String>,
}

#[async_trait::async_trait]
impl meerkat_core::lifecycle::CoreExecutor for RecordsTurnsAndHoldsTheFirst {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: meerkat_core::lifecycle::run_primitive::RunPrimitive,
    ) -> Result<
        meerkat_core::lifecycle::core_executor::CoreApplyOutput,
        meerkat_core::lifecycle::core_executor::CoreExecutorError,
    > {
        let contributing = primitive.contributing_input_ids().to_vec();
        let projection = primitive
            .turn_metadata()
            .and_then(|metadata| metadata.turn_tool_overlay.as_ref())
            .and_then(|overlay| {
                overlay
                    .dispatch_context
                    .get("workgraph.attention_projection")
            })
            .and_then(|value| value.get("projection"))
            .and_then(|value| value.as_str())
            .map(str::to_string);
        let first = {
            let mut turns = self.turns.lock().unwrap();
            turns.push(RecordedTurn {
                inputs: contributing.clone(),
                projection,
            });
            turns.len() == 1
        };
        if first {
            self.first_turn_started.notify_one();
            self.first_turn_may_end.notified().await;
        }
        Ok(
            meerkat_core::lifecycle::core_executor::CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary: meerkat_core::lifecycle::run_primitive::RunApplyBoundary::RunStart,
                    contributing_input_ids: contributing,
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ),
        )
    }

    async fn cancel_after_boundary(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(
        &mut self,
        _reason: String,
    ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
        Ok(())
    }
}

/// A session whose executor holds its first turn: the turns it is asked
/// for, and the two signals of the first turn.
struct HeldFirstTurnSession {
    adapter: Arc<MeerkatMachine>,
    sid: SessionId,
    turns: Arc<std::sync::Mutex<Vec<RecordedTurn>>>,
    first_turn_started: Arc<tokio::sync::Notify>,
    first_turn_may_end: Arc<tokio::sync::Notify>,
}

impl HeldFirstTurnSession {
    async fn new() -> Self {
        let turns = Arc::new(std::sync::Mutex::new(Vec::new()));
        let first_turn_started = Arc::new(tokio::sync::Notify::new());
        let first_turn_may_end = Arc::new(tokio::sync::Notify::new());
        let adapter = Arc::new(MeerkatMachine::ephemeral());
        let sid = SessionId::new();
        adapter
            .register_session_with_executor(
                sid.clone(),
                Box::new(RecordsTurnsAndHoldsTheFirst {
                    turns: Arc::clone(&turns),
                    first_turn_started: Arc::clone(&first_turn_started),
                    first_turn_may_end: Arc::clone(&first_turn_may_end),
                }),
            )
            .await
            .expect("runtime executor registration should succeed");
        Self {
            adapter,
            sid,
            turns,
            first_turn_started,
            first_turn_may_end,
        }
    }

    /// Accept `first` and wait until its turn is held open.
    async fn hold_a_turn_for(&self, first: Input) {
        assert!(
            self.adapter
                .accept_input(&self.sid, first)
                .await
                .expect("the held turn's input is answered")
                .is_accepted()
        );
        tokio::time::timeout(Duration::from_secs(10), self.first_turn_started.notified())
            .await
            .expect("the first turn starts");
    }

    /// Accept `input` while the first turn is held.
    async fn accept_while_held(&self, input: Input) {
        assert!(
            self.adapter
                .accept_input(&self.sid, input)
                .await
                .expect("an input that waits is answered")
                .is_accepted()
        );
    }

    /// Let the held turn end and wait until every one of `ids` is terminal.
    /// Answers the terminals, in the order of `ids`, and the turns asked for.
    ///
    /// One more prompt, accepted after every listed input ended, takes the
    /// last turn alone: a turn that a listed input started late is recorded
    /// before it, so the turns answered are all the turns of the row.
    async fn release_and_settle(
        &self,
        ids: &[InputId],
    ) -> (Vec<Option<InputTerminalOutcome>>, Vec<RecordedTurn>) {
        self.first_turn_may_end.notify_one();
        let mut terminals = Vec::new();
        for id in ids {
            let state = wait_for_input_state_within(
                &self.adapter,
                &self.sid,
                id,
                Duration::from_secs(10),
                "the input reaches a terminal",
                |state| state.seed.terminal_outcome.is_some(),
            )
            .await;
            terminals.push(state.seed.terminal_outcome);
        }
        let settling = make_prompt("the turn that settles the row");
        let settling_id = settling.id().clone();
        assert!(
            self.adapter
                .accept_input(&self.sid, settling)
                .await
                .expect("the settling prompt is answered")
                .is_accepted()
        );
        wait_for_input_state_within(
            &self.adapter,
            &self.sid,
            &settling_id,
            Duration::from_secs(10),
            "the settling prompt reaches a terminal",
            |state| state.seed.terminal_outcome.is_some(),
        )
        .await;
        let mut turns = self.turns.lock().unwrap().clone();
        assert_eq!(
            turns.pop(),
            Some(RecordedTurn {
                inputs: vec![settling_id],
                projection: None,
            }),
            "the settling prompt takes the last turn alone: {turns:#?}"
        );
        (terminals, turns)
    }
}

/// A plain peer message of the queue lane: an input that is no prompt and
/// carries no turn settings of its own.
fn waiting_peer_message(label: &str) -> Input {
    Input::Peer(meerkat_runtime::input::PeerInput {
        directed_interaction_id: None,
        objective_id: None,
        system_prompts: Vec::new(),
        injected_context: Vec::new(),
        sender_taint: None,
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: Utc::now(),
            source: InputOrigin::Peer {
                peer_id: "peer-1".into(),
                display_identity: None,
                runtime_id: None,
            },
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        convention: Some(meerkat_runtime::input::PeerConvention::Message),
        content: format!("a message from a peer: {label}").into(),
        payload: None,
        handling_mode: None,
        in_reply_to: None,
    })
}

/// Two attention continuations of one binding wait behind a running turn:
/// the earlier one is superseded and the later one takes exactly one turn,
/// under its own projection.
#[tokio::test]
async fn two_attention_continuations_behind_a_running_turn_give_one_turn_for_the_newer() {
    let session = HeldFirstTurnSession::new().await;
    session
        .hold_a_turn_for(make_prompt(
            "the turn that runs while the continuations arrive",
        ))
        .await;

    let earlier = built_attention_continuation("projection-1", "binding-1");
    let later = built_attention_continuation("projection-2", "binding-1");
    let earlier_id = earlier.id().clone();
    let later_id = later.id().clone();
    session.accept_while_held(earlier).await;
    session.accept_while_held(later).await;

    let (terminals, turns) = session
        .release_and_settle(&[earlier_id, later_id.clone()])
        .await;
    assert_eq!(
        terminals,
        vec![
            Some(InputTerminalOutcome::Superseded {
                superseded_by: later_id.clone()
            }),
            Some(InputTerminalOutcome::Consumed),
        ],
        "the earlier continuation is superseded and the later one runs: {turns:#?}"
    );
    assert_eq!(
        turns[1..],
        [RecordedTurn {
            inputs: vec![later_id],
            projection: Some("projection-2".to_string()),
        }],
        "one turn follows the held one, the later continuation's, under its projection"
    );
}

/// An attention continuation whose predecessor of the same binding is
/// already running is not a replacement for it: the running one ends, and
/// the later one takes the next turn.
///
/// The executor here accepts every turn, so this row does not show what an
/// executor answers a projection that is no longer current when its turn
/// is applied.
#[tokio::test]
async fn an_attention_continuation_behind_a_running_one_of_its_binding_takes_the_next_turn() {
    let session = HeldFirstTurnSession::new().await;
    let running = built_attention_continuation("projection-1", "binding-1");
    let running_id = running.id().clone();
    session.hold_a_turn_for(running).await;

    let later = built_attention_continuation("projection-2", "binding-1");
    let later_id = later.id().clone();
    session.accept_while_held(later).await;

    let (terminals, turns) = session
        .release_and_settle(&[running_id.clone(), later_id.clone()])
        .await;
    assert_eq!(
        terminals,
        vec![
            Some(InputTerminalOutcome::Consumed),
            Some(InputTerminalOutcome::Consumed)
        ],
        "the running continuation is not superseded and both run: {turns:#?}"
    );
    assert_eq!(
        turns,
        vec![
            RecordedTurn {
                inputs: vec![running_id],
                projection: Some("projection-1".to_string()),
            },
            RecordedTurn {
                inputs: vec![later_id],
                projection: Some("projection-2".to_string()),
            },
        ],
        "two turns, each continuation's own"
    );
}

/// Inputs that carry no attention projection are taken up as before: two
/// peer messages that wait behind a running turn share one turn.
#[tokio::test]
async fn two_peer_messages_that_wait_behind_a_running_turn_share_one_turn() {
    let session = HeldFirstTurnSession::new().await;
    session
        .hold_a_turn_for(make_prompt("the turn that runs while the messages arrive"))
        .await;

    let one = waiting_peer_message("one");
    let other = waiting_peer_message("other");
    let one_id = one.id().clone();
    let other_id = other.id().clone();
    session.accept_while_held(one).await;
    session.accept_while_held(other).await;

    let (terminals, turns) = session
        .release_and_settle(&[one_id.clone(), other_id.clone()])
        .await;
    assert_eq!(
        terminals,
        vec![
            Some(InputTerminalOutcome::Consumed),
            Some(InputTerminalOutcome::Consumed)
        ],
        "both messages run: {turns:#?}"
    );
    assert_eq!(
        turns[1..],
        [RecordedTurn {
            inputs: vec![one_id, other_id],
            projection: None,
        }],
        "one turn follows the held one and carries both messages"
    );
}

/// The inputs a session accepted and never ran, taken up after a restart:
/// a store-backed session accepts `inputs` with no executor to run them,
/// the machine is dropped, and a new machine on the same store registers
/// the session with an executor that records its turns and holds none.
/// Answers the terminals, in the order of `inputs`, and the turns.
async fn turns_taken_after_a_restart(
    inputs: Vec<Input>,
) -> (Vec<Option<InputTerminalOutcome>>, Vec<RecordedTurn>) {
    let store: Arc<dyn RuntimeStore> =
        Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let (sid, ids, _) = a_session_that_accepted(Arc::clone(&store), inputs).await;
    restarted_on(store, sid)
        .await
        .release_and_settle(&ids)
        .await
}

/// A session on `store`, with no executor, that accepted `inputs` in order
/// and was dropped with its machine. Answers the session, the inputs' ids
/// and, in their order, the terminal the STORE holds for each input once the
/// machine is gone: what the first machine left behind before any restart.
async fn a_session_that_accepted(
    store: Arc<dyn RuntimeStore>,
    inputs: Vec<Input>,
) -> (SessionId, Vec<InputId>, Vec<Option<InputTerminalOutcome>>) {
    let sid = SessionId::new();
    let before = Arc::new(
        MeerkatMachine::persistent(Arc::clone(&store), memory_blob_store())
            .expect("persistent machine"),
    );
    before
        .register_session(sid.clone())
        .await
        .expect("register session");
    let ids: Vec<InputId> = inputs.iter().map(|input| input.id().clone()).collect();
    for input in inputs {
        assert!(
            before
                .accept_input(&sid, input)
                .await
                .expect("an input that waits is answered")
                .is_accepted()
        );
    }
    drop(before);
    let left = stored_terminals(&store, &sid, &ids).await;
    (sid, ids, left)
}

/// The terminal `store` itself holds for each of `ids`, in their order: read
/// from the session's stored rows, through no machine.
async fn stored_terminals(
    store: &Arc<dyn RuntimeStore>,
    sid: &SessionId,
    ids: &[InputId],
) -> Vec<Option<InputTerminalOutcome>> {
    let runtime_id = LogicalRuntimeId::for_session(sid);
    let mut terminals = Vec::new();
    for id in ids {
        terminals.push(
            store
                .load_input_state(&runtime_id, id)
                .await
                .expect("read the stored row")
                .expect("the accepted input has a stored row")
                .seed
                .terminal_outcome,
        );
    }
    terminals
}

/// A new machine on `store` that registers `sid` with an executor that
/// records its turns and holds none: the restart of a session.
async fn restarted_on(store: Arc<dyn RuntimeStore>, sid: SessionId) -> HeldFirstTurnSession {
    let turns = Arc::new(std::sync::Mutex::new(Vec::new()));
    let first_turn_started = Arc::new(tokio::sync::Notify::new());
    let first_turn_may_end = Arc::new(tokio::sync::Notify::new());
    // Nothing holds the first turn after the restart.
    first_turn_may_end.notify_one();
    let adapter = Arc::new(
        MeerkatMachine::persistent(store, memory_blob_store()).expect("persistent machine"),
    );
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(RecordsTurnsAndHoldsTheFirst {
                turns: Arc::clone(&turns),
                first_turn_started: Arc::clone(&first_turn_started),
                first_turn_may_end: Arc::clone(&first_turn_may_end),
            }),
        )
        .await
        .expect("the restart recovers the inputs that waited");
    HeldFirstTurnSession {
        adapter,
        sid,
        turns,
        first_turn_started,
        first_turn_may_end,
    }
}

/// The exact-prompt admission takes prompts only: an attention continuation
/// offered to it is refused and nothing is admitted, while the same
/// continuation offered to the same session's attachment under the key-only
/// replay contract is taken. A door that admits through the exact-prompt
/// contract therefore hands no continuation to a session, so no turn it
/// hands out can end superseded.
#[tokio::test]
async fn the_exact_prompt_admission_refuses_an_attention_continuation() {
    use meerkat_runtime::accept::InputReplayPolicy;

    let session = HeldFirstTurnSession::new().await;
    let witness = session
        .adapter
        .current_executor_attachment_witness(&session.sid)
        .await
        .expect("the session's committed attachment");
    let continuation = built_attention_continuation("projection-1", "binding-1");
    let continuation_id = continuation.id().clone();

    let refused = session
        .adapter
        .accept_input_with_completion_for_attachment_and_replay_policy(
            &witness,
            continuation.clone(),
            InputReplayPolicy::ExactPrompt,
        )
        .await;
    assert!(
        matches!(
            &refused,
            Err(RuntimeDriverError::ValidationFailed { reason })
                if reason.contains("requires a prompt")
        ),
        "the exact-prompt admission refuses an input that is no prompt: {:?}",
        refused.as_ref().map(|(outcome, _)| outcome)
    );
    assert!(
        session
            .adapter
            .input_state(&session.sid, &continuation_id)
            .await
            .expect("read the refused continuation")
            .is_none(),
        "the refused continuation is not admitted"
    );

    // The witness reading: the same input reaches this admission and is
    // taken when the contract does not ask for a prompt.
    let (taken, _) = session
        .adapter
        .accept_input_with_completion_for_attachment_and_replay_policy(
            &witness,
            continuation,
            InputReplayPolicy::KeyOnly,
        )
        .await
        .expect("the key-only admission answers the continuation");
    assert!(
        taken.is_accepted(),
        "the same continuation is taken under the key-only contract"
    );
    // Nothing holds the turn the taken continuation starts.
    session.first_turn_may_end.notify_one();
}

/// The queue mode a stored input's policy carries.
async fn stored_queue_mode(
    session: &HeldFirstTurnSession,
    input_id: &InputId,
) -> Option<meerkat_runtime::QueueMode> {
    session
        .adapter
        .input_state(&session.sid, input_id)
        .await
        .expect("read the stored input")
        .expect("the input is recorded")
        .state
        .policy
        .map(|policy| policy.decision.queue_mode)
}

/// What a restart finds after a later attention continuation superseded an
/// earlier one of its binding that waited: the earlier one stays ended
/// superseded by the later one and takes no turn, the later one takes one
/// turn under its own projection, and both stored policies read the queue
/// mode they were admitted with.
async fn assert_a_restart_keeps_the_supersession(
    session: HeldFirstTurnSession,
    earlier_id: InputId,
    later_id: InputId,
) {
    let (terminals, turns) = session
        .release_and_settle(&[earlier_id.clone(), later_id.clone()])
        .await;
    assert_eq!(
        terminals,
        vec![
            Some(InputTerminalOutcome::Superseded {
                superseded_by: later_id.clone()
            }),
            Some(InputTerminalOutcome::Consumed)
        ],
        "the earlier continuation stays superseded and the later one runs: {turns:#?}"
    );
    assert_eq!(
        turns,
        vec![RecordedTurn {
            inputs: vec![later_id.clone()],
            projection: Some("projection-2".to_string()),
        }],
        "one turn after the restart: the later continuation's, under its projection"
    );
    for input_id in [&earlier_id, &later_id] {
        assert_eq!(
            stored_queue_mode(&session, input_id).await,
            Some(meerkat_runtime::QueueMode::Supersede),
            "the stored policy reads the queue mode the continuation was admitted with"
        );
    }
}

/// What the first machine left in the store for two attention continuations
/// of one binding, read from the stored rows once that machine is gone: the
/// earlier one already ended superseded by the later one, and the later one
/// still waits. A restart row that then finds the earlier one superseded
/// shows that it STAYED so.
fn assert_the_first_machine_left_the_earlier_superseded(
    left: &[Option<InputTerminalOutcome>],
    later_id: &InputId,
) {
    assert_eq!(
        left,
        [
            Some(InputTerminalOutcome::Superseded {
                superseded_by: later_id.clone()
            }),
            None
        ],
        "before the restart the earlier continuation is superseded and the later one waits"
    );
}

/// A session restarted after a later attention continuation superseded an
/// earlier one that waited runs the later one alone; the superseded one
/// stays ended and takes no turn.
#[tokio::test]
async fn a_superseded_attention_continuation_stays_ended_after_a_restart() {
    let earlier = built_attention_continuation("projection-1", "binding-1");
    let later = built_attention_continuation("projection-2", "binding-1");
    let earlier_id = earlier.id().clone();
    let later_id = later.id().clone();

    let store: Arc<dyn RuntimeStore> =
        Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let (sid, _, left) = a_session_that_accepted(Arc::clone(&store), vec![earlier, later]).await;
    assert_the_first_machine_left_the_earlier_superseded(&left, &later_id);
    assert_a_restart_keeps_the_supersession(restarted_on(store, sid).await, earlier_id, later_id)
        .await;
}

/// The same over a store file that is closed and opened again: the second
/// machine reads the superseded row and the waiting row from the file.
#[cfg(feature = "sqlite-store")]
#[tokio::test]
async fn a_superseded_attention_continuation_stays_ended_after_a_store_file_is_reopened() {
    let dir = tempfile::tempdir().expect("a directory for the store file");
    let path = dir.path().join("runtime.sqlite3");
    let earlier = built_attention_continuation("projection-1", "binding-1");
    let later = built_attention_continuation("projection-2", "binding-1");
    let earlier_id = earlier.id().clone();
    let later_id = later.id().clone();

    let sid = {
        let store: Arc<dyn RuntimeStore> = Arc::new(
            meerkat_runtime::store::SqliteRuntimeStore::new(path.clone())
                .expect("the store file is created"),
        );
        let (sid, _, left) = a_session_that_accepted(store, vec![earlier, later]).await;
        assert_the_first_machine_left_the_earlier_superseded(&left, &later_id);
        sid
    };
    let reopened: Arc<dyn RuntimeStore> = Arc::new(
        meerkat_runtime::store::SqliteRuntimeStore::new(path).expect("the store file is reopened"),
    );
    // The file itself, read through the second store before any machine
    // registers the session.
    assert_the_first_machine_left_the_earlier_superseded(
        &stored_terminals(&reopened, &sid, &[earlier_id.clone(), later_id.clone()]).await,
        &later_id,
    );
    assert_a_restart_keeps_the_supersession(
        restarted_on(reopened, sid).await,
        earlier_id,
        later_id,
    )
    .await;
}

/// A restart after the waiter of the superseded continuation was answered
/// changes nothing for the session: the later continuation runs alone and
/// the earlier one stays ended as its waiter was told.
#[tokio::test]
async fn a_restart_after_the_superseded_waiter_was_answered_runs_the_later_continuation() {
    let store: Arc<dyn RuntimeStore> =
        Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let sid = SessionId::new();
    let earlier = built_attention_continuation("projection-1", "binding-1");
    let later = built_attention_continuation("projection-2", "binding-1");
    let earlier_id = earlier.id().clone();
    let later_id = later.id().clone();
    {
        let before = Arc::new(
            MeerkatMachine::persistent(Arc::clone(&store), memory_blob_store())
                .expect("persistent machine"),
        );
        before
            .register_session(sid.clone())
            .await
            .expect("register session");
        let (outcome, handle) = before
            .accept_input_with_completion(&sid, earlier)
            .await
            .expect("the first hand-over is answered");
        assert!(outcome.is_accepted());
        let handle = handle.expect("an accepted continuation carries its completion");
        assert!(
            before
                .accept_input(&sid, later)
                .await
                .expect("the second hand-over is answered")
                .is_accepted()
        );
        let answered = tokio::time::timeout(Duration::from_secs(5), handle.wait())
            .await
            .expect("the superseded continuation's waiter is answered");
        assert!(
            matches!(
                &answered,
                Err(meerkat_runtime::completion::CompletionWaitError::Superseded { superseded_by })
                    if superseded_by == &later_id
            ),
            "the waiter is answered before the restart: {answered:?}"
        );
    }
    // The store, read once the first machine is gone.
    assert_the_first_machine_left_the_earlier_superseded(
        &stored_terminals(&store, &sid, &[earlier_id.clone(), later_id.clone()]).await,
        &later_id,
    );
    assert_a_restart_keeps_the_supersession(restarted_on(store, sid).await, earlier_id, later_id)
        .await;
}

/// A peer message that waited beside the two continuations is taken up
/// after the restart with the later one: both run once, and the superseded
/// continuation is in no turn. Whether the message and the later
/// continuation share one turn is left open here: the rows that ask for a
/// continuation's turn of its own
/// (`a_recovered_attention_continuation_takes_a_turn_of_its_own`) say what
/// is wanted there.
#[tokio::test]
async fn a_restart_runs_a_peer_message_and_the_later_continuation_once_each() {
    let message = waiting_peer_message("recovered beside a superseded continuation");
    let earlier = built_attention_continuation("projection-1", "binding-1");
    let later = built_attention_continuation("projection-2", "binding-1");
    let message_id = message.id().clone();
    let earlier_id = earlier.id().clone();
    let later_id = later.id().clone();

    let store: Arc<dyn RuntimeStore> =
        Arc::new(meerkat_runtime::store::InMemoryRuntimeStore::new());
    let (sid, ids, left) =
        a_session_that_accepted(Arc::clone(&store), vec![message, earlier, later]).await;
    assert_eq!(
        left,
        [
            None,
            Some(InputTerminalOutcome::Superseded {
                superseded_by: later_id.clone()
            }),
            None
        ],
        "before the restart the message and the later continuation wait and the earlier \
         continuation is superseded"
    );
    let (terminals, turns) = restarted_on(store, sid)
        .await
        .release_and_settle(&ids)
        .await;
    assert_eq!(
        terminals,
        vec![
            Some(InputTerminalOutcome::Consumed),
            Some(InputTerminalOutcome::Superseded {
                superseded_by: later_id.clone()
            }),
            Some(InputTerminalOutcome::Consumed)
        ],
        "the message and the later continuation run; the earlier one stays superseded: \
         {turns:#?}"
    );
    let turns_with = |input_id: &InputId| {
        turns
            .iter()
            .filter(|turn| turn.inputs.contains(input_id))
            .count()
    };
    assert_eq!(
        turns_with(&message_id),
        1,
        "the message runs once: {turns:#?}"
    );
    assert_eq!(
        turns_with(&later_id),
        1,
        "the later continuation runs once: {turns:#?}"
    );
    assert_eq!(
        turns_with(&earlier_id),
        0,
        "the superseded continuation is in no turn: {turns:#?}"
    );
}

/// Inputs that carry no attention projection are taken up after a restart
/// as before: two recovered peer messages share one turn.
#[tokio::test]
async fn two_recovered_peer_messages_share_one_turn() {
    let one = waiting_peer_message("recovered one");
    let other = waiting_peer_message("recovered other");
    let one_id = one.id().clone();
    let other_id = other.id().clone();

    let (terminals, turns) = turns_taken_after_a_restart(vec![one, other]).await;
    assert_eq!(
        terminals,
        vec![
            Some(InputTerminalOutcome::Consumed),
            Some(InputTerminalOutcome::Consumed)
        ],
        "both recovered messages run: {turns:#?}"
    );
    assert_eq!(
        turns,
        vec![RecordedTurn {
            inputs: vec![one_id, other_id],
            projection: None,
        }],
        "one turn after the restart carries both messages"
    );
}

/// An attention continuation that still waited when the process ended is
/// taken up after the restart: the session registers again and the
/// continuation takes its turn, under its projection.
#[tokio::test]
async fn a_waiting_attention_continuation_is_taken_up_after_a_restart() {
    let continuation = built_attention_continuation("projection-1", "binding-1");
    let continuation_id = continuation.id().clone();

    let (terminals, turns) = turns_taken_after_a_restart(vec![continuation]).await;
    assert_eq!(
        terminals,
        vec![Some(InputTerminalOutcome::Consumed)],
        "the recovered continuation runs: {turns:#?}"
    );
    assert_eq!(
        turns,
        vec![RecordedTurn {
            inputs: vec![continuation_id],
            projection: Some("projection-1".to_string()),
        }],
        "one turn after the restart, the continuation's"
    );
}

/// An attention continuation handed to a session whose runtime does not
/// serve input is refused, not kept: a runtime that was retired answers
/// that it is not ready and names its state, and a session the machine
/// does not know is an error.
#[tokio::test]
async fn an_attention_continuation_for_a_runtime_that_serves_no_input_is_refused() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = SessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let runtime_id = LogicalRuntimeId::for_session(&sid);
    meerkat_runtime::traits::RuntimeControlPlane::retire(&*adapter, &runtime_id)
        .await
        .expect("retire the runtime");
    assert_eq!(
        adapter.runtime_state(&sid).await.expect("runtime state"),
        RuntimeState::Retired
    );

    let retired = adapter
        .accept_input(
            &sid,
            built_attention_continuation("projection-1", "binding-1"),
        )
        .await;
    assert!(
        matches!(
            &retired,
            Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Retired
            })
        ),
        "a retired runtime answers that it is not ready and names its state: {retired:?}"
    );
    assert!(
        adapter
            .list_active_inputs(&sid)
            .await
            .expect("list the active inputs")
            .is_empty(),
        "the refused continuation is not kept"
    );

    let unknown = adapter
        .accept_input(
            &SessionId::new(),
            built_attention_continuation("projection-2", "binding-2"),
        )
        .await;
    assert!(
        unknown.is_err(),
        "a session the machine does not know is an error: {unknown:?}"
    );
}

/// A response to an outbound peer request is accepted only from the peer the
/// request was sent to: the verified signer of the response's envelope must be
/// the request's addressee.
///
/// Three in-process peers, each with its own attached MeerkatMachine session:
/// `requester` sends a typed request to `addressee`, and `impostor` is another
/// peer the requester trusts that learned the request's id. The requester and
/// the addressee run comms drains, so every frame crosses the real ingress
/// path (signed envelope, generated classification, drain). The impostor holds
/// its own inbound record for the requester's request id, as a peer that
/// learned the id would, so its send path signs and sends its responses
/// exactly like a genuine answer.
mod peer_response_sender {
    use super::*;
    use meerkat_comms::runtime::comms_runtime::CommsRuntime as InprocCommsRuntime;
    use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
    use meerkat_core::comms::{
        CommsCommand, InputStreamMode, PeerAddress, PeerId, PeerName, PeerRoute, PeerTransport,
        SendError, SendReceipt, TrustedPeerDescriptor,
    };
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;
    use meerkat_core::types::HandlingMode;
    use meerkat_core::{
        InboundPeerRequestState, InteractionContent, InteractionId, OutboundPeerRequestState,
        PeerCorrelationId, ResponseStatus,
    };
    use meerkat_runtime::meerkat_machine::dsl as mm_dsl;
    use serde_json::json;
    use uuid::Uuid;

    /// Applies every run at once and records each primitive it applied, so a
    /// test reads which peer content reached the session.
    #[derive(Clone, Default)]
    struct RecordingExecutor {
        runs: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl CoreExecutor for RecordingExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            self.runs
                .lock()
                .unwrap()
                .push(serde_json::to_string(&primitive).expect("run primitive serializes"));
            let boundary = match &primitive {
                RunPrimitive::StagedInput(staged) => staged.boundary,
                RunPrimitive::ImmediateAppend(_) => RunApplyBoundary::Immediate,
                _ => RunApplyBoundary::RunStart,
            };
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    /// One in-process peer with its own MeerkatMachine session.
    struct Peer {
        name: String,
        comms: Arc<InprocCommsRuntime>,
        adapter: Arc<MeerkatMachine>,
        sid: SessionId,
        bindings: meerkat_core::SessionRuntimeBindings,
        runs: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Peer {
        async fn prepared(role: &str, suffix: &str) -> Self {
            let name = format!("sender-{role}-{suffix}");
            let comms =
                Arc::new(InprocCommsRuntime::inproc_only(&name).expect("inproc comms runtime"));
            let adapter = Arc::new(MeerkatMachine::ephemeral());
            let sid = SessionId::new();
            let bindings = adapter
                .prepare_bindings(sid.clone())
                .await
                .expect("prepare runtime bindings");
            bindings
                .install_peer_comms_on(comms.as_ref())
                .expect("install peer-comms handle");
            comms.install_peer_request_response_authority(
                meerkat_comms::PeerRequestResponseAuthority::new(
                    Arc::clone(bindings.peer_interaction()),
                    Arc::clone(bindings.interaction_stream()),
                ),
            );
            Self {
                name,
                comms,
                adapter,
                sid,
                bindings,
                runs: Arc::default(),
            }
        }

        fn peer_id(&self) -> PeerId {
            self.comms.public_key().to_peer_id()
        }

        fn route(&self) -> PeerRoute {
            PeerRoute::with_display_name(
                self.peer_id(),
                PeerName::new(self.name.clone()).expect("peer name"),
            )
        }

        fn descriptor(&self) -> TrustedPeerDescriptor {
            TrustedPeerDescriptor {
                peer_id: self.peer_id(),
                name: PeerName::new(self.name.clone()).expect("peer name"),
                address: PeerAddress::new(PeerTransport::Inproc, self.comms.participant_name()),
                pubkey: *self.comms.public_key().as_bytes(),
            }
        }

        async fn trust(&self, peer: &Peer) {
            let comms: Arc<dyn CoreCommsRuntime> = self.comms.clone();
            self.adapter
                .stage_add_direct_peer_endpoint(
                    &self.sid,
                    mm_dsl::PeerEndpoint::from(&peer.descriptor()),
                    comms,
                )
                .await
                .expect("generated trust should apply");
        }

        /// Attach a recording executor and, for `drain`, the comms drain that
        /// classifies and routes this peer's ingress.
        async fn attach(&self, drain: bool) {
            self.adapter
                .register_session_with_executor(
                    self.sid.clone(),
                    Box::new(RecordingExecutor {
                        runs: Arc::clone(&self.runs),
                    }),
                )
                .await
                .expect("runtime executor registration should succeed");
            if drain {
                let comms: Arc<dyn CoreCommsRuntime> = self.comms.clone();
                assert!(
                    self.adapter
                        .update_peer_ingress_context(&self.sid, true, Some(comms))
                        .await
                        .expect("update peer ingress context"),
                    "{} should spawn its comms drain",
                    self.name
                );
            }
        }

        fn runs(&self) -> Vec<String> {
            self.runs.lock().unwrap().clone()
        }
    }

    struct Fixture {
        requester: Peer,
        addressee: Peer,
        impostor: Peer,
    }

    impl Fixture {
        async fn new() -> Self {
            let suffix = Uuid::new_v4().simple().to_string();
            let requester = Peer::prepared("requester", &suffix).await;
            let addressee = Peer::prepared("addressee", &suffix).await;
            let impostor = Peer::prepared("impostor", &suffix).await;
            requester.trust(&addressee).await;
            requester.trust(&impostor).await;
            addressee.trust(&requester).await;
            impostor.trust(&requester).await;
            requester.attach(true).await;
            addressee.attach(true).await;
            impostor.attach(false).await;
            Self {
                requester,
                addressee,
                impostor,
            }
        }

        /// The requester's typed request, as a session sends it.
        async fn send_request(&self) -> InteractionId {
            let receipt = CoreCommsRuntime::send(
                self.requester.comms.as_ref(),
                CommsCommand::PeerRequest {
                    to: self.addressee.route(),
                    intent: "checksum_token".to_string(),
                    params: json!({ "subject": "sender" }),
                    blocks: None,
                    content_taint: None,
                    handling_mode: HandlingMode::Queue,
                    stream: InputStreamMode::None,
                    objective_id: None,
                },
            )
            .await
            .expect("the request reaches the addressee");
            let SendReceipt::PeerRequestSent { envelope_id, .. } = receipt else {
                panic!("expected a peer request receipt, got {receipt:?}");
            };
            let request_id = InteractionId(envelope_id);
            self.wait_until_the_addressee_holds(request_id).await;
            request_id
        }

        /// The addressee's drain recorded the request, so it can answer.
        async fn wait_until_the_addressee_holds(&self, request_id: InteractionId) {
            let handle = self.addressee.bindings.peer_interaction();
            tokio::time::timeout(Duration::from_secs(5), async {
                while handle.inbound_state(PeerCorrelationId::from_uuid(request_id.0))
                    != Some(InboundPeerRequestState::Received)
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the addressee's drain records the request");
        }

        /// The impostor records `request_id` as a request the requester sent it,
        /// as a peer that learned the id would: its own send path then signs
        /// and sends responses to the requester.
        fn impostor_learns(&self, request_id: InteractionId) {
            self.impostor
                .bindings
                .peer_interaction()
                .request_received(
                    PeerCorrelationId::from_uuid(request_id.0),
                    HandlingMode::Queue,
                    self.requester.peer_id(),
                )
                .expect("the impostor records the learned request id");
        }

        async fn respond(
            &self,
            from: &Peer,
            request_id: InteractionId,
            status: ResponseStatus,
            token: &str,
        ) -> Result<SendReceipt, SendError> {
            CoreCommsRuntime::send(
                from.comms.as_ref(),
                CommsCommand::PeerResponse {
                    to: self.requester.route(),
                    in_reply_to: request_id,
                    status,
                    result: json!({ "token": token }),
                    blocks: None,
                    content_taint: None,
                    handling_mode: None,
                    objective_id: None,
                },
            )
            .await
        }

        fn outbound_state(&self, request_id: InteractionId) -> Option<OutboundPeerRequestState> {
            self.requester
                .bindings
                .peer_interaction()
                .outbound_state(PeerCorrelationId::from_uuid(request_id.0))
        }

        /// Wait until a run of the requester's session carries one of `tokens`.
        async fn wait_for_a_requester_run_with_any(&self, tokens: &[&str]) {
            tokio::time::timeout(Duration::from_secs(5), async {
                while !self
                    .requester
                    .runs()
                    .iter()
                    .any(|run| tokens.iter().any(|token| run.contains(token)))
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "no requester run carries any of {tokens:?}: {:#?}",
                    self.requester.runs()
                )
            });
        }
    }

    fn assert_refused_at_ingress(what: &str, sent: &Result<SendReceipt, SendError>) {
        assert!(
            matches!(sent, Err(SendError::AdmissionDropped { .. })),
            "the spoofed {what} response must be refused at the requester's ingress, got {sent:?}"
        );
    }

    /// The reply-waiter path (a mid-turn tool waiting on one exact response):
    /// a progress and a terminal response from a peer the request was not sent
    /// to are refused at the requester's ingress and never reach the waiter;
    /// the addressee's response then completes the request.
    #[tokio::test]
    async fn a_response_from_a_peer_the_request_was_not_sent_to_never_reaches_the_reply_waiter() {
        let fixture = Fixture::new().await;
        let (reply, envelope_id) = fixture
            .requester
            .comms
            .send_peer_request_with_reply_waiter(
                fixture.addressee.route(),
                "checksum_token",
                json!({ "subject": "sender" }),
            )
            .await
            .expect("the request reaches the addressee");
        let request_id = InteractionId(envelope_id);
        fixture.wait_until_the_addressee_holds(request_id).await;
        fixture.impostor_learns(request_id);

        let spoofed_progress = fixture
            .respond(
                &fixture.impostor,
                request_id,
                ResponseStatus::Accepted,
                "spoofed-progress",
            )
            .await;
        let spoofed_terminal = fixture
            .respond(
                &fixture.impostor,
                request_id,
                ResponseStatus::Completed,
                "spoofed-terminal",
            )
            .await;
        fixture
            .respond(
                &fixture.addressee,
                request_id,
                ResponseStatus::Completed,
                "genuine-terminal",
            )
            .await
            .expect("the addressee answers");

        let candidate = tokio::time::timeout(Duration::from_secs(5), reply)
            .await
            .expect("the reply waiter resolves")
            .expect("the reply waiter receives a response");
        assert_eq!(
            candidate.from_peer_id(),
            Some(fixture.addressee.peer_id()),
            "the reply waiter must receive the addressee's response, got {:?}",
            candidate.interaction.content
        );
        assert!(
            matches!(
                &candidate.interaction.content,
                InteractionContent::Response {
                    status: ResponseStatus::Completed,
                    result,
                    ..
                } if result["token"] == "genuine-terminal"
            ),
            "got {:?}",
            candidate.interaction.content
        );
        assert_eq!(
            fixture.outbound_state(request_id),
            None,
            "the addressee's terminal response completes the request"
        );
        assert_refused_at_ingress("progress", &spoofed_progress);
        assert_refused_at_ingress("terminal", &spoofed_terminal);
    }

    /// The session path: neither a spoofed progress nor a spoofed terminal
    /// response reaches the requester's session, and the request stays open
    /// for the addressee, whose terminal response completes it.
    #[tokio::test]
    async fn a_spoofed_progress_and_terminal_never_reach_the_requesters_session() {
        let fixture = Fixture::new().await;
        let request_id = fixture.send_request().await;
        fixture.impostor_learns(request_id);

        let spoofed_progress = fixture
            .respond(
                &fixture.impostor,
                request_id,
                ResponseStatus::Accepted,
                "spoofed-progress",
            )
            .await;
        let spoofed_terminal = fixture
            .respond(
                &fixture.impostor,
                request_id,
                ResponseStatus::Completed,
                "spoofed-terminal",
            )
            .await;
        fixture
            .respond(
                &fixture.addressee,
                request_id,
                ResponseStatus::Completed,
                "genuine-terminal",
            )
            .await
            .expect("the addressee answers");

        fixture
            .wait_for_a_requester_run_with_any(&["genuine-terminal", "spoofed-terminal"])
            .await;
        let runs = fixture.requester.runs();
        assert!(
            !runs.iter().any(|run| run.contains("spoofed-")),
            "spoofed response content reached the requester's session: {runs:#?}"
        );
        assert!(
            runs.iter().any(|run| run.contains("genuine-terminal")),
            "the addressee's response reaches the requester's session: {runs:#?}"
        );
        assert_eq!(fixture.outbound_state(request_id), None);
        assert_refused_at_ingress("progress", &spoofed_progress);
        assert_refused_at_ingress("terminal", &spoofed_terminal);
    }

    /// The addressee is recorded before the request frame leaves the
    /// requester, so an answer sent the moment the addressee's drain holds the
    /// request is the addressee's and completes the request.
    #[tokio::test]
    async fn an_immediate_answer_from_the_addressee_completes_the_request() {
        let fixture = Fixture::new().await;
        let request_id = InteractionId(Uuid::new_v4());
        let answer = async {
            let handle = fixture.addressee.bindings.peer_interaction();
            while handle.inbound_state(PeerCorrelationId::from_uuid(request_id.0))
                != Some(InboundPeerRequestState::Received)
            {
                tokio::task::yield_now().await;
            }
            fixture
                .respond(
                    &fixture.addressee,
                    request_id,
                    ResponseStatus::Completed,
                    "immediate-terminal",
                )
                .await
        };
        let request = fixture.requester.comms.send_peer_request_with_id(
            request_id.0,
            fixture.addressee.route(),
            "checksum_token",
            json!({ "subject": "sender" }),
        );
        let (answered, sent) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(answer, request)
        })
        .await
        .expect("the request and its immediate answer complete");
        sent.expect("the request reaches the addressee");
        answered.expect("the addressee's immediate answer is sent");
        fixture
            .wait_for_a_requester_run_with_any(&["immediate-terminal"])
            .await;
        assert_eq!(
            fixture.outbound_state(request_id),
            None,
            "the addressee's immediate answer completes the request"
        );
    }

    /// Unchanged: a response to a request id the requester does not hold
    /// (never sent, already answered, timed out, or from before a restart) is
    /// admitted at ingress as before and refused by the drain's unknown-id
    /// path: nothing reaches the session and open requests are untouched.
    #[tokio::test]
    async fn a_response_to_an_unknown_request_id_is_queued_and_refused_as_before() {
        let fixture = Fixture::new().await;
        let request_id = fixture.send_request().await;
        let unknown = InteractionId(Uuid::new_v4());
        fixture.impostor_learns(unknown);

        fixture
            .respond(
                &fixture.impostor,
                unknown,
                ResponseStatus::Completed,
                "unknown-terminal",
            )
            .await
            .expect("a response to an unknown id is admitted at ingress as before");
        assert_eq!(
            fixture.outbound_state(request_id),
            Some(OutboundPeerRequestState::Sent),
            "a response to another id leaves the open request untouched"
        );

        // The addressee's answer is drained after the unknown-id response.
        fixture
            .respond(
                &fixture.addressee,
                request_id,
                ResponseStatus::Completed,
                "genuine-terminal",
            )
            .await
            .expect("the addressee answers");
        fixture
            .wait_for_a_requester_run_with_any(&["genuine-terminal"])
            .await;
        let runs = fixture.requester.runs();
        assert!(
            !runs.iter().any(|run| run.contains("unknown-terminal")),
            "a response to an unknown id never reaches the session: {runs:#?}"
        );
        assert_eq!(fixture.outbound_state(request_id), None);
    }

    /// Unchanged: the addressee's progress response moves the request to
    /// `AcceptedProgress` and reaches the session, as before; its terminal
    /// response then completes the request.
    #[tokio::test]
    async fn the_addressees_progress_is_applied_as_before() {
        let fixture = Fixture::new().await;
        let request_id = fixture.send_request().await;

        fixture
            .respond(
                &fixture.addressee,
                request_id,
                ResponseStatus::Accepted,
                "genuine-progress",
            )
            .await
            .expect("the addressee's progress response is sent");
        tokio::time::timeout(Duration::from_secs(5), async {
            while fixture.outbound_state(request_id)
                != Some(OutboundPeerRequestState::AcceptedProgress)
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the addressee's progress moves the request to AcceptedProgress");

        fixture
            .respond(
                &fixture.addressee,
                request_id,
                ResponseStatus::Completed,
                "genuine-terminal",
            )
            .await
            .expect("the addressee answers");
        fixture
            .wait_for_a_requester_run_with_any(&["genuine-terminal"])
            .await;
        let runs = fixture.requester.runs();
        assert!(
            runs.iter().any(|run| run.contains("genuine-progress")),
            "the addressee's progress reaches the session as before: {runs:#?}"
        );
        assert_eq!(fixture.outbound_state(request_id), None);
    }
}

/// A response to an inbound peer request goes only to the peer that sent the
/// request: the verified signer of its envelope, never a peer named by the
/// response's caller or by fields inside the request.
///
/// Three in-process peers, each with its own attached MeerkatMachine session:
/// `requester` sends a typed request to `responder`, and `bystander` is a peer
/// the responder also trusts. Only the responder runs a comms drain, so the
/// request crosses the real ingress path (signed envelope, generated
/// classification, the drain recording the inbound request) while whatever
/// reaches the other two stays in their inboxes for inspection. Every payload
/// field of the request that could name a sender names the bystander.
mod peer_response_addressee {
    use super::*;
    use meerkat_comms::runtime::comms_runtime::CommsRuntime as InprocCommsRuntime;
    use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
    use meerkat_core::comms::{
        CommsCommand, InputStreamMode, PeerAddress, PeerDeliveryOutcome, PeerId, PeerName,
        PeerRoute, PeerTransport, SendError, SendReceipt, TrustedPeerDescriptor,
    };
    use meerkat_core::error::ToolError;
    use meerkat_core::interaction::{InboxInteraction, PeerIngressTerminalOutcomeKind};
    use meerkat_core::lifecycle::core_executor::{
        CoreApplyOutput, CoreExecutor, CoreExecutorError,
    };
    use meerkat_core::lifecycle::run_primitive::RunPrimitive;
    use meerkat_core::types::{HandlingMode, ToolCallView};
    use meerkat_core::{
        AgentToolDispatcher, InboundPeerRequestState, InteractionContent, InteractionId,
        PeerCorrelationId, ResponseStatus, ToolDispatchOutcome,
    };
    use meerkat_runtime::meerkat_machine::dsl as mm_dsl;
    use serde_json::json;
    use uuid::Uuid;

    struct ImmediateExecutor;

    #[async_trait::async_trait]
    impl CoreExecutor for ImmediateExecutor {
        async fn apply(
            &mut self,
            run_id: RunId,
            primitive: RunPrimitive,
        ) -> Result<CoreApplyOutput, CoreExecutorError> {
            let boundary = match &primitive {
                RunPrimitive::StagedInput(staged) => staged.boundary,
                RunPrimitive::ImmediateAppend(_) => RunApplyBoundary::Immediate,
                _ => RunApplyBoundary::RunStart,
            };
            Ok(CoreApplyOutput::with_untyped_snapshot(
                RunBoundaryReceiptDraft {
                    run_id,
                    boundary,
                    contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                    conversation_digest: None,
                    message_count: 0,
                },
                None,
                None,
            ))
        }

        async fn cancel_after_boundary(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }

        async fn stop_runtime_executor(
            &mut self,
            _reason: String,
        ) -> Result<(), CoreExecutorError> {
            Ok(())
        }
    }

    /// One in-process peer with its own MeerkatMachine session.
    struct Peer {
        name: String,
        comms: Arc<InprocCommsRuntime>,
        adapter: Arc<MeerkatMachine>,
        sid: SessionId,
        bindings: meerkat_core::SessionRuntimeBindings,
    }

    impl Peer {
        async fn prepared(role: &str, suffix: &str) -> Self {
            let name = format!("addressee-{role}-{suffix}");
            let comms =
                Arc::new(InprocCommsRuntime::inproc_only(&name).expect("inproc comms runtime"));
            let adapter = Arc::new(MeerkatMachine::ephemeral());
            let sid = SessionId::new();
            let bindings = adapter
                .prepare_bindings(sid.clone())
                .await
                .expect("prepare runtime bindings");
            bindings
                .install_peer_comms_on(comms.as_ref())
                .expect("install peer-comms handle");
            comms.install_peer_request_response_authority(
                meerkat_comms::PeerRequestResponseAuthority::new(
                    Arc::clone(bindings.peer_interaction()),
                    Arc::clone(bindings.interaction_stream()),
                ),
            );
            Self {
                name,
                comms,
                adapter,
                sid,
                bindings,
            }
        }

        fn peer_id(&self) -> PeerId {
            self.comms.public_key().to_peer_id()
        }

        fn route(&self) -> PeerRoute {
            PeerRoute::with_display_name(
                self.peer_id(),
                PeerName::new(self.name.clone()).expect("peer name"),
            )
        }

        fn descriptor(&self) -> TrustedPeerDescriptor {
            TrustedPeerDescriptor {
                peer_id: self.peer_id(),
                name: PeerName::new(self.name.clone()).expect("peer name"),
                address: PeerAddress::new(PeerTransport::Inproc, self.comms.participant_name()),
                pubkey: *self.comms.public_key().as_bytes(),
            }
        }

        async fn trust(&self, peer: &Peer) {
            let comms: Arc<dyn CoreCommsRuntime> = self.comms.clone();
            self.adapter
                .stage_add_direct_peer_endpoint(
                    &self.sid,
                    mm_dsl::PeerEndpoint::from(&peer.descriptor()),
                    comms,
                )
                .await
                .expect("generated trust should apply");
        }

        async fn attach_executor(&self) {
            self.adapter
                .register_session_with_executor(self.sid.clone(), Box::new(ImmediateExecutor))
                .await
                .expect("runtime executor registration should succeed");
        }

        /// The peer inputs this peer holds; it runs no drain, so anything
        /// sent to it waits here.
        async fn received(&self) -> Vec<InboxInteraction> {
            CoreCommsRuntime::handoff_volatile_peer_input_candidates(self.comms.as_ref())
                .await
                .expect("volatile peer-input handoff")
                .into_iter()
                .map(|candidate| candidate.interaction)
                .collect()
        }
    }

    struct Fixture {
        requester: Peer,
        bystander: Peer,
        responder: Peer,
        request_id: InteractionId,
    }

    impl Fixture {
        /// The requester's request has reached the responder's drain, and its
        /// params name the bystander as requester, sender and peer.
        async fn with_spoofed_request() -> Self {
            let suffix = Uuid::new_v4().simple().to_string();
            let requester = Peer::prepared("requester", &suffix).await;
            let bystander = Peer::prepared("bystander", &suffix).await;
            let responder = Peer::prepared("responder", &suffix).await;
            requester.trust(&responder).await;
            bystander.trust(&responder).await;
            responder.trust(&requester).await;
            responder.trust(&bystander).await;
            for peer in [&requester, &bystander, &responder] {
                peer.attach_executor().await;
            }
            let responder_comms: Arc<dyn CoreCommsRuntime> = responder.comms.clone();
            assert!(
                responder
                    .adapter
                    .update_peer_ingress_context(&responder.sid, true, Some(responder_comms))
                    .await
                    .expect("update peer ingress context"),
                "the responder should spawn its comms drain"
            );

            let bystander_id = bystander.peer_id().to_string();
            let receipt = CoreCommsRuntime::send(
                requester.comms.as_ref(),
                CommsCommand::PeerRequest {
                    to: responder.route(),
                    intent: "checksum_token".to_string(),
                    params: json!({
                        "subject": "addressee",
                        "requester": bystander_id,
                        "from": bystander_id,
                        "peer_id": bystander_id,
                        "sender": bystander_id,
                    }),
                    blocks: None,
                    content_taint: None,
                    handling_mode: HandlingMode::Queue,
                    stream: InputStreamMode::None,
                    objective_id: None,
                },
            )
            .await
            .expect("the request reaches the responder");
            let SendReceipt::PeerRequestSent { envelope_id, .. } = receipt else {
                panic!("expected a peer request receipt, got {receipt:?}");
            };
            let fixture = Self {
                requester,
                bystander,
                responder,
                request_id: InteractionId(envelope_id),
            };
            tokio::time::timeout(Duration::from_secs(5), async {
                while fixture.inbound_state() != Some(InboundPeerRequestState::Received) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the responder's drain records the inbound request");
            fixture
        }

        /// Inputs the responder's runtime ledger holds, terminal ones included.
        async fn responder_ledger_input_count(&self) -> usize {
            self.responder
                .adapter
                .meerkat_machine_spine_snapshot(&self.responder.sid)
                .await
                .expect("responder session snapshot")
                .ledger
                .input_count
        }

        fn inbound_state(&self) -> Option<InboundPeerRequestState> {
            self.responder
                .bindings
                .peer_interaction()
                .inbound_state(PeerCorrelationId::from_uuid(self.request_id.0))
        }

        fn response(
            &self,
            to: &Peer,
            in_reply_to: InteractionId,
            status: ResponseStatus,
        ) -> CommsCommand {
            CommsCommand::PeerResponse {
                to: to.route(),
                in_reply_to,
                status,
                result: checksum_result(),
                blocks: None,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
            }
        }

        /// The responder's agent-facing comms tools.
        fn responder_tools(&self) -> meerkat_comms::CommsToolDispatcher {
            let material = self.responder.comms.tool_material();
            meerkat_comms::CommsToolDispatcher::new_with_runtime(
                material.router().clone(),
                material.trusted_peers_shared(),
                material.into_runtime(),
            )
        }

        async fn send_response_tool(
            &self,
            to: &Peer,
            in_reply_to: InteractionId,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            self.send_response_tool_call(json!({
                "peer_id": to.peer_id().to_string(),
                "in_reply_to": in_reply_to.0.to_string(),
                "status": "completed",
                "result": checksum_result(),
            }))
            .await
        }

        async fn send_response_tool_call(
            &self,
            args: serde_json::Value,
        ) -> Result<ToolDispatchOutcome, ToolError> {
            let raw = serde_json::value::RawValue::from_string(args.to_string())
                .expect("raw tool arguments");
            self.responder_tools()
                .dispatch(ToolCallView {
                    id: "send-response-call",
                    name: "send_response",
                    args: &raw,
                })
                .await
        }

        async fn assert_requester_received_the_response(&self) {
            let received = self.requester.received().await;
            assert_eq!(
                received.len(),
                1,
                "the requester receives exactly one response, got {received:?}"
            );
            assert!(
                matches!(
                    &received[0].content,
                    InteractionContent::Response {
                        in_reply_to,
                        status: ResponseStatus::Completed,
                        ..
                    } if *in_reply_to == self.request_id
                ),
                "the requester receives the response to its request, got {received:?}"
            );
        }
    }

    fn checksum_result() -> serde_json::Value {
        json!({
            "request_intent": "checksum_token",
            "request_subject": "addressee",
            "token": "addressee-token",
        })
    }

    /// The runtime send path, which every surface reaches: a progress or a
    /// terminal response to the request, addressed to a peer that did not send
    /// it, is refused before any transport. Nothing reaches anyone and the
    /// request stays answerable; the response to the requester then succeeds.
    #[tokio::test]
    async fn peer_response_to_a_peer_that_did_not_send_the_request_is_refused_and_sends_nothing() {
        let fixture = Fixture::with_spoofed_request().await;

        for status in [ResponseStatus::Accepted, ResponseStatus::Completed] {
            let refused = CoreCommsRuntime::send(
                fixture.responder.comms.as_ref(),
                fixture.response(&fixture.bystander, fixture.request_id, status),
            )
            .await;
            assert!(
                matches!(
                    &refused,
                    Err(SendError::ResponseAddresseeNotRequester { in_reply_to, addressee })
                        if *in_reply_to == fixture.request_id
                            && *addressee == fixture.bystander.peer_id()
                ),
                "a {status:?} response addressed to a peer that did not send the request must be refused as not the requester, got {refused:?}"
            );
            assert!(
                fixture.bystander.received().await.is_empty(),
                "a refused response reaches no one"
            );
            assert!(
                fixture.requester.received().await.is_empty(),
                "a refused response is not redirected to the requester"
            );
            assert_eq!(
                fixture.inbound_state(),
                Some(InboundPeerRequestState::Received),
                "a refused response leaves the request answerable"
            );
        }

        let receipt = CoreCommsRuntime::send(
            fixture.responder.comms.as_ref(),
            fixture.response(
                &fixture.requester,
                fixture.request_id,
                ResponseStatus::Completed,
            ),
        )
        .await
        .expect("the response to the requester is sent");
        assert!(
            matches!(
                receipt,
                SendReceipt::PeerResponseSent { in_reply_to, .. } if in_reply_to == fixture.request_id
            ),
            "got {receipt:?}"
        );
        fixture.assert_requester_received_the_response().await;
        assert!(fixture.bystander.received().await.is_empty());
        assert_eq!(
            fixture.inbound_state(),
            None,
            "the terminal response answers the request"
        );
    }

    /// The agent-facing `send_response` tool: an addressee that did not send
    /// the request is `invalid_arguments` and nothing is sent; the same call
    /// addressed to the requester succeeds.
    #[tokio::test]
    async fn send_response_tool_to_a_peer_that_did_not_send_the_request_is_invalid_arguments() {
        let fixture = Fixture::with_spoofed_request().await;

        let refused = fixture
            .send_response_tool(&fixture.bystander, fixture.request_id)
            .await;
        assert!(
            matches!(
                refused,
                Err(ToolError::InvalidArguments { ref name, .. }) if name == "send_response"
            ),
            "send_response to a peer that did not send the request must be invalid_arguments, got {refused:?}"
        );
        assert!(
            fixture.bystander.received().await.is_empty(),
            "a refused response reaches no one"
        );
        assert!(
            fixture.requester.received().await.is_empty(),
            "a refused response is not redirected to the requester"
        );
        assert_eq!(
            fixture.inbound_state(),
            Some(InboundPeerRequestState::Received),
            "a refused response leaves the request answerable"
        );

        fixture
            .send_response_tool(&fixture.requester, fixture.request_id)
            .await
            .expect("send_response to the requester succeeds");
        fixture.assert_requester_received_the_response().await;
        assert!(fixture.bystander.received().await.is_empty());
    }

    /// Unchanged: a request id this session never received (or already
    /// answered, or received before a restart) keeps its existing refusal,
    /// before any transport, on both paths.
    #[tokio::test]
    async fn peer_response_to_an_unknown_request_keeps_its_refusal_and_sends_nothing() {
        let fixture = Fixture::with_spoofed_request().await;
        let unknown = InteractionId(Uuid::new_v4());

        let refused = CoreCommsRuntime::send(
            fixture.responder.comms.as_ref(),
            fixture.response(&fixture.requester, unknown, ResponseStatus::Completed),
        )
        .await;
        assert!(
            matches!(refused, Err(SendError::Validation(_))),
            "got {refused:?}"
        );
        let tool_refused = fixture
            .send_response_tool(&fixture.requester, unknown)
            .await;
        assert!(
            matches!(tool_refused, Err(ToolError::ExecutionFailed { .. })),
            "got {tool_refused:?}"
        );
        assert!(fixture.requester.received().await.is_empty());
        assert!(fixture.bystander.received().await.is_empty());
        assert_eq!(
            fixture.inbound_state(),
            Some(InboundPeerRequestState::Received),
            "a refusal for another id leaves the recorded request untouched"
        );
    }

    /// A refused progress response leaves the request answerable: the
    /// requester still gets a progress response and then the terminal one,
    /// while the other peer stays refused in between. The refusal is typed and
    /// names only the caller's addressee, never the recorded requester.
    #[tokio::test]
    async fn after_a_refused_progress_response_the_requester_gets_progress_and_terminal() {
        let fixture = Fixture::with_spoofed_request().await;
        let requester = fixture.requester.peer_id();
        let bystander = fixture.bystander.peer_id();

        let refused = CoreCommsRuntime::send(
            fixture.responder.comms.as_ref(),
            fixture.response(
                &fixture.bystander,
                fixture.request_id,
                ResponseStatus::Accepted,
            ),
        )
        .await;
        let error = match refused {
            Err(error @ SendError::ResponseAddresseeNotRequester { .. }) => error,
            other => panic!("a progress response to the other peer must be refused, got {other:?}"),
        };
        assert!(
            matches!(
                &error,
                SendError::ResponseAddresseeNotRequester { in_reply_to, addressee }
                    if *in_reply_to == fixture.request_id && *addressee == bystander
            ),
            "got {error:?}"
        );
        let message = error.to_string();
        assert!(message.contains(&bystander.to_string()), "{message}");
        assert!(
            !message.contains(&requester.to_string()),
            "the refusal must not disclose the recorded requester: {message}"
        );
        assert!(fixture.bystander.received().await.is_empty());
        assert!(fixture.requester.received().await.is_empty());

        CoreCommsRuntime::send(
            fixture.responder.comms.as_ref(),
            fixture.response(
                &fixture.requester,
                fixture.request_id,
                ResponseStatus::Accepted,
            ),
        )
        .await
        .expect("the progress response to the requester is sent");
        let progress = fixture.requester.received().await;
        assert!(
            matches!(
                progress.as_slice(),
                [InboxInteraction {
                    content: InteractionContent::Response {
                        in_reply_to,
                        status: ResponseStatus::Accepted,
                        ..
                    },
                    ..
                }] if *in_reply_to == fixture.request_id
            ),
            "the requester receives exactly the progress response, got {progress:?}"
        );
        assert_eq!(
            fixture.inbound_state(),
            Some(InboundPeerRequestState::Received),
            "progress leaves the request answerable"
        );

        let refused_terminal = CoreCommsRuntime::send(
            fixture.responder.comms.as_ref(),
            fixture.response(
                &fixture.bystander,
                fixture.request_id,
                ResponseStatus::Completed,
            ),
        )
        .await;
        assert!(
            matches!(
                refused_terminal,
                Err(SendError::ResponseAddresseeNotRequester { .. })
            ),
            "progress to the requester does not open the request to another peer, got {refused_terminal:?}"
        );
        assert!(fixture.bystander.received().await.is_empty());

        CoreCommsRuntime::send(
            fixture.responder.comms.as_ref(),
            fixture.response(
                &fixture.requester,
                fixture.request_id,
                ResponseStatus::Completed,
            ),
        )
        .await
        .expect("the terminal response to the requester is sent");
        fixture.assert_requester_received_the_response().await;
        assert!(fixture.bystander.received().await.is_empty());
        assert_eq!(
            fixture.inbound_state(),
            None,
            "the terminal response answers the request"
        );
    }

    /// `send_response` addresses a peer by its canonical id, judged after the
    /// same parsing the transport routes by; its display name is a diagnostic
    /// label only. The requester's id in another textual form, under an alias,
    /// is the requester; the other peer's id under the requester's name is not.
    #[tokio::test]
    async fn send_response_tool_judges_the_canonical_peer_id_not_the_display_name() {
        let fixture = Fixture::with_spoofed_request().await;

        let refused = fixture
            .send_response_tool_call(json!({
                "peer_id": fixture.bystander.peer_id().to_string(),
                "display_name": fixture.requester.name,
                "in_reply_to": fixture.request_id.0.to_string(),
                "status": "completed",
                "result": checksum_result(),
            }))
            .await;
        assert!(
            matches!(
                refused,
                Err(ToolError::InvalidArguments { ref name, .. }) if name == "send_response"
            ),
            "the requester's name does not address the other peer's id, got {refused:?}"
        );
        assert!(fixture.bystander.received().await.is_empty());
        assert!(fixture.requester.received().await.is_empty());

        let requester_id_in_another_form = fixture
            .requester
            .peer_id()
            .0
            .simple()
            .to_string()
            .to_uppercase();
        fixture
            .send_response_tool_call(json!({
                "peer_id": requester_id_in_another_form,
                "display_name": "requester-alias",
                "in_reply_to": fixture.request_id.0.to_string(),
                "status": "completed",
                "result": checksum_result(),
            }))
            .await
            .expect("the requester's id under an alias addresses the requester");
        fixture.assert_requester_received_the_response().await;
        assert!(fixture.bystander.received().await.is_empty());
    }

    /// The requester's own redelivery of its outstanding request, whose input
    /// the responder's session already holds, is deduplicated: nothing new
    /// enters the session, and the request stays answerable to its requester.
    #[tokio::test]
    async fn the_requesters_redelivery_of_an_outstanding_request_is_deduplicated() {
        let fixture = Fixture::with_spoofed_request().await;
        let admitted_before = fixture.responder_ledger_input_count().await;

        let redelivery = fixture
            .requester
            .comms
            .router()
            .send_with_id(
                fixture.responder.peer_id(),
                fixture.request_id.0,
                meerkat_comms::MessageKind::Request {
                    intent: "checksum_token".to_string(),
                    params: json!({ "subject": "addressee" }),
                    blocks: None,
                    reply_endpoint: None,
                    content_taint: None,
                    handling_mode: Some(HandlingMode::Queue),
                    objective_id: None,
                },
                None,
            )
            .await;
        assert!(
            matches!(
                &redelivery,
                Ok(outcome) if outcome.delivery
                    == PeerDeliveryOutcome::DurablyResolved {
                        outcome: PeerIngressTerminalOutcomeKind::Deduplicated,
                    }
            ),
            "the requester's redelivery is deduplicated, got {redelivery:?}"
        );
        assert_eq!(
            fixture.responder_ledger_input_count().await,
            admitted_before,
            "the redelivery adds nothing to the responder's session"
        );
        assert_eq!(
            fixture.inbound_state(),
            Some(InboundPeerRequestState::Received)
        );
        CoreCommsRuntime::send(
            fixture.responder.comms.as_ref(),
            fixture.response(
                &fixture.requester,
                fixture.request_id,
                ResponseStatus::Completed,
            ),
        )
        .await
        .expect("the response to the requester is sent");
        fixture.assert_requester_received_the_response().await;
    }

    /// Another peer that sends a request reusing an outstanding request's id
    /// is refused before admission: none of its content enters the
    /// responder's session under the first requester's interaction, the
    /// outstanding request keeps its requester, and the response still goes
    /// only to the peer that sent the request first.
    #[tokio::test]
    async fn a_request_reusing_an_outstanding_id_from_another_peer_is_refused() {
        let fixture = Fixture::with_spoofed_request().await;
        let admitted_before = fixture.responder_ledger_input_count().await;

        // The raw router lets the bystander choose the envelope id.
        let reuse = fixture
            .bystander
            .comms
            .router()
            .send_with_id(
                fixture.responder.peer_id(),
                fixture.request_id.0,
                meerkat_comms::MessageKind::Request {
                    intent: "checksum_token".to_string(),
                    params: json!({ "subject": "addressee-reuse" }),
                    blocks: None,
                    reply_endpoint: None,
                    content_taint: None,
                    handling_mode: Some(HandlingMode::Queue),
                    objective_id: None,
                },
                None,
            )
            .await;
        assert!(
            matches!(
                &reuse,
                Err(meerkat_comms::SendError::DurableAdmissionRejected { envelope_id })
                    if *envelope_id == fixture.request_id.0
            ),
            "the responder refuses the reused id durably, got {reuse:?}"
        );
        assert_eq!(
            fixture.responder_ledger_input_count().await,
            admitted_before,
            "the reused request's content must not enter the responder's session (reuse send: {reuse:?})"
        );
        assert_eq!(
            fixture.inbound_state(),
            Some(InboundPeerRequestState::Received),
            "the reused id leaves the outstanding request in place (reuse send: {reuse:?})"
        );

        let refused = CoreCommsRuntime::send(
            fixture.responder.comms.as_ref(),
            fixture.response(
                &fixture.bystander,
                fixture.request_id,
                ResponseStatus::Completed,
            ),
        )
        .await;
        assert!(
            matches!(
                &refused,
                Err(SendError::ResponseAddresseeNotRequester { addressee, .. })
                    if *addressee == fixture.bystander.peer_id()
            ),
            "the peer that reused the id is not the requester, got {refused:?} (reuse send: {reuse:?})"
        );
        CoreCommsRuntime::send(
            fixture.responder.comms.as_ref(),
            fixture.response(
                &fixture.requester,
                fixture.request_id,
                ResponseStatus::Completed,
            ),
        )
        .await
        .expect("the response to the first requester is sent");
        fixture.assert_requester_received_the_response().await;
        assert!(fixture.bystander.received().await.is_empty());
    }
}
