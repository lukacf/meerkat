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
//! A reload that is asked to keep an operation seals a snapshot of the
//! registration it replaces, so that the new registration finds the
//! operation. While the replaced registration's handle still writes, that
//! snapshot is written through it, as before. Once the store refuses that
//! handle (its generation advanced, or its scope is still refused), the
//! reload writes nothing of the replaced registration: the kept operation's
//! record is handed to the new registration in the process, which takes it
//! onto what it recovered from the store through its own handle. A kept
//! operation the store holds ended, or under another kind or source, and a
//! stored row another registration began, refuse the reload, typed, and
//! change nothing.
//!
//! The rows advance a generation with the host store adapter's test-support
//! call, or poison the runtime's scope and let the writer acquire its fence
//! again, as a recovery finds it.
//!
//! The rows run a machine over the host store adapter on a test host; the
//! rows for a store that keeps no generations run over the in-memory store
//! and the SQLite store.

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
use crate::live_execution::LiveBridgeOutcomeBindingError;
use crate::ops_lifecycle::{ReloadOperationRefusal, RuntimeOpsLifecycleRegistry};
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
    realm: Arc<SpiRealm>,
    host: Arc<TestHost>,
}

async fn hosted() -> Hosted {
    hosted_on(Arc::new(TestHost::new())).await
}

/// A host whose writer renews once a second on a lease of half a minute.
/// The rows that stop the writer run on the real clock: a loaded machine
/// that keeps the writer from a renew for seconds must not stop it for good.
fn patient_host() -> Arc<TestHost> {
    let timing = meerkat_core::host_store::FenceTiming::try_new(
        Duration::from_secs(1),
        Duration::from_secs(30),
    )
    .expect("the rows' fence timing");
    Arc::new(TestHost::with_timing(timing))
}

async fn hosted_on(host: Arc<TestHost>) -> Hosted {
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
        realm,
        host,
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
    rig_on(hosted().await).await
}

async fn rig_on(hosted: Hosted) -> Rig {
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

/// Register an operation of the session that names its source, still
/// provisioning, and the request that asks a reload to keep exactly it.
fn a_kept_operation_still_provisioning(
    rig: &Rig,
) -> (OperationId, meerkat_core::OperationRetentionRequest) {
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
    let request = meerkat_core::OperationRetentionRequest::new(
        id.clone(),
        OperationKind::BackgroundToolOp,
        source,
    );
    (id, request)
}

/// Register a running operation of the session that names its source, and
/// the request that asks a reload to keep exactly it.
fn a_kept_operation(rig: &Rig) -> (OperationId, meerkat_core::OperationRetentionRequest) {
    let (id, request) = a_kept_operation_still_provisioning(rig);
    rig.registry
        .provisioning_succeeded(&id)
        .expect("the kept operation runs");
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

/// The runtime loop can persist the completion's injection cursor after
/// `end_operation` returns. Advance under the store's scope lock first, so
/// the baseline includes every write the old generation was allowed to make.
/// Only then change operations that should exist in memory alone.
async fn advance_and_read_row(
    store: &SpiRuntimeStore,
    runtime_id: &LogicalRuntimeId,
    completed: &OperationId,
) -> serde_json::Value {
    advance(store, runtime_id).await;
    let row = stored_row(store, runtime_id).await;
    assert_eq!(
        status_in(&row, completed),
        Some(serde_json::to_value(OperationStatus::Completed).unwrap()),
        "the store holds the earlier end"
    );
    row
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
    let before = advance_and_read_row(store, runtime_id, &earlier).await;
    let later = a_running_operation(registry, session_id, "ended after the advance");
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

/// The record `registry` holds of `id`, if it holds one.
fn operation_in(
    registry: &RuntimeOpsLifecycleRegistry,
    id: &OperationId,
) -> Option<meerkat_core::ops_lifecycle::OperationLifecycleSnapshot> {
    registry
        .snapshot(id)
        .expect("the registry answers what it holds of an operation")
}

/// The operations registry of the registration the session has after a
/// reload.
async fn registry_after_the_reload(rig: &Rig) -> Arc<RuntimeOpsLifecycleRegistry> {
    let registry = rig
        .hosted
        .machine
        .ops_lifecycle_registry(&rig.session_id)
        .await
        .expect("the new registration's operations registry");
    assert!(
        !Arc::ptr_eq(&registry, &rig.registry),
        "the reload left the session on the registry of the registration it was to replace"
    );
    registry
}

/// The kept operation stands in `registry` as it stood in the registration
/// the reload replaced: the same operation, running.
fn assert_kept_running(
    registry: &RuntimeOpsLifecycleRegistry,
    kept: &OperationId,
    request: &meerkat_core::OperationRetentionRequest,
) {
    let held = operation_in(registry, kept)
        .expect("the new registration holds the operation the reload was asked to keep");
    assert_eq!(
        (held.kind, held.operation_source.as_ref(), held.status),
        (
            request.expected_kind(),
            Some(request.expected_source()),
            OperationStatus::Running
        ),
        "the kept operation is not the running operation the reload was asked to keep"
    );
}

/// Poison the scope of the session's runtime as a call dropped while its
/// change was armed leaves it, under the token the writer holds.
async fn poison_the_scope(rig: &Rig) {
    let scope = crate::store::spi::ScopeId::new(
        crate::store::spi::RUNTIME_FAMILY,
        rig.runtime_id.0.clone(),
    );
    let mut dropped = rig
        .hosted
        .store
        .locked_for_test(std::slice::from_ref(&scope))
        .await
        .expect("a call's locks");
    dropped.arm();
    drop(dropped);
}

/// Wait until the writer holds its fence under a token above `held`.
async fn the_writer_holds_its_fence_above(rig: &Rig, held: meerkat_core::host_store::FenceToken) {
    tokio::time::timeout(STEP, async {
        while !(rig.hosted.realm.lease_is_live() && rig.hosted.realm.fence() > held) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the writer acquires its fence again under the next token");
}

/// Poison the scope of the session's runtime, and let the writer stop and
/// acquire its fence again under the next token. From then on the store
/// recovers the scope at a call through the store itself that needs it, or
/// when a generation is opened, and no call has recovered it yet.
async fn poison_the_scope_and_bring_the_writer_back(rig: &Rig) {
    let held = rig.hosted.realm.fence();
    poison_the_scope(rig).await;
    rig.hosted.host.faults.lock().unwrap().renew_unavailable = 1;
    the_writer_holds_its_fence_above(rig, held).await;
    assert!(
        rig.hosted
            .store
            .refuses_runtime_until_reopen(&rig.runtime_id),
        "the row's premise: no call has recovered the scope yet"
    );
}

/// Store, through the store itself, an operations row of the session's
/// runtime that a registry of the row's own makes: `fill` registers what the
/// row is to hold. The row carries `epoch`, or the epoch of the row the
/// store holds when none is given.
async fn store_a_row_of_another_registry(
    rig: &Rig,
    epoch: Option<meerkat_core::RuntimeEpochId>,
    fill: impl FnOnce(&RuntimeOpsLifecycleRegistry),
) {
    let store = rig.hosted.store.as_ref();
    let epoch = match epoch {
        Some(epoch) => epoch,
        None => {
            RuntimeStore::load_ops_lifecycle(store, &rig.runtime_id)
                .await
                .expect("the store itself reads the operations row")
                .expect("the runtime has an operations row")
                .epoch_id
        }
    };
    let other = RuntimeOpsLifecycleRegistry::new();
    fill(&other);
    let row = other
        .capture_persistence_snapshot(epoch, &meerkat_core::EpochCursorState::new())
        .expect("the other registry's row");
    RuntimeStore::persist_ops_lifecycle(store, &rig.runtime_id, &row)
        .await
        .expect("the store itself writes the operations row");
}

/// Register on `registry` an operation under the kept operation's id, with
/// `kind` and `source`, running.
fn register_under_the_kept_id(
    registry: &RuntimeOpsLifecycleRegistry,
    owner: &SessionId,
    kept: &OperationId,
    kind: OperationKind,
    source: OperationSource,
) {
    registry
        .register_operation(OperationSpec {
            id: kept.clone(),
            kind,
            owner_session_id: owner.clone(),
            display_name: "the kept operation as another registry holds it".into(),
            source_label: "writer_generation_tests".into(),
            operation_source: Some(source),
            child_session_id: None,
            expect_peer_channel: false,
        })
        .expect("the other registry registers the operation");
    registry
        .provisioning_succeeded(kept)
        .expect("the other registry's operation runs");
}

/// The refused reload names the session, the operation it could not keep
/// and why, typed, and changed nothing: the stored row is `before`, and the
/// session still waits for a reload on the registration it had.
async fn assert_refused_naming_the_operation(
    rig: &Rig,
    reloaded: Result<ReloadRequiredRegistrationDisposition, RuntimeDriverError>,
    kept: &OperationId,
    before: &serde_json::Value,
    why: ReloadOperationRefusal,
) {
    // A live bridge must not keep retrying a binding that this owner
    // permanently refused. Check the real error, including its identity.
    match reloaded.map_err(LiveBridgeOutcomeBindingError::from) {
        Err(LiveBridgeOutcomeBindingError::Unavailable(
            RuntimeDriverError::ReloadOperationNotKept {
                session_id,
                operation_id,
                refusal,
            },
        )) => {
            assert_eq!(
                (&session_id, &operation_id, refusal),
                (&rig.session_id, kept, why),
                "the refusal does not name the session, the operation and why it is not kept"
            );
        }
        other => {
            panic!("a permanent refusal ({why}) should make the binding unavailable: {other:?}")
        }
    }
    assert_eq!(
        &stored_row(&rig.hosted.store, &rig.runtime_id).await,
        before,
        "the refused reload changed the stored row"
    );
    assert_the_registration_stands(rig).await;
}

/// A reload that did not replace the registration left it as it was: the
/// session still waits for a reload, on the registry it had.
async fn assert_the_registration_stands(rig: &Rig) {
    assert!(
        rig.hosted
            .machine
            .durability_reload_required(&rig.session_id)
            .await
            .is_some(),
        "the reload that failed left the session without its wait for a reload"
    );
    let registry = rig
        .hosted
        .machine
        .ops_lifecycle_registry(&rig.session_id)
        .await
        .expect("the session's operations registry");
    assert!(
        Arc::ptr_eq(&registry, &rig.registry),
        "the reload that failed replaced the registration"
    );
}

// A reload asked to keep an operation after the runtime's generation
// advanced keeps it and writes nothing of the registration it replaces: the
// new registration recovers from the stored row through its own handle and
// takes the kept operation's record in the process, so the stored row stays
// as it was until the new registration writes. Before, the reload wrote the
// replaced registration's sealed snapshot through that registration's
// handle, the store refused it, and every reload of a registration with an
// operation to keep failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_after_an_advance_keeps_its_operation_and_writes_nothing() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);
    let before = stored_row(store, &rig.runtime_id).await;
    assert_eq!(
        status_in(&before, &kept),
        None,
        "the row's premise: the kept operation stands in the process registry alone"
    );

    advance(store, &rig.runtime_id).await;
    let reloaded = reload(&rig, Some(request.clone())).await;
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "a reload asked to keep an operation after the generation advanced replaces the \
         registration"
    );
    assert_eq!(
        stored_row(store, &rig.runtime_id).await,
        before,
        "the reload wrote something of the registration it replaced"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_kept_running(&registry, &kept, &request);

    // The kept operation is the new registration's: its end is written
    // through the new registration's handle.
    end_operation(&registry, &kept)
        .await
        .expect("the new registration ends the kept operation");
    assert_eq!(
        status_in(&stored_row(store, &rig.runtime_id).await, &kept),
        Some(serde_json::to_value(OperationStatus::Completed).unwrap()),
        "the store holds the kept operation's end"
    );
}

// What the store holds stays the new registration's base. An end the store
// held before the advance is still an end after the reload, and an end the
// replaced registration was told after the advance, which the store
// refused, is in neither the stored row nor the new registration.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_after_an_advance_recovers_from_the_stored_row_plus_the_kept_operation() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let stored_end = a_running_operation(&rig.registry, &rig.session_id, "ended and stored");
    end_operation(&rig.registry, &stored_end)
        .await
        .expect("an end in the registration's own generation is written");
    let before = advance_and_read_row(store, &rig.runtime_id, &stored_end).await;
    let refused_end = a_running_operation(&rig.registry, &rig.session_id, "its end is refused");
    let (kept, request) = a_kept_operation(&rig);

    let ended = end_operation(&rig.registry, &refused_end).await;
    assert!(
        ended.is_err(),
        "the row's premise: an end told to the registration after the advance is refused: \
         {ended:?}"
    );
    let reloaded = reload(&rig, Some(request.clone())).await;
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "the reload replaces the registration"
    );

    assert_eq!(
        stored_row(store, &rig.runtime_id).await,
        before,
        "the reload wrote something of the registration it replaced"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_kept_running(&registry, &kept, &request);
    assert_eq!(
        operation_in(&registry, &stored_end).map(|held| held.status),
        Some(OperationStatus::Completed),
        "the end the store held is the new registration's too"
    );
    assert_eq!(
        operation_in(&registry, &refused_end).map(|held| held.status),
        None,
        "an operation the store never held came to the new registration with the kept one"
    );
}

// The reload itself recovers a scope nobody has recovered yet. The scope is
// poisoned and its writer holds the fence again; no call through the store
// has needed the scope since. The reload writes nothing through the
// replaced registration's handle, which recovers nothing, and the new
// registration's opening of a generation recovers the scope. Before, the
// sealed snapshot met the poison through that handle, the reload failed
// before it opened a generation, and so nothing ever recovered the scope.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_asked_on_a_scope_nobody_recovered_yet_recovers_it_and_keeps_its_operation() {
    let rig = rig_on(hosted_on(patient_host()).await).await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);
    poison_the_scope_and_bring_the_writer_back(&rig).await;

    let reloaded = reload(&rig, Some(request.clone())).await;
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "a reload asked while the scope waits for its recovery replaces the registration"
    );
    assert!(
        !store.refuses_runtime_until_reopen(&rig.runtime_id),
        "the reload left the scope refused"
    );
    assert_eq!(
        status_in(&stored_row(store, &rig.runtime_id).await, &kept),
        None,
        "the reload wrote the kept operation into the stored row"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_kept_running(&registry, &kept, &request);
    end_operation(&registry, &kept)
        .await
        .expect("the new registration ends the kept operation");
    assert_eq!(
        status_in(&stored_row(store, &rig.runtime_id).await, &kept),
        Some(serde_json::to_value(OperationStatus::Completed).unwrap()),
        "the store holds the kept operation's end"
    );
}

// The stored row holds the kept operation, running: a registry's write at
// the end of any of its operations stores every operation it holds, so an
// operation that was registered before another one ended is in the row. A
// reload after the runtime's generation advanced keeps it, and the stored
// row stays as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_after_an_advance_keeps_an_operation_the_stored_row_holds_running() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);
    let other = a_running_operation(&rig.registry, &rig.session_id, "ended before the advance");
    end_operation(&rig.registry, &other)
        .await
        .expect("an end in the registration's own generation is written");
    let before = advance_and_read_row(store, &rig.runtime_id, &other).await;
    assert_eq!(
        status_in(&before, &kept),
        Some(serde_json::to_value(OperationStatus::Running).unwrap()),
        "the row's premise: the stored row holds the kept operation, running"
    );

    let reloaded = reload(&rig, Some(request.clone())).await;
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "a reload asked to keep an operation the stored row holds replaces the registration"
    );
    assert_eq!(
        stored_row(store, &rig.runtime_id).await,
        before,
        "the reload wrote something of the registration it replaced"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_kept_running(&registry, &kept, &request);
}

// The stored row holds the kept operation as it stood at the row's last
// write, and the registration has taken it further since: the row was
// written while the operation was provisioning, and the registration started
// it afterwards, which writes nothing. The reload keeps the operation as the
// registration it replaces held it, running, as it does when that
// registration's sealed snapshot is stored; and it writes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_after_an_advance_keeps_its_operation_as_the_registration_held_it() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation_still_provisioning(&rig);
    let other = a_running_operation(&rig.registry, &rig.session_id, "ended before the advance");
    end_operation(&rig.registry, &other)
        .await
        .expect("an end in the registration's own generation is written");
    let before = advance_and_read_row(store, &rig.runtime_id, &other).await;
    rig.registry
        .provisioning_succeeded(&kept)
        .expect("the kept operation runs");
    assert_eq!(
        status_in(&before, &kept),
        Some(serde_json::to_value(OperationStatus::Provisioning).unwrap()),
        "the row's premise: the stored row holds the kept operation as it stood before it ran"
    );

    let reloaded = reload(&rig, Some(request.clone())).await;
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "the reload replaces the registration"
    );
    assert_eq!(
        stored_row(store, &rig.runtime_id).await,
        before,
        "the reload wrote something of the registration it replaced"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_kept_running(&registry, &kept, &request);
}

// A reload keeps an operation of the registration it replaces. An operation
// that registration does not hold is not adopted from the store: the stored
// row holds one under the asked id, running, with the asked kind and source,
// and the reload matches nothing, as it does when the sealed snapshot is
// stored and does not hold the operation. Nothing changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_after_an_advance_keeps_no_operation_its_registration_does_not_hold() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let absent = OperationId::new();
    let source = OperationSource::session_child(SessionId::new());
    let request = meerkat_core::OperationRetentionRequest::new(
        absent.clone(),
        OperationKind::BackgroundToolOp,
        source.clone(),
    );
    store_a_row_of_another_registry(&rig, None, |other| {
        register_under_the_kept_id(
            other,
            &rig.session_id,
            &absent,
            OperationKind::BackgroundToolOp,
            source,
        );
    })
    .await;
    let before = stored_row(store, &rig.runtime_id).await;
    assert_eq!(
        status_in(&before, &absent),
        Some(serde_json::to_value(OperationStatus::Running).unwrap()),
        "the row's premise: the store holds the asked operation, running"
    );

    advance(store, &rig.runtime_id).await;
    let reloaded = reload(&rig, Some(request)).await;
    match reloaded {
        Err(RuntimeDriverError::Internal(reason)) => assert!(
            reason.contains("did not match") && reason.contains(&absent.to_string()),
            "the reload does not say that its request matched nothing: {reason}"
        ),
        other => panic!(
            "a reload asked to keep an operation its registration does not hold answered \
             {other:?}"
        ),
    }
    assert_eq!(
        stored_row(store, &rig.runtime_id).await,
        before,
        "the reload that matched nothing changed the stored row"
    );
    assert_the_registration_stands(&rig).await;
}

// A reload asked while the scope is refused and its writer has stopped: no
// generation of the runtime can be opened, so the reload fails. What it
// answers is the store's refusal of that opening, inside an internal error:
// this failure is not typed, and the row asks only that it is one. It
// publishes nothing, and the registration keeps its registry with the
// operation running. Asked again once the writer holds its fence, the reload
// keeps the operation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_asked_while_the_writer_is_stopped_fails_and_the_next_keeps_its_operation() {
    let rig = rig_on(hosted_on(patient_host()).await).await;
    let (kept, request) = a_kept_operation(&rig);
    let held = rig.hosted.realm.fence();
    poison_the_scope(&rig).await;
    {
        let mut faults = rig.hosted.host.faults.lock().unwrap();
        faults.acquire_unavailable = u32::MAX;
        faults.renew_unavailable = 1;
    }
    tokio::time::timeout(STEP, async {
        while rig.hosted.realm.lease_is_live() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the writer stops once its renew is refused");

    let first = reload(&rig, Some(request.clone()))
        .await
        .map_err(LiveBridgeOutcomeBindingError::from);
    assert!(
        matches!(&first, Err(LiveBridgeOutcomeBindingError::Transient(_))),
        "the writer cannot open a generation yet, so the binding should be retried: {first:?}"
    );
    assert_the_registration_stands(&rig).await;
    assert_eq!(
        operation_in(&rig.registry, &kept).map(|held| held.status),
        Some(OperationStatus::Running),
        "the reload that failed changed the operation it was asked to keep"
    );

    rig.hosted.host.faults.lock().unwrap().acquire_unavailable = 0;
    the_writer_holds_its_fence_above(&rig, held).await;
    let second = reload(&rig, Some(request.clone())).await;
    assert_eq!(
        second.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "a reload asked once the writer holds its fence again replaces the registration"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_kept_running(&registry, &kept, &request);
}

// The store holds the kept operation ended (another registry's row, as a
// batch that landed after its answer was lost leaves it). The reload cannot
// keep it: it refuses, typed, naming the operation, and changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_cannot_keep_an_operation_the_store_holds_ended() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);
    let source = request.expected_source().clone();
    store_a_row_of_another_registry(&rig, None, |other| {
        register_under_the_kept_id(
            other,
            &rig.session_id,
            &kept,
            OperationKind::BackgroundToolOp,
            source,
        );
        other
            .complete_operation(
                &kept,
                OperationResult {
                    id: kept.clone(),
                    content: "ended in the store".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect("the other registry ends the operation");
    })
    .await;
    let before = stored_row(store, &rig.runtime_id).await;
    assert_eq!(
        status_in(&before, &kept),
        Some(serde_json::to_value(OperationStatus::Completed).unwrap()),
        "the row's premise: the store holds the kept operation ended"
    );

    advance(store, &rig.runtime_id).await;
    let reloaded = reload(&rig, Some(request)).await;
    assert_refused_naming_the_operation(
        &rig,
        reloaded,
        &kept,
        &before,
        ReloadOperationRefusal::Ended,
    )
    .await;
}

// After a reload refused for an operation the store holds ended, the same
// reload asked without the operation replaces the registration, and writes
// nothing of it. The new registration holds the operation as the store holds
// it, ended: an owner that tears the session down finds its operation there,
// terminal. It is not left at the reload: the replaced registration's
// registry, which held it running, records nothing for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_asked_again_without_the_ended_operation_replaces_the_registration() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);
    let source = request.expected_source().clone();
    store_a_row_of_another_registry(&rig, None, |other| {
        register_under_the_kept_id(
            other,
            &rig.session_id,
            &kept,
            OperationKind::BackgroundToolOp,
            source,
        );
        other
            .complete_operation(
                &kept,
                OperationResult {
                    id: kept.clone(),
                    content: "ended in the store".into(),
                    is_error: false,
                    duration_ms: 1,
                    tokens_used: 0,
                },
            )
            .expect("the other registry ends the operation");
    })
    .await;
    let before = stored_row(store, &rig.runtime_id).await;

    advance(store, &rig.runtime_id).await;
    let refused = reload(&rig, Some(request)).await;
    assert_refused_naming_the_operation(
        &rig,
        refused,
        &kept,
        &before,
        ReloadOperationRefusal::Ended,
    )
    .await;

    let reloaded = reload(&rig, None).await;
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "a reload asked again without the operation replaces the registration"
    );
    assert_eq!(
        stored_row(store, &rig.runtime_id).await,
        before,
        "the reload wrote something of the registration it replaced"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_eq!(
        operation_in(&registry, &kept).map(|held| held.status),
        Some(OperationStatus::Completed),
        "the new registration does not hold the operation as the store holds it, ended"
    );
    assert!(
        !left_at_the_reload(&rig.registry, &kept),
        "an operation the new registration holds, ended, is recorded as left at the reload"
    );
}

// The store holds an operation under the kept operation's id with another
// source: it is not the operation the reload was asked to keep. Refused,
// typed, naming the operation; nothing changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_cannot_keep_an_operation_the_store_holds_under_another_source() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);
    store_a_row_of_another_registry(&rig, None, |other| {
        register_under_the_kept_id(
            other,
            &rig.session_id,
            &kept,
            OperationKind::BackgroundToolOp,
            OperationSource::session_child(SessionId::new()),
        );
    })
    .await;
    let before = stored_row(store, &rig.runtime_id).await;
    assert_eq!(
        status_in(&before, &kept),
        Some(serde_json::to_value(OperationStatus::Running).unwrap()),
        "the row's premise: the store holds an operation under the kept operation's id"
    );

    advance(store, &rig.runtime_id).await;
    let reloaded = reload(&rig, Some(request)).await;
    assert_refused_naming_the_operation(
        &rig,
        reloaded,
        &kept,
        &before,
        ReloadOperationRefusal::AnotherKindOrSource,
    )
    .await;
}

// A durable operation can match the requested kind and child yet
// belong to another session. Checking after copying the held operation
// would erase the only evidence of the difference.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_cannot_keep_an_operation_the_store_holds_for_another_owner() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);
    store_a_row_of_another_registry(&rig, None, |other| {
        register_under_the_kept_id(
            other,
            &SessionId::new(),
            &kept,
            request.expected_kind(),
            request.expected_source().clone(),
        );
    })
    .await;
    let before = stored_row(store, &rig.runtime_id).await;
    advance(store, &rig.runtime_id).await;
    let reloaded = reload(&rig, Some(request)).await;
    assert_refused_naming_the_operation(
        &rig,
        reloaded,
        &kept,
        &before,
        ReloadOperationRefusal::AnotherOwner,
    )
    .await;
}

// The registration the reload replaces holds the asked id under another
// source than the request names, and the store holds nothing under it: what
// that registration hands over is not the operation the reload was asked to
// keep. Refused, typed, naming the operation; nothing changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_cannot_keep_what_its_registration_holds_under_another_source() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, _) = a_kept_operation(&rig);
    let asked = meerkat_core::OperationRetentionRequest::new(
        kept.clone(),
        OperationKind::BackgroundToolOp,
        OperationSource::session_child(SessionId::new()),
    );
    let before = stored_row(store, &rig.runtime_id).await;
    assert_eq!(
        status_in(&before, &kept),
        None,
        "the row's premise: the store holds nothing under the asked id"
    );

    advance(store, &rig.runtime_id).await;
    let reloaded = reload(&rig, Some(asked)).await;
    assert_refused_naming_the_operation(
        &rig,
        reloaded,
        &kept,
        &before,
        ReloadOperationRefusal::AnotherKindOrSource,
    )
    .await;
}

// The stored row is another registration's: it carries an epoch the
// replaced registration never had. The kept operation is not taken onto it.
// Refused, typed, naming the operation; nothing changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_cannot_keep_an_operation_on_a_stored_row_of_another_epoch() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);
    store_a_row_of_another_registry(&rig, Some(meerkat_core::RuntimeEpochId::new()), |_| {}).await;
    let before = stored_row(store, &rig.runtime_id).await;

    advance(store, &rig.runtime_id).await;
    let reloaded = reload(&rig, Some(request)).await;
    assert_refused_naming_the_operation(
        &rig,
        reloaded,
        &kept,
        &before,
        ReloadOperationRefusal::AnotherEpoch,
    )
    .await;
}

/// Whether `registry` records `id` as an operation that the reload of its
/// owner's registration left behind.
fn left_at_the_reload(registry: &RuntimeOpsLifecycleRegistry, id: &OperationId) -> bool {
    registry
        .operation_left_at_owner_reload(id)
        .expect("the registry answers whether a reload left the operation")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_reload_worker_start_leaves_no_operation_marked_as_left() {
    let rig = rig().await;
    let machine = &rig.hosted.machine;
    let (kept, request) = a_kept_operation(&rig);
    let unkept = a_running_operation(&rig.registry, &rig.session_id, "left only on retry");
    let original = machine
        .current_session_registration_witness(&rig.session_id)
        .await
        .expect("the original registration");

    machine
        .test_fail_next_reload_worker_start
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(
        reload(&rig, None).await,
        Err(RuntimeDriverError::Internal(reason))
            if reason == "injected reload persistence worker start failure"
    ));
    assert_eq!(
        machine
            .current_session_registration_witness(&rig.session_id)
            .await,
        Some(original)
    );
    assert!(!left_at_the_reload(&rig.registry, &kept));
    assert!(!left_at_the_reload(&rig.registry, &unkept));

    assert_eq!(
        reload(&rig, Some(request.clone())).await.expect("retry"),
        ReloadRequiredRegistrationDisposition::Discarded
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_kept_running(&registry, &kept, &request);
    assert!(!left_at_the_reload(&rig.registry, &kept));
    assert!(left_at_the_reload(&rig.registry, &unkept));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_keeping_an_operation_counts_its_changes_on_the_successor() {
    for advanced in [false, true] {
        let rig = rig().await;
        let (kept, request) = a_kept_operation_still_provisioning(&rig);
        if advanced {
            advance(&rig.hosted.store, &rig.runtime_id).await;
        }
        assert_eq!(
            reload(&rig, Some(request)).await.expect("reload"),
            ReloadRequiredRegistrationDisposition::Discarded
        );
        let registry = registry_after_the_reload(&rig).await;
        let counter = rig.hosted.machine.sessions.read().await[&rig.session_id]
            .quiescence
            .clone();
        let before = counter.load();
        registry.provisioning_succeeded(&kept).expect("start");
        assert!(
            counter.load() > before,
            "the kept operation started without advancing the session counter (advanced={advanced})"
        );
    }
}

// A reload asked without an operation of the registration it replaces, over
// a stored row of another registration: the registration in its place does
// not hold the operation, and nothing will continue or end it. The registry
// of the replaced registration, which whoever bound the operation still
// holds, records it as left at the reload once the new registration can be
// read, and still holds it as the registration left it. The refused reload
// before it replaced nothing and recorded nothing, and the new
// registration's registry records nothing: it never held the operation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_records_an_operation_it_leaves_on_the_registry_it_replaces() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);
    store_a_row_of_another_registry(&rig, Some(meerkat_core::RuntimeEpochId::new()), |_| {}).await;
    let before = stored_row(store, &rig.runtime_id).await;

    advance(store, &rig.runtime_id).await;
    let refused = reload(&rig, Some(request)).await;
    assert_refused_naming_the_operation(
        &rig,
        refused,
        &kept,
        &before,
        ReloadOperationRefusal::AnotherEpoch,
    )
    .await;
    assert!(
        !left_at_the_reload(&rig.registry, &kept),
        "a refused reload replaced nothing, and recorded an operation as left"
    );

    let reloaded = reload(&rig, None).await;
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "a reload asked without the operation replaces the registration over another \
         registration's row"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_eq!(
        operation_in(&registry, &kept).map(|held| held.status),
        None,
        "the row's premise: the new registration does not hold the operation"
    );
    assert_eq!(
        operation_in(&rig.registry, &kept).map(|held| held.status),
        Some(OperationStatus::Running),
        "the replaced registration's registry no longer holds the operation as it was left"
    );
    assert!(
        left_at_the_reload(&rig.registry, &kept),
        "the replaced registration's registry does not record the operation the reload left"
    );
    assert!(
        !left_at_the_reload(&registry, &kept),
        "the new registration's registry records an operation it never held as left"
    );
}

// The record is per operation. A reload that keeps the operation it was
// asked to keep, after an advance, takes that operation alone from the
// registration it replaces: the new registration holds it, running, and the
// replaced registration's registry records nothing for it. A second running
// operation, which the store never held and the reload was not asked to
// keep, does not come to the new registration: it is recorded as left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_records_no_operation_it_keeps_as_left() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let unkept = a_running_operation(&rig.registry, &rig.session_id, "not asked to be kept");
    let (kept, request) = a_kept_operation(&rig);

    advance(store, &rig.runtime_id).await;
    let reloaded = reload(&rig, Some(request.clone())).await;
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "the reload replaces the registration"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_kept_running(&registry, &kept, &request);
    assert_eq!(
        operation_in(&registry, &unkept).map(|held| held.status),
        None,
        "the row's premise: the new registration does not hold the other operation"
    );
    assert!(
        !left_at_the_reload(&rig.registry, &kept),
        "an operation the reload kept is recorded as left"
    );
    assert!(
        left_at_the_reload(&rig.registry, &unkept),
        "an operation the new registration does not hold is not recorded as left"
    );
}

// A reload asked to keep an operation that has ended in the registration it
// replaces, with no advance: the sealed snapshot is written as before and
// holds the operation ended, and the reload refuses, typed, naming the
// operation. Before, this answered an internal error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_cannot_keep_an_operation_its_own_registration_ended() {
    let rig = rig().await;
    let (kept, request) = a_kept_operation(&rig);
    end_operation(&rig.registry, &kept)
        .await
        .expect("the registration ends the operation");

    let reloaded = reload(&rig, Some(request)).await;
    match reloaded {
        Err(RuntimeDriverError::ReloadOperationNotKept {
            session_id,
            operation_id,
            refusal,
        }) => {
            assert_eq!(
                (&session_id, &operation_id, refusal),
                (&rig.session_id, &kept, ReloadOperationRefusal::Ended),
                "the refusal does not name the session and the ended operation"
            );
        }
        other => panic!(
            "a reload asked to keep an ended operation answered {other:?}, not the typed refusal"
        ),
    }
}

/// A persistent machine over `store`, which keeps no writer generations,
/// with one session registered with a runtime loop.
async fn rig_without_generations(
    store: Arc<dyn RuntimeStore>,
) -> (
    Arc<MeerkatMachine>,
    SessionId,
    LogicalRuntimeId,
    Arc<RuntimeOpsLifecycleRegistry>,
) {
    let machine = Arc::new(
        MeerkatMachine::persistent(store, Arc::new(meerkat_store::MemoryBlobStore::new()))
            .expect("persistent machine"),
    );
    let session_id = SessionId::new();
    machine
        .register_session_with_executor(session_id.clone(), Box::new(IdleExecutor))
        .await
        .expect("register a session with a runtime loop");
    let registry = machine
        .ops_lifecycle_registry(&session_id)
        .await
        .expect("the session's operations registry");
    let runtime_id = LogicalRuntimeId::for_session(&session_id);
    (machine, session_id, runtime_id, registry)
}

/// On a store whose handle still writes, a reload asked to keep an operation
/// writes the sealed snapshot as it always did: the stored row holds the
/// kept operation after the reload, and the new registration holds it,
/// running.
async fn a_reload_writes_its_sealed_snapshot_where_the_handle_still_writes(
    store: Arc<dyn RuntimeStore>,
) {
    let (machine, session_id, runtime_id, registry) =
        rig_without_generations(Arc::clone(&store)).await;
    let kept = OperationId::new();
    let child_session_id = SessionId::new();
    let source = OperationSource::session_child(child_session_id.clone());
    registry
        .register_operation(OperationSpec {
            id: kept.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: session_id.clone(),
            display_name: "the operation a reload is asked to keep".into(),
            source_label: "writer_generation_tests".into(),
            operation_source: Some(source.clone()),
            child_session_id: Some(child_session_id),
            expect_peer_channel: false,
        })
        .expect("the kept operation registers");
    registry
        .provisioning_succeeded(&kept)
        .expect("the kept operation runs");
    let request = meerkat_core::OperationRetentionRequest::new(
        kept.clone(),
        OperationKind::BackgroundToolOp,
        source,
    );
    let stored = |row: Option<crate::ops_lifecycle::PersistedOpsSnapshot>| {
        let row = serde_json::to_value(row.expect("the runtime has an operations row"))
            .expect("the operations row serializes");
        status_in(&row, &kept)
    };
    assert_eq!(
        stored(
            store
                .load_ops_lifecycle(&runtime_id)
                .await
                .expect("the store reads the operations row")
        ),
        None,
        "the row's premise: the kept operation stands in the process registry alone"
    );

    let _ = machine
        .force_session_durability_reload_required_for_test(&session_id)
        .await;
    let witness = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("exact registration");
    let reloaded = tokio::time::timeout(
        STEP,
        machine.recover_or_discard_reload_required_registration_with_operation_if_current(
            &witness,
            Some(request.clone()),
        ),
    )
    .await
    .expect("the reload answers");
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "a reload asked to keep an operation replaces the registration"
    );

    assert_eq!(
        stored(
            store
                .load_ops_lifecycle(&runtime_id)
                .await
                .expect("the store reads the operations row")
        ),
        Some(serde_json::to_value(OperationStatus::Running).unwrap()),
        "the reload's sealed snapshot is in the store, as before"
    );
    let after = machine
        .ops_lifecycle_registry(&session_id)
        .await
        .expect("the new registration's operations registry");
    assert_kept_running(&after, &kept, &request);
}

// A store that keeps no generations: the in-memory store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_on_the_in_memory_store_writes_its_sealed_snapshot_as_before() {
    a_reload_writes_its_sealed_snapshot_where_the_handle_still_writes(Arc::new(
        crate::store::InMemoryRuntimeStore::new(),
    ))
    .await;
}

// A store that keeps no generations: the SQLite store.
#[cfg(feature = "sqlite-store")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_on_the_sqlite_store_writes_its_sealed_snapshot_as_before() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    a_reload_writes_its_sealed_snapshot_where_the_handle_still_writes(Arc::new(
        crate::store::SqliteRuntimeStore::new(dir.path().join("runtime.sqlite3"))
            .expect("SQLite runtime store"),
    ))
    .await;
}

// The host store adapter while the registration's generation stands: its
// handle still writes, and the reload writes its sealed snapshot through
// it, as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reload_in_the_registrations_own_generation_writes_its_sealed_snapshot_as_before() {
    let rig = rig().await;
    let store = &rig.hosted.store;
    let (kept, request) = a_kept_operation(&rig);

    let reloaded = reload(&rig, Some(request.clone())).await;
    assert_eq!(
        reloaded.ok(),
        Some(ReloadRequiredRegistrationDisposition::Discarded),
        "a reload asked to keep an operation replaces the registration"
    );
    assert_eq!(
        status_in(&stored_row(store, &rig.runtime_id).await, &kept),
        Some(serde_json::to_value(OperationStatus::Running).unwrap()),
        "the reload's sealed snapshot is in the store, as before"
    );
    let registry = registry_after_the_reload(&rig).await;
    assert_kept_running(&registry, &kept, &request);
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
