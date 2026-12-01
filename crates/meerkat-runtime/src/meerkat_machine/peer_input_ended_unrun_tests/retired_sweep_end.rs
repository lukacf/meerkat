//! The retired sweep is an end of a session for a marked record.
//!
//! A retire of a runtime whose loop is attached sweeps nothing: the loop
//! keeps its drain and the run in flight goes on. A run cancelled after the
//! retire abandons the input a committed round of it had applied, for the
//! reason `Cancelled`, and the record is marked: the reason does not say
//! that the session ended. `MeerkatMachine::abandon_retired_pending_inputs`
//! then sweeps the retired runtime's inputs. The driver reports that end for
//! every mark, the marked record becomes the owed unfinished answer, and the
//! sweep sends what it made owed, through the runtime the session's drain
//! serves.
//!
//! The sweep's pass is owed where its durable commit lands and is the
//! sweep's own: it runs whatever the steps after that commit answer and
//! whether or not the sweep's caller is still there (the rows in
//! `pass_owned_by_the_end` and `failing_ends`). A sweep whose commit does
//! not land runs no pass and sends nothing. A sweep that is refused before
//! it starts (the runtime is not retired, its registration is gone, or the
//! session is degraded) ends no input; that is stated from the source
//! alone, and the `unanswered_ends` module lists it.

use super::session_ends::record_left;
use super::*;

/// Executor whose apply reports the run it was started for and the inputs
/// that run took, waits to be released, and then ends as a cancelled run.
pub(super) struct CancelledWhenReleased {
    pub(super) started: crate::tokio::sync::mpsc::UnboundedSender<(RunId, Vec<InputId>)>,
    pub(super) release: Arc<crate::tokio::sync::Semaphore>,
}

#[async_trait::async_trait]
impl CoreExecutor for CancelledWhenReleased {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let _ = self
            .started
            .send((run_id, primitive.contributing_input_ids().to_vec()));
        let _released = self.release.acquire().await;
        Err(CoreExecutorError::Cancelled)
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// A RETIRE, THEN AN INTERRUPT, THEN THE RETIRED SWEEP. A run of the
/// session's loop takes the peer input and a committed round applies it. The
/// runtime is retired while that run is in flight: the retire sweeps nothing
/// and owes nothing. The run is then cancelled: the record stands, marked,
/// and nothing is sent. The retired sweep finds no input left to abandon and
/// still ends the session for the mark: the record is answered there, once,
/// as unfinished, to the peer the input came from.
#[tokio::test]
async fn an_input_interrupted_after_a_retire_is_answered_once_by_the_retired_sweep() {
    for kind in [Kind::Request, Kind::Message] {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let session_id = SessionId::new();
        let (started, mut starts) = crate::tokio::sync::mpsc::unbounded_channel();
        let release = Arc::new(crate::tokio::sync::Semaphore::new(0));
        machine
            .register_session_with_executor(
                session_id.clone(),
                Box::new(CancelledWhenReleased {
                    started,
                    release: Arc::clone(&release),
                }),
            )
            .await
            .expect("register the session with its executor");
        let handle = peer_handle(&machine, &session_id).await;
        let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
        let authority = authority_of(&machine, &session_id).await;
        let interaction = PeerCorrelationId::new();
        let sender = PeerId::new();
        let (input_id, _waiter) =
            admit(&machine, &session_id, &handle, kind, interaction, sender).await;
        let (run_id, taken) = tokio::time::timeout(BOUND, starts.recv())
            .await
            .expect("a run takes the input")
            .expect("the executor reports its run");
        assert_eq!(taken, vec![input_id.clone()], "{kind:?}: the run's inputs");
        {
            let driver = driver_of(&machine, &session_id).await;
            let mut guard = tokio::time::timeout(BOUND, driver.lock())
                .await
                .expect("the driver is free while the run is in flight");
            match &mut *guard {
                crate::meerkat_machine::DriverEntry::Ephemeral(driver) => driver
                    .apply_input(&input_id, &run_id)
                    .expect("a committed round applies the input"),
                _ => panic!("expected the ephemeral driver"),
            }
        }
        let state = || {
            (
                handle.end_answer_owed(interaction),
                is_marked(&authority, interaction),
                record_left(&handle, kind, interaction),
                runtime.sent(),
            )
        };

        let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
        let retired = crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
            .await
            .expect("retire");
        assert_eq!(
            (retired.inputs_abandoned, state()),
            (0, (None, false, true, Vec::new())),
            "{kind:?} at the retire: (inputs it abandoned, (an answer owed, marked, the record \
             left, answers sent))"
        );

        release.add_permits(1);
        tokio::time::timeout(BOUND, async {
            while !is_marked(&authority, interaction) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "{kind:?}: the cancelled run did not mark the record; state {:?}",
                state()
            )
        });
        assert_eq!(
            state(),
            (None, true, true, Vec::new()),
            "{kind:?} at the interrupt, after the retire: (an answer owed, marked, the record \
             left, answers sent)"
        );

        let swept = tokio::time::timeout(
            BOUND,
            machine.abandon_retired_pending_inputs(&session_id, "retired cleanup"),
        )
        .await
        .expect("the retired sweep returns")
        .map_err(|error| error.to_string());
        assert_eq!(
            (swept, state()),
            (
                Ok(0),
                (
                    None,
                    false,
                    false,
                    vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
                ),
            ),
            "{kind:?} at the retired sweep: (inputs it abandoned, (still owed, marked, the \
             record left, answers sent))"
        );
    }
}
