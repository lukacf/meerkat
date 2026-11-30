//! A stop that is no unregister is an end of a session for a marked record.
//!
//! `MeerkatMachine::stop_runtime_executor` stops the runtime and leaves its
//! registration standing. The stop sweeps the runtime's inputs, the driver
//! reports that end for every mark, and a marked record becomes the owed
//! unfinished answer. No completion bridge is left for such an input (it
//! finished at the interrupt), so the stop's own cleanup sends what it made
//! owed, through the runtime the session's drain serves.

use super::session_ends::{interrupted_after_a_committed_round, record_left};
use super::*;

/// AN INTERRUPT, THEN A STOP. A committed round applied the input; its run
/// is cancelled and the session lives on, so the record stands, marked. The
/// runtime is then stopped, with no unregister and no reply in between. The
/// marked record is answered at the stop, once, as unfinished, to the peer
/// the input came from. A second stop of the stopped runtime sends nothing
/// again.
#[tokio::test]
async fn an_interrupted_input_is_answered_once_when_the_runtime_is_stopped() {
    for kind in [Kind::Request, Kind::Message] {
        let (machine, session_id, handle, runtime, authority, interaction, sender) =
            interrupted_after_a_committed_round(kind).await;
        let registration = machine
            .current_session_registration_witness(&session_id)
            .await
            .expect("the session is registered");

        let stopped = tokio::time::timeout(
            BOUND,
            machine.stop_runtime_executor_until_terminal_if_current(&registration, "operator stop"),
        )
        .await
        .expect("the stop returns")
        .map_err(|error| error.to_string());
        assert_eq!(
            (
                stopped,
                runtime.sent(),
                handle.end_answer_owed(interaction),
                is_marked(&authority, interaction),
                record_left(&handle, kind, interaction),
            ),
            (
                Ok(true),
                vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
                None,
                false,
                false,
            ),
            "{kind:?} at the stop: (the stop's answer, answers sent, still owed, marked, the \
             record left)"
        );

        let again = tokio::time::timeout(
            BOUND,
            machine.stop_runtime_executor_until_terminal_if_current(&registration, "operator stop"),
        )
        .await
        .expect("the second stop returns")
        .map_err(|error| error.to_string());
        assert_eq!(
            runtime.sent().len(),
            1,
            "{kind:?}: a second stop ({again:?}) sends nothing again"
        );
    }
}
