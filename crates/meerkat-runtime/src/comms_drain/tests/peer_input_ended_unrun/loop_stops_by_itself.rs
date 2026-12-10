//! A loop that stops by itself, and the watcher's path.
//!
//! No caller ends this session. Its executor answers a run with "this
//! session requires teardown", so the runtime loop exits by itself, and the
//! loop's own teardown watcher starts the registration's unregister. That
//! teardown is an end of the session like one a caller asks for: it ends
//! what a run held and what was queued, and sends, once, what the machine
//! then owes, through the runtime the session's drain serves.
//!
//! The run that reported it is a failed run: the input it held goes back to
//! its lane with one attempt counted, and its completion waiter resolves.
//! That is no end of the input. The peer's record stands until the input
//! really ends, here at the teardown, where it ends as taken up and
//! unfinished, never as ended without a run.

use super::*;
use meerkat_core::lifecycle::core_executor::CoreExecutorTeardownReason;

/// Executor whose apply takes the run's inputs, waits for one permit, and
/// then reports that its session requires teardown: the runtime loop hands
/// the executor off and exits by itself.
struct TeardownRequiringExecutor {
    gate: Arc<tokio::sync::Semaphore>,
    taken: Arc<std::sync::Mutex<usize>>,
}

#[async_trait::async_trait]
impl CoreExecutor for TeardownRequiringExecutor {
    async fn apply(
        &mut self,
        _run_id: meerkat_core::lifecycle::RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        *self.taken.lock().expect("taken mutex") += primitive.contributing_input_ids().len();
        let _released = self.gate.acquire().await;
        Err(CoreExecutorError::TeardownRequired {
            reason: CoreExecutorTeardownReason::SessionUnavailable,
            message: "the session of this row is unavailable".to_string(),
        })
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// THE LOOP STOPS BY ITSELF. A run takes the first plain message and holds
/// it; a second one waits in the queue behind it. The executor then reports
/// that its session requires teardown. Nobody calls a stop, a retire, a
/// destroy or an unregister: the loop exits and its watcher tears the
/// registration down.
///
/// - The registration is gone afterwards, by the watcher's own teardown.
/// - Each sender is answered exactly once: the one whose message the run
///   held is told it ended unfinished, and the one whose message no run
///   took is told it ended without a run.
#[tokio::test]
async fn a_loop_that_stops_by_itself_answers_what_its_run_held_and_what_waited_behind_it() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let taken = Arc::new(std::sync::Mutex::new(0));
    adapter
        .register_session_with_executor(
            session_id.clone(),
            Box::new(TeardownRequiringExecutor {
                gate: Arc::clone(&gate),
                taken: Arc::clone(&taken),
            }),
        )
        .await
        .expect("register the session with its executor");
    let handle = peer_handle(&adapter, &session_id).await;
    let held = message_under(InteractionId(Uuid::new_v4()), PeerId::new(), "held");
    let behind = message_under(InteractionId(Uuid::new_v4()), PeerId::new(), "behind");
    let held_answer = (
        held.interaction.id,
        held.from_peer_id().expect("the held message's sender"),
        EndedUnfinished,
    );
    let behind_answer = (
        behind.interaction.id,
        behind.from_peer_id().expect("the second message's sender"),
        EndedWithoutRun,
    );
    let runtime = AnsweringRuntime::new([held], handle.clone());
    let drain = spawn_authorized_test_comms_drain(
        adapter.clone(),
        session_id.clone(),
        runtime.clone(),
        Duration::from_mins(1),
    )
    .await;
    until("a run took the first message", async || {
        *taken.lock().expect("taken mutex") == 1
    })
    .await;
    runtime.queue.push(behind);
    runtime.notify.notify_one();
    until("the drain admitted the second message", async || {
        admitted_inputs(&adapter, &session_id).await == 2
    })
    .await;
    assert_eq!(
        runtime.answers(),
        Vec::new(),
        "nothing is answered while the run holds one message and the other is queued"
    );

    // The executor reports that its session requires teardown. No caller
    // ends the session from here.
    gate.close();
    until(
        "the loop's watcher tore the registration down",
        async || {
            adapter
                .current_session_registration_witness(&session_id)
                .await
                .is_none()
        },
    )
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let held_corr = meerkat_core::PeerCorrelationId::from_uuid(held_answer.0.0);
    let held_left = (
        handle.end_answer_owed(held_corr),
        handle.inbound_message_sender(held_corr),
        *taken.lock().expect("taken mutex"),
    );
    let mut answers = runtime.answers();
    answers.sort_by_key(|(interaction, _, _)| *interaction != held_answer.0);
    assert_eq!(
        answers,
        vec![held_answer, behind_answer],
        "(the message the run held, the message no run took): each answered once, each with \
         its own outcome, by the teardown the loop's watcher started; for the held message \
         (still owed, sender on record, inputs runs took): {held_left:?}"
    );
    drain.abort();
}
