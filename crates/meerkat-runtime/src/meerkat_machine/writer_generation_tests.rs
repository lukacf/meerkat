//! A registration writes through a handle stamped with its runtime's writer
//! generation.
//!
//! A store that keeps writer generations answers a stamped handle when a
//! generation of a runtime is opened, and refuses every call that names the
//! runtime through a handle stamped before the generation advanced. The
//! machine opens a generation before it builds a registration from the
//! store, and hands the handle to what the registration writes
//! through: its driver, its operations snapshot worker, and the snapshot a
//! reload seals. So whatever a registration still writes after its runtime's
//! generation advanced is refused, and a registration built afterwards
//! writes. Opening a generation again advances nothing, so a second
//! registration of a runtime refuses nothing of the first. A store that
//! keeps no generations hands back no handle, and the registration writes
//! through the machine's own handle, as it always did.
//!
//! Outside these rows nothing advances a generation yet: they advance it
//! with the host store adapter's test-support call.
//!
//! The rows run a machine over the host store adapter on a test host.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::time::Duration;

use meerkat_core::lifecycle::RunId;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;
use meerkat_core::ops_lifecycle::{
    OperationId, OperationKind, OperationResult, OperationSource, OperationSpec, OperationStatus,
    OpsLifecycleRegistry,
};

use crate::identifiers::LogicalRuntimeId;
use crate::ops_lifecycle::RuntimeOpsLifecycleRegistry;
use crate::store::RuntimeStore;
use crate::store::spi::test_host::TestHost;
use crate::store::spi::{SpiRealm, SpiRealmConfig, SpiRuntimeStore};

/// Bound on one step of a row: it only turns a hang into a failure.
const STEP: Duration = Duration::from_secs(30);

/// The session's executor: it completes every run it is given.
struct IdleExecutor;

#[async_trait::async_trait]
impl CoreExecutor for IdleExecutor {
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

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// A persistent machine over the host store adapter on a test host.
struct Hosted {
    store: Arc<SpiRuntimeStore>,
    machine: Arc<MeerkatMachine>,
    /// The realm stays open for the whole row.
    _realm: Arc<SpiRealm>,
}

async fn hosted() -> Hosted {
    let host = Arc::new(TestHost::new());
    let realm = SpiRealm::open(Arc::clone(&host) as _, SpiRealmConfig::default())
        .await
        .expect("the realm opens");
    let store = Arc::new(
        SpiRuntimeStore::open(Arc::clone(&realm))
            .await
            .expect("the runtime store opens"),
    );
    let machine = Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(&store) as Arc<dyn RuntimeStore>,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine"),
    );
    Hosted {
        store,
        machine,
        _realm: realm,
    }
}

/// A hosted machine with one session registered with a runtime loop, and
/// that registration's operations registry.
struct Rig {
    hosted: Hosted,
    session_id: SessionId,
    runtime_id: LogicalRuntimeId,
    registry: Arc<RuntimeOpsLifecycleRegistry>,
}

async fn rig() -> Rig {
    let hosted = hosted().await;
    let session_id = SessionId::new();
    hosted
        .machine
        .register_session_with_executor(session_id.clone(), Box::new(IdleExecutor))
        .await
        .expect("register a session with a runtime loop");
    let registry = hosted
        .machine
        .ops_lifecycle_registry(&session_id)
        .await
        .expect("the session's operations registry");
    Rig {
        runtime_id: LogicalRuntimeId::for_session(&session_id),
        hosted,
        session_id,
        registry,
    }
}

fn prompt(text: &str) -> crate::Input {
    crate::Input::Prompt(crate::PromptInput::new(text, None))
}

/// Advance the generation of the session's runtime, as a recovery of its
/// scope does.
async fn advance(store: &SpiRuntimeStore, runtime_id: &LogicalRuntimeId) {
    store
        .advance_runtime_generation_for_test(runtime_id)
        .await
        .expect("a usable scope's generation advances");
}

/// Register a running background operation of `session_id` on `registry`.
fn a_running_operation(
    registry: &RuntimeOpsLifecycleRegistry,
    session_id: &SessionId,
    name: &str,
) -> OperationId {
    let id = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: id.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: session_id.clone(),
            display_name: name.into(),
            source_label: "writer_generation_tests".into(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        })
        .expect("the operation registers");
    registry
        .provisioning_succeeded(&id)
        .expect("the operation runs");
    id
}

/// Register a running operation of the session that names its source, and
/// the request that asks a reload to keep exactly it.
fn a_kept_operation(rig: &Rig) -> (OperationId, meerkat_core::OperationRetentionRequest) {
    let id = OperationId::new();
    let child_session_id = SessionId::new();
    let source = OperationSource::session_child(child_session_id.clone());
    rig.registry
        .register_operation(OperationSpec {
            id: id.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: rig.session_id.clone(),
            display_name: "the operation a reload is asked to keep".into(),
            source_label: "writer_generation_tests".into(),
            operation_source: Some(source.clone()),
            child_session_id: Some(child_session_id),
            expect_peer_channel: false,
        })
        .expect("the kept operation registers");
    rig.registry
        .provisioning_succeeded(&id)
        .expect("the kept operation runs");
    let request = meerkat_core::OperationRetentionRequest::new(
        id.clone(),
        OperationKind::BackgroundToolOp,
        source,
    );
    (id, request)
}

/// End `id` on `registry` from a blocking thread, as a tool's end is told,
/// and answer what the registry answered.
async fn end_operation(
    registry: &Arc<RuntimeOpsLifecycleRegistry>,
    id: &OperationId,
) -> Result<(), meerkat_core::ops_lifecycle::OpsLifecycleError> {
    let registry = Arc::clone(registry);
    let id = id.clone();
    tokio::time::timeout(
        STEP,
        tokio::task::spawn_blocking(move || {
            registry.complete_operation(
                &id,
                OperationResult {
                    id: id.clone(),
                    content: "done".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
        }),
    )
    .await
    .expect("the registry answers the end")
    .expect("the ending thread")
}

/// The stored operations row of `runtime_id`, read through the store
/// itself, as JSON: a row compares it whole.
async fn stored_row(store: &SpiRuntimeStore, runtime_id: &LogicalRuntimeId) -> serde_json::Value {
    let stored = RuntimeStore::load_ops_lifecycle(store, runtime_id)
        .await
        .expect("the store itself reads the operations row")
        .expect("the runtime has an operations row");
    serde_json::to_value(&stored).expect("the operations row serializes")
}

/// The stored status of `id` in a stored row.
fn status_in(row: &serde_json::Value, id: &OperationId) -> Option<serde_json::Value> {
    let key = serde_json::to_value(id).expect("an operation id serializes");
    let key = key.as_str().expect("an operation id serializes as text");
    row["authority_state"]["operations"]
        .get(key)
        .map(|record| record["status"].clone())
}

/// The operations registry of the registration the machine holds for
/// `session_id`, read from its entry. A registration an archive or a
/// settlement published serves no caller, so a row reaches it here.
async fn published_registry(
    machine: &MeerkatMachine,
    session_id: &SessionId,
) -> Arc<RuntimeOpsLifecycleRegistry> {
    let sessions = machine.sessions.read().await;
    let entry = sessions
        .get(session_id)
        .expect("the session has a registration");
    Arc::clone(&entry.ops_lifecycle)
}

/// End one operation of `session_id` on `registry` in the registration's own
/// generation, which is written, and another once the runtime's generation
/// advanced, which is refused and leaves the stored row as it was.
async fn an_end_after_an_advance_is_not_written(
    store: &SpiRuntimeStore,
    registry: &Arc<RuntimeOpsLifecycleRegistry>,
    session_id: &SessionId,
    runtime_id: &LogicalRuntimeId,
) {
    let earlier = a_running_operation(registry, session_id, "ended before the advance");
    end_operation(registry, &earlier)
        .await
        .expect("an end in the registration's own generation is written");
    let later = a_running_operation(registry, session_id, "ended after the advance");
    let before = stored_row(store, runtime_id).await;
    assert_eq!(
        status_in(&before, &earlier),
        Some(serde_json::to_value(OperationStatus::Completed).unwrap()),
        "the store holds the earlier end"
    );

    advance(store, runtime_id).await;
    let ended = end_operation(registry, &later).await;
    assert!(
        ended.is_err(),
        "an end told to a registration made before the advance is refused: {ended:?}"
    );
    assert_eq!(
        stored_row(store, runtime_id).await,
        before,
        "nothing of that end is in the store"
    );
}

/// The conditional registration's external write fence in these rows: it is
/// always current.
struct CurrentFence;

impl crate::store::RuntimeStoreWriteFence for CurrentFence {
    fn execute_if_current(
        &self,
        operation: Box<dyn FnOnce() -> Result<(), crate::store::RuntimeStoreError> + '_>,
    ) -> Result<crate::store::RuntimeStoreWriteFenceOutcome, crate::store::RuntimeStoreError> {
        operation()?;
        Ok(crate::store::RuntimeStoreWriteFenceOutcome::Applied)
    }
}

/// Make the session's registration wait for a reload and run the reload,
/// asking it to keep `request`'s operation when one is given.
async fn reload(
    rig: &Rig,
    request: Option<meerkat_core::OperationRetentionRequest>,
) -> Result<ReloadRequiredRegistrationDisposition, RuntimeDriverError> {
    let _ = rig
        .hosted
        .machine
        .force_session_durability_reload_required_for_test(&rig.session_id)
        .await;
    assert!(
        rig.hosted
            .machine
            .durability_reload_required(&rig.session_id)
            .await
            .is_some(),
        "the registration waits for a reload"
    );
    let witness = rig
        .hosted
        .machine
        .current_session_registration_witness(&rig.session_id)
        .await
        .expect("exact registration");
    tokio::time::timeout(
        STEP,
        rig.hosted
            .machine
            .recover_or_discard_reload_required_registration_with_operation_if_current(
                &witness, request,
            ),
    )
    .await
    .expect("the reload answers")
}

// The operations snapshot worker of a registration writes through the
// registration's handle. An end told to a registration made before its
// runtime's generation advanced is refused, and the stored row stays as it
// was. Before, the worker wrote through the machine's own handle and the end
// replaced the stored row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_told_to_a_registration_made_before_an_advance_is_not_written() {
    let rig = rig().await;
    an_end_after_an_advance_is_not_written(
        &rig.hosted.store,
        &rig.registry,
        &rig.session_id,
        &rig.runtime_id,
    )
    .await;
}

// The driver of a registration writes through the registration's handle. An
// input given to a registration made before its runtime's generation
// advanced is refused, and the store holds nothing of it. Before, the driver
// wrote through the machine's own handle and the input was accepted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_input_given_to_a_registration_made_before_an_advance_is_not_accepted() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    advance(store, &rig.runtime_id).await;

    let accepted = rig
        .hosted
        .machine
        .accept_input_with_completion(&rig.session_id, prompt("given after the advance"))
        .await
        .map(|(outcome, _)| outcome);
    assert!(
        accepted.is_err(),
        "an input given to a registration made before the advance is refused: {accepted:?}"
    );
    let inputs = store
        .load_input_states(&rig.runtime_id)
        .await
        .expect("the store itself reads the runtime's inputs");
    assert!(
        inputs.is_empty(),
        "nothing of that input is in the store: {inputs:?}"
    );
}

// The same for a registration without a runtime loop, which is built on the
// other registration path: its driver writes through its own handle too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_input_queued_on_a_registration_without_a_loop_made_before_an_advance_is_not_accepted() {
    let hosted = hosted().await;
    let session_id = SessionId::new();
    hosted
        .machine
        .register_session(session_id.clone())
        .await
        .expect("register a session without a runtime loop");
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    advance(&hosted.store, &runtime_id).await;

    let accepted = hosted
        .machine
        .accept_input_without_wake(&session_id, prompt("queued after the advance"))
        .await;
    assert!(
        accepted.is_err(),
        "an input queued on a registration made before the advance is refused: {accepted:?}"
    );
    let inputs = hosted
        .store
        .load_input_states(&runtime_id)
        .await
        .expect("the store itself reads the runtime's inputs");
    assert!(
        inputs.is_empty(),
        "nothing of that input is in the store: {inputs:?}"
    );
}

// The snapshot a reload seals is the replaced registration's memory, and it
// goes through the replaced registration's handle. After the runtime's
// generation advanced, a reload asked to keep an operation does not write
// that snapshot: the reload is refused and the stored row stays as it was.
// Before, the snapshot went through the machine's own handle and replaced
// the stored row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_seals_no_snapshot_of_a_registration_made_before_an_advance() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (_kept, request) = a_kept_operation(&rig);
    let before = stored_row(store, &rig.runtime_id).await;

    advance(store, &rig.runtime_id).await;
    let reloaded = reload(&rig, Some(request)).await;
    assert!(
        reloaded.is_err(),
        "a reload that would seal a snapshot of the earlier registration is refused: {reloaded:?}"
    );
    assert_eq!(
        stored_row(store, &rig.runtime_id).await,
        before,
        "the sealed snapshot did not reach the store"
    );
}

// The registration a reload builds is built from the store like any other:
// it opens a generation and writes through its own handle. After a reload,
// an end told to the new registration once the generation advanced again is
// refused. Before, the new registration's worker wrote through the machine's
// own handle.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_registration_a_reload_builds_writes_through_a_handle_of_its_own() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let replaced = reload(&rig, None)
        .await
        .expect("a reload that keeps nothing replaces the registration");
    assert_eq!(replaced, ReloadRequiredRegistrationDisposition::Discarded);
    let registry = rig
        .hosted
        .machine
        .ops_lifecycle_registry(&rig.session_id)
        .await
        .expect("the new registration's operations registry");
    let operation = a_running_operation(&registry, &rig.session_id, "ended after the advance");
    let before = stored_row(store, &rig.runtime_id).await;

    advance(store, &rig.runtime_id).await;
    let ended = end_operation(&registry, &operation).await;
    assert!(
        ended.is_err(),
        "an end told to the reload's registration after the advance is refused: {ended:?}"
    );
    assert_eq!(
        stored_row(store, &rig.runtime_id).await,
        before,
        "nothing of that end is in the store"
    );
}

// The conditional registration builds its registration from the store as
// the other roads do, after its compare of the lifecycle row. Its driver
// writes through the registration's handle: an input queued on such a
// registration after its runtime's generation advanced is refused, and the
// store holds nothing of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_input_queued_on_a_conditional_registration_made_before_an_advance_is_not_accepted() {
    let hosted = hosted().await;
    let session_id = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let observed = hosted
        .machine
        .observe_cold_runtime_lifecycle(&session_id)
        .await
        .expect("the missing lifecycle row is observed");
    let outcome = tokio::time::timeout(
        STEP,
        hosted
            .machine
            .register_session_if_runtime_lifecycle_current(observed, Arc::new(CurrentFence)),
    )
    .await
    .expect("the conditional registration answers");
    let RuntimeSessionRegistrationOutcome::Applied { .. } = outcome else {
        panic!("a current observation and fence publish a fresh registration");
    };
    advance(&hosted.store, &runtime_id).await;

    let accepted = hosted
        .machine
        .accept_input_without_wake(&session_id, prompt("queued after the advance"))
        .await;
    assert!(
        accepted.is_err(),
        "an input queued on a conditional registration made before the advance is refused: \
         {accepted:?}"
    );
    let inputs = hosted
        .store
        .load_input_states(&runtime_id)
        .await
        .expect("the store itself reads the runtime's inputs");
    assert!(
        inputs.is_empty(),
        "nothing of that input is in the store: {inputs:?}"
    );
}

// An archive builds a registration from the store and publishes it, and
// starts its operations snapshot worker at that publication, on the handle
// the registration was built on. An end told to such a registration after
// its runtime's generation advanced is refused, and the stored row stays as
// it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_told_to_a_registration_an_archive_published_before_an_advance_is_not_written() {
    let hosted = hosted().await;
    let session_id = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let prepared = hosted
        .machine
        .prepare_archive_session_registration(session_id.clone(), false, None)
        .await
        .expect("an archive candidate is built from the store");
    hosted
        .machine
        .commit_prepared_archive_session_registration_under_transaction(prepared)
        .await
        .expect("the archive publishes its candidate");
    let registry = published_registry(&hosted.machine, &session_id).await;

    an_end_after_an_advance_is_not_written(&hosted.store, &registry, &session_id, &runtime_id)
        .await;
}

// A predecessor settlement does the same on its own road: it builds a
// registration from the store, publishes it, and starts the operations
// snapshot worker at that publication on the registration's handle. An end
// told to it after its runtime's generation advanced is refused, and the
// stored row stays as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_end_told_to_a_registration_a_settlement_published_before_an_advance_is_not_written() {
    let hosted = hosted().await;
    let session_id = SessionId::new();
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    let prepared = hosted
        .machine
        .prepare_predecessor_settlement_registration(session_id.clone(), None)
        .await
        .expect("a settlement's registration is built from the store");
    let published = hosted
        .machine
        .commit_prepared_predecessor_settlement_registration_under_transaction(prepared)
        .await;
    assert!(
        published.is_ok(),
        "the settlement publishes its registration"
    );
    let registry = published_registry(&hosted.machine, &session_id).await;

    an_end_after_an_advance_is_not_written(&hosted.store, &registry, &session_id, &runtime_id)
        .await;
}

// Building a registration again advances nothing. The machine builds a
// second registration of the runtime from the store while the first stands
// (an archive prepares one this way and may discard it), which opens the
// runtime's generation as the first did. The first registration's worker
// and driver write as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_registration_built_from_the_store_refuses_nothing_of_the_first() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let operation = a_running_operation(
        &rig.registry,
        &rig.session_id,
        "ended after the second build",
    );
    let second = rig
        .hosted
        .machine
        .prepare_archive_session_registration(rig.session_id.clone(), false, None)
        .await
        .expect("a second registration is built from the store");
    drop(second);

    end_operation(&rig.registry, &operation)
        .await
        .expect("the first registration's end is written after the second build");
    assert_eq!(
        status_in(&stored_row(store, &rig.runtime_id).await, &operation),
        Some(serde_json::to_value(OperationStatus::Completed).unwrap()),
        "the store holds the end"
    );
    let accepted = rig
        .hosted
        .machine
        .accept_input_with_completion(&rig.session_id, prompt("given after the second build"))
        .await
        .map(|(outcome, _)| outcome);
    assert!(
        accepted.is_ok(),
        "the first registration takes input after the second build: {accepted:?}"
    );
}

// A registration built after the generation advanced holds the new
// generation and writes: after an advance, a reload replaces the
// registration, and an end told to the new one is in the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_registration_built_after_an_advance_writes() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    advance(store, &rig.runtime_id).await;

    let replaced = reload(&rig, None)
        .await
        .expect("a reload that keeps nothing replaces the registration");
    assert_eq!(replaced, ReloadRequiredRegistrationDisposition::Discarded);
    let registry = rig
        .hosted
        .machine
        .ops_lifecycle_registry(&rig.session_id)
        .await
        .expect("the new registration's operations registry");
    let operation = a_running_operation(&registry, &rig.session_id, "ended in the new generation");
    end_operation(&registry, &operation)
        .await
        .expect("the new registration's end is written");
    assert_eq!(
        status_in(&stored_row(store, &rig.runtime_id).await, &operation),
        Some(serde_json::to_value(OperationStatus::Completed).unwrap()),
        "the store holds the end"
    );
}
