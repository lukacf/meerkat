//! The reload of a durability-degraded registration is not refused for an
//! executor stop that has ended.
//!
//! An executor stop runs under a cleanup coordinator that the registration
//! keeps after the stop has ended, as the record of its result. The reload's
//! admission refuses a registration whose teardown is still in flight. A stop
//! whose result is published is not in flight: its worker has ended, and what
//! it left behind is what the reload's discard claims. A stop whose record
//! the store failed leaves the registration requiring a reload, and that
//! reload is the one thing that makes the session usable again in this
//! process, so it must not be refused for the stop that asked for it.
//!
//! A stop that has not ended still refuses the reload: the last row holds
//! that side.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::time::Duration;

use meerkat_core::lifecycle::RunId;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;
use tokio::sync::Notify;

/// How long a stop or a reload may take to answer.
const ANSWER_BOUND: Duration = Duration::from_secs(30);

/// A persistent machine over a store the row keeps, so that it can make one
/// of the store's writes fail.
fn persistent_machine_over(store: &Arc<crate::store::InMemoryRuntimeStore>) -> Arc<MeerkatMachine> {
    Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(store) as Arc<dyn crate::store::RuntimeStore>,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("persistent machine"),
    )
}

fn run_start_output(run_id: RunId, primitive: &RunPrimitive) -> CoreApplyOutput {
    CoreApplyOutput::with_untyped_snapshot(
        RunBoundaryReceiptDraft {
            run_id,
            boundary: RunApplyBoundary::RunStart,
            contributing_input_ids: primitive.contributing_input_ids().to_vec(),
            conversation_digest: None,
            message_count: 0,
        },
        None,
        None,
    )
}

/// Gives the session a runtime loop and finishes every run at once.
struct IdleExecutor;

#[async_trait::async_trait]
impl CoreExecutor for IdleExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        Ok(run_start_output(run_id, &primitive))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// Holds its stop inside the executor until the row releases it.
struct HeldStopExecutor {
    stop_entered: Arc<Notify>,
    release_stop: Arc<Notify>,
}

#[async_trait::async_trait]
impl CoreExecutor for HeldStopExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        Ok(run_start_output(run_id, &primitive))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        self.stop_entered.notify_one();
        self.release_stop.notified().await;
        Ok(())
    }
}

async fn registration_of(
    machine: &MeerkatMachine,
    session_id: &SessionId,
) -> RuntimeSessionRegistrationWitness {
    machine
        .current_session_registration_witness(session_id)
        .await
        .expect("the session is registered")
}

async fn reload(
    machine: &MeerkatMachine,
    registration: &RuntimeSessionRegistrationWitness,
) -> Result<ReloadRequiredRegistrationDisposition, RuntimeDriverError> {
    tokio::time::timeout(
        ANSWER_BOUND,
        machine.recover_or_discard_reload_required_registration_if_current(registration),
    )
    .await
    .expect("the reload answers")
}

/// The stop of `session_id` whose record the store fails: it answers the
/// reload refusal and leaves the registration requiring a reload.
async fn stop_whose_record_fails(
    machine: &MeerkatMachine,
    store: &crate::store::InMemoryRuntimeStore,
    session_id: &SessionId,
) {
    store.fail_next_machine_lifecycle_commit();
    let stopped = tokio::time::timeout(
        ANSWER_BOUND,
        machine.stop_runtime_executor(session_id, "a stop whose record the store fails"),
    )
    .await
    .expect("the stop answers");
    assert!(
        matches!(
            stopped,
            Err(RuntimeDriverError::RecoveryRepairBlocked { .. })
        ),
        "premise: a stop whose record fails answers the reload refusal, not {stopped:?}"
    );
    assert!(
        machine
            .durability_reload_required(session_id)
            .await
            .is_some(),
        "premise: the failed record leaves the registration requiring a reload"
    );
}

/// The reload replaced `before` and the session's registration is ready.
async fn assert_reloaded(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    before: &RuntimeSessionRegistrationWitness,
    reloaded: Result<ReloadRequiredRegistrationDisposition, RuntimeDriverError>,
) {
    assert!(
        matches!(
            reloaded,
            Ok(ReloadRequiredRegistrationDisposition::Discarded)
        ),
        "the reload is taken and replaces the registration: {reloaded:?}"
    );
    let successor = registration_of(machine, session_id).await;
    assert_ne!(&successor, before, "the reload replaced the registration");
    assert!(
        machine
            .durability_reload_required(session_id)
            .await
            .is_none(),
        "the registration the reload put in place requires no reload"
    );
}

/// A session with no runtime loop: the store fails the record of its stop,
/// and the reload that failure asks for is taken.
#[tokio::test]
async fn a_stop_whose_record_failed_does_not_refuse_the_reload_it_asks_for() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(&store);
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register a persistent session");
    let registration = registration_of(&machine, &session_id).await;

    stop_whose_record_fails(&machine, &store, &session_id).await;

    let reloaded = reload(&machine, &registration).await;
    assert_reloaded(&machine, &session_id, &registration, reloaded).await;
}

/// The same with a runtime loop attached: the failed stop leaves the loop's
/// executor for the reload's discard, which claims it and joins the loop.
#[tokio::test]
async fn a_stop_whose_record_failed_with_a_runtime_loop_does_not_refuse_the_reload() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(&store);
    let session_id = SessionId::new();
    machine
        .register_session_with_executor(session_id.clone(), Box::new(IdleExecutor))
        .await
        .expect("register a session with a runtime loop");
    let registration = registration_of(&machine, &session_id).await;

    stop_whose_record_fails(&machine, &store, &session_id).await;

    let reloaded = reload(&machine, &registration).await;
    assert_reloaded(&machine, &session_id, &registration, reloaded).await;
}

/// A stop that was recorded, on a registration that requires a reload
/// afterwards: the ended stop does not refuse that reload either. The
/// machine's test seam marks the registration, as a later failed write would.
#[tokio::test]
async fn a_recorded_stop_does_not_refuse_a_later_reload() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(&store);
    let session_id = SessionId::new();
    machine
        .register_session_with_executor(session_id.clone(), Box::new(IdleExecutor))
        .await
        .expect("register a session with a runtime loop");
    let registration = registration_of(&machine, &session_id).await;

    tokio::time::timeout(
        ANSWER_BOUND,
        machine.stop_runtime_executor(&session_id, "a stop the store records"),
    )
    .await
    .expect("the stop answers")
    .expect("premise: the stop is recorded");
    assert!(
        machine
            .force_session_durability_reload_required_for_test(&session_id)
            .await,
        "the fixture marks the stopped registration as requiring a reload"
    );

    let reloaded = reload(&machine, &registration).await;
    assert_reloaded(&machine, &session_id, &registration, reloaded).await;
}

/// The side that stays: while a stop has not ended, the reload is refused and
/// the registration stays as it is. Once that stop has ended, the reload is
/// taken.
#[tokio::test]
async fn a_stop_that_has_not_ended_still_refuses_the_reload() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = persistent_machine_over(&store);
    let session_id = SessionId::new();
    let stop_entered = Arc::new(Notify::new());
    let release_stop = Arc::new(Notify::new());
    machine
        .register_session_with_executor(
            session_id.clone(),
            Box::new(HeldStopExecutor {
                stop_entered: Arc::clone(&stop_entered),
                release_stop: Arc::clone(&release_stop),
            }),
        )
        .await
        .expect("register a session with a runtime loop");
    let registration = registration_of(&machine, &session_id).await;

    let stop = tokio::spawn({
        let machine = Arc::clone(&machine);
        let session_id = session_id.clone();
        async move {
            machine
                .stop_runtime_executor(&session_id, "a stop the executor holds")
                .await
        }
    });
    tokio::time::timeout(ANSWER_BOUND, stop_entered.notified())
        .await
        .expect("the stop reaches the executor");
    assert!(
        machine
            .force_session_durability_reload_required_for_test(&session_id)
            .await,
        "the fixture marks the registration while its stop is in flight"
    );

    let refused = reload(&machine, &registration).await;
    assert!(
        matches!(
            refused,
            Err(RuntimeDriverError::RecoveryRepairBlocked { .. })
        ),
        "a stop in flight refuses the reload: {refused:?}"
    );
    assert!(!stop.is_finished(), "the stop is still in flight");
    assert_eq!(
        registration_of(&machine, &session_id).await,
        registration,
        "the refused reload left the registration in place"
    );
    assert!(
        machine
            .durability_reload_required(&session_id)
            .await
            .is_some(),
        "the registration still requires its reload"
    );

    release_stop.notify_one();
    let stopped = tokio::time::timeout(ANSWER_BOUND, stop)
        .await
        .expect("the released stop ends")
        .expect("the stop task completes");
    let reloaded = reload(&machine, &registration).await;
    assert!(
        matches!(
            reloaded,
            Ok(ReloadRequiredRegistrationDisposition::Discarded)
        ),
        "once the stop has ended (it answered {stopped:?}) the reload is taken: {reloaded:?}"
    );
    assert!(
        machine
            .durability_reload_required(&session_id)
            .await
            .is_none(),
        "the registration the reload put in place requires no reload"
    );
}
