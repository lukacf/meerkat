//! A peer input through a run that a store fence gap suspended, and through
//! the run that resumes it.
//!
//! A store fence gap suspends a run in the process: the run stops being
//! current and stands marked resumable, its inputs keep their run, and the
//! same registration resumes it once the fence is restored. No restart is
//! in between, so the machine's records of the peers stand through it.
//! These rows hold a peer input's record and its answer through that:
//!
//! - the suspension is no end: nothing is owed, nothing is sent and the
//!   peer's record stands, and so through the resume
//!   ([`a_peer_input_whose_run_a_store_fence_gap_suspends_is_owed_nothing_and_keeps_its_record`]);
//! - a run suspended before a round of it committed starts again from its
//!   inputs, as an ordinary run: when it then fails, its input goes back to
//!   its lane with the attempt counted, which is no end either, and the
//!   session's next end answers it as unfinished
//!   (the same row);
//! - a run suspended after a round of it committed resumes from its tail:
//!   when it then fails the runtime settles it in the process and its
//!   inputs end with it. One the run had only staged is owed the unfinished
//!   answer at once, and nothing sends it then; one a committed round had
//!   applied keeps its record, marked. Either is sent at the session's next
//!   end, once
//!   ([`a_peer_input_of_a_resumed_run_that_fails_is_answered_as_unfinished_at_the_sessions_next_end`]).
//!
//! The rows drive the machine's own steps, the ones the runtime loop calls
//! (suspend for a fence gap, begin the resumed run, fail it with the
//! disposition the loop chooses for that dispatch), on a store-backed
//! session with no executor. They do not run the loop: the fence itself,
//! the wait for it and the answer the suspension gives the inputs' waiters
//! are the loop's and have their own rows.

use super::*;

/// A store-backed machine with one idle session on it.
async fn store_backed_session() -> (
    Arc<MeerkatMachine>,
    SessionId,
    Arc<dyn PeerInteractionHandle>,
) {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine = Arc::new(
        MeerkatMachine::persistent_without_blobs(store as Arc<dyn crate::store::RuntimeStore>)
            .expect("a store-backed machine"),
    );
    let (session_id, handle) = idle_session(&machine).await;
    (machine, session_id, handle)
}

/// A committed round of `run_id` applies `input_id`.
async fn apply_in_a_committed_round(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    input_id: &InputId,
    run_id: &RunId,
) {
    let driver = driver_of(machine, session_id).await;
    let mut guard = driver.lock().await;
    match &mut *guard {
        crate::meerkat_machine::DriverEntry::Ephemeral(driver) => driver
            .apply_input(input_id, run_id)
            .expect("a committed round applies the input"),
        crate::meerkat_machine::DriverEntry::Persistent(driver) => driver
            .apply_input(input_id, run_id)
            .expect("a committed round applies the input"),
    }
}

/// Suspend the session's current run for a store fence gap, as the runtime
/// loop does when the executor answers a suspension outside an unregister.
async fn suspend_for_a_fence_gap(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    run_id: &RunId,
) -> bool {
    let driver = driver_of(machine, session_id).await;
    let mut guard = driver.lock().await;
    let durable_session = matches!(&*guard, crate::meerkat_machine::DriverEntry::Persistent(_));
    crate::meerkat_machine::driver::machine_suspend_run_for_stop(
        &mut guard,
        run_id,
        durable_session,
        crate::meerkat_machine::dsl::RunSuspensionCause::FenceGap,
    )
    .expect("the suspension is judged")
}

/// Begin the marked run again, as the runtime loop does once the store's
/// fence is restored: the inputs the resumed run names.
async fn resume(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    run_id: &RunId,
) -> Result<Vec<InputId>, String> {
    let driver = driver_of(machine, session_id).await;
    let mut guard = driver.lock().await;
    match crate::meerkat_machine::driver::machine_begin_resumed_run(&mut guard, run_id) {
        Ok(crate::meerkat_machine::driver::ResumedRunStart::Started { input_ids }) => Ok(input_ids),
        Ok(other) => Err(format!("{other:?}")),
        Err(error) => Err(error.to_string()),
    }
}

/// Fail the session's current run as the runtime loop does for an ordinary
/// apply failure, with the disposition it chooses for that dispatch.
async fn fail(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    run_id: &RunId,
    disposition: crate::meerkat_machine::FailedRunContributorDisposition,
) -> Result<(), String> {
    crate::meerkat_machine::fail_runtime_loop_run(
        &driver_of(machine, session_id).await,
        run_id.clone(),
        meerkat_core::lifecycle::core_executor::CoreApplyFailureCause::executor_internal(
            "ordinary apply failure",
        ),
        disposition,
    )
    .await
    .map_err(|error| format!("{error:?}"))
}

/// What the machine and the store hold for the message, and what was sent.
struct Reading {
    stored: String,
    owed: Option<OwedPeerEndAnswer>,
    marked: bool,
    sender_on_record: Option<PeerId>,
    sent: Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>,
}

impl Reading {
    #[allow(clippy::type_complexity)]
    fn into_tuple(
        self,
    ) -> (
        String,
        Option<OwedPeerEndAnswer>,
        bool,
        Option<PeerId>,
        Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>,
    ) {
        (
            self.stored,
            self.owed,
            self.marked,
            self.sender_on_record,
            self.sent,
        )
    }
}

struct Row {
    machine: Arc<MeerkatMachine>,
    session_id: SessionId,
    handle: Arc<dyn PeerInteractionHandle>,
    runtime: Arc<RecordingAnswers>,
    authority: Arc<std::sync::Mutex<crate::meerkat_machine::dsl::MeerkatMachineAuthority>>,
    message: PeerCorrelationId,
    sender: PeerId,
    input_id: InputId,
}

impl Row {
    /// A store-backed session that accepted one plain peer message.
    async fn with_a_queued_message() -> Self {
        let (machine, session_id, handle) = store_backed_session().await;
        let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
        let authority = authority_of(&machine, &session_id).await;
        let message = PeerCorrelationId::new();
        let sender = PeerId::new();
        let (input_id, _waiter) = admit(
            &machine,
            &session_id,
            &handle,
            Kind::Message,
            message,
            sender,
        )
        .await;
        Self {
            machine,
            session_id,
            handle,
            runtime,
            authority,
            message,
            sender,
            input_id,
        }
    }

    async fn reading(&self) -> Reading {
        Reading {
            stored: stored(&self.machine, &self.session_id, &self.input_id).await,
            owed: self.handle.end_answer_owed(self.message),
            marked: is_marked(&self.authority, self.message),
            sender_on_record: self.handle.inbound_message_sender(self.message),
            sent: self.runtime.sent(),
        }
    }

    async fn retire(&self) -> String {
        let runtime_id = MeerkatMachine::logical_runtime_id(&self.session_id);
        crate::traits::RuntimeControlPlane::retire(self.machine.as_ref(), &runtime_id)
            .await
            .map(|report| format!("retired, {} abandoned", report.inputs_abandoned))
            .unwrap_or_else(|error| format!("retire failed: {error}"))
    }
}

/// SUSPENDED BY A STORE FENCE GAP, RESUMED, THEN FAILED BEFORE ANY ROUND
/// COMMITTED. A run takes a plain peer message and a store fence gap
/// suspends it before a round of it committed.
///
/// - The suspension is no end: nothing is owed, nothing is sent, and the
///   sender's record stands. The message keeps its run.
/// - The same registration begins the run again, naming that message: still
///   nothing is owed.
/// - The run has no tail, so it starts again from its inputs as an ordinary
///   run, and its failure is replayed as an ordinary run's: the message
///   goes back to its lane with the attempt counted. That is no end.
/// - The retire that follows ends it: the message had been taken up, so the
///   answer is the unfinished one, sent once.
#[tokio::test]
async fn a_peer_input_whose_run_a_store_fence_gap_suspends_is_owed_nothing_and_keeps_its_record() {
    let row = Row::with_a_queued_message().await;
    let run_id = take_into_a_run(&row.machine, &row.session_id).await;

    assert!(
        suspend_for_a_fence_gap(&row.machine, &row.session_id, &run_id).await,
        "the machine suspends the run for the fence gap"
    );
    assert_eq!(
        row.reading().await.into_tuple(),
        (
            "Staged, attempts 1, run on record true".to_string(),
            None,
            false,
            Some(row.sender),
            Vec::new(),
        ),
        "at the suspension: (the stored input, the answer owed, marked, the sender on record, \
         answers sent)"
    );

    assert_eq!(
        resume(&row.machine, &row.session_id, &run_id).await,
        Ok(vec![row.input_id.clone()]),
        "the resumed run names the message"
    );
    assert_eq!(
        row.reading().await.into_tuple(),
        (
            "Staged, attempts 1, run on record true".to_string(),
            None,
            false,
            Some(row.sender),
            Vec::new(),
        ),
        "at the resume: (the stored input, the answer owed, marked, the sender on record, \
         answers sent)"
    );

    assert_eq!(
        fail(
            &row.machine,
            &row.session_id,
            &run_id,
            crate::meerkat_machine::FailedRunContributorDisposition::Replayed,
        )
        .await,
        Ok(()),
        "the run that started again from its inputs fails as an ordinary run"
    );
    assert_eq!(
        row.reading().await.into_tuple(),
        (
            "Queued, attempts 1, run on record false".to_string(),
            None,
            false,
            Some(row.sender),
            Vec::new(),
        ),
        "after the failure: (the stored input, the answer owed, marked, the sender on record, \
         answers sent)"
    );

    assert_eq!(
        (row.retire().await, row.reading().await.into_tuple()),
        (
            "retired, 1 abandoned".to_string(),
            (
                "Abandoned, attempts 1, run on record false".to_string(),
                None,
                false,
                None,
                vec![(
                    row.message,
                    row.sender,
                    PeerInputEndOutcome::EndedUnfinished
                )],
            ),
        ),
        "at the retire: (the retire's answer, (the stored input, the answer owed, marked, the \
         sender on record, answers sent))"
    );
}

/// A RESUMED RUN THAT FAILS. A run takes a plain peer message; a store
/// fence gap suspends it after a round of it committed, so the run resumes
/// from its tail, and it then fails. The runtime settles such a run in the
/// process: its inputs end with it. That is no end of the session.
///
/// - A message the run had only staged is owed the unfinished answer at
///   once. Nothing sends it then: its delivery's waiter was answered at the
///   suspension, and a settlement runs no pass.
/// - A message a committed round had applied keeps its record, marked: the
///   session can still act on it, and nothing is owed yet.
/// - The retire that follows is the session's next end: either is sent
///   there, once, as unfinished.
#[tokio::test]
async fn a_peer_input_of_a_resumed_run_that_fails_is_answered_as_unfinished_at_the_sessions_next_end()
 {
    for applied in [false, true] {
        let row = Row::with_a_queued_message().await;
        let run_id = take_into_a_run(&row.machine, &row.session_id).await;
        if applied {
            apply_in_a_committed_round(&row.machine, &row.session_id, &row.input_id, &run_id).await;
        }
        assert!(
            suspend_for_a_fence_gap(&row.machine, &row.session_id, &run_id).await,
            "applied {applied}: the machine suspends the run for the fence gap"
        );
        assert_eq!(
            resume(&row.machine, &row.session_id, &run_id).await,
            Ok(vec![row.input_id.clone()]),
            "applied {applied}: the resumed run names the message"
        );
        assert_eq!(
            fail(
                &row.machine,
                &row.session_id,
                &run_id,
                crate::meerkat_machine::FailedRunContributorDisposition::EndedWithResumedRun,
            )
            .await,
            Ok(()),
            "applied {applied}: the failed resumed run is settled in the process"
        );
        assert_eq!(
            row.reading().await.into_tuple(),
            if applied {
                (
                    "Abandoned, attempts 1, run on record true".to_string(),
                    None,
                    true,
                    Some(row.sender),
                    Vec::new(),
                )
            } else {
                (
                    "Abandoned, attempts 1, run on record true".to_string(),
                    unfinished(row.sender),
                    false,
                    None,
                    Vec::new(),
                )
            },
            "applied {applied}, at the settlement: (the stored input, the answer owed, marked, \
             the sender on record, answers sent)"
        );

        let retired = row.retire().await;
        let (_stored, owed, marked, sender_on_record, sent) = row.reading().await.into_tuple();
        assert_eq!(
            (retired, owed, marked, sender_on_record, sent),
            (
                "retired, 0 abandoned".to_string(),
                None,
                false,
                None,
                vec![(
                    row.message,
                    row.sender,
                    PeerInputEndOutcome::EndedUnfinished
                )],
            ),
            "applied {applied}, at the retire: (the retire's answer, the answer owed, marked, the \
             sender on record, answers sent)"
        );
    }
}
