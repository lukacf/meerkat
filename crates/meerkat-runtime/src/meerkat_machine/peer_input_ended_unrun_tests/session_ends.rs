//! Where a session ends, for a peer input whose record the machine holds
//! marked: an input a committed round of a run had applied, abandoned while
//! the session lived on (`peer_inputs_ended_in_history`).
//!
//! The machine holds one reader of marks and one sender of what a mark
//! becomes: the driver reports the end of each sweep and of a retire for
//! every mark (`PeerMarkedInputSessionEnded`), and the machine's shell sends
//! what is owed through the runtime the session's drain serves. The ends of
//! a session listed here go through both. Not every end does: a session can
//! end through neither (a registration discarded for a durability reload, a
//! process that dies), or through the reader with no sender behind it (a
//! drain that serves no runtime), and the sender's pass is bounded. Those
//! ends answer nothing, leave what was owed unsent, or go on while a claimed
//! answer's send is still in flight; they are
//! the gaps the `unanswered_ends` module names. The rows here name each
//! place, with what a sender reads there.
//!
//! Ends of a session (the marked record becomes the owed unfinished answer,
//! and it is sent at that end, once):
//!
//! - a retire and a destroy: `an_applied_input_whose_run_is_cancelled_is_answered_when_the_session_ends`
//!   in the parent module;
//! - a retire whose later step fails:
//!   `an_interrupted_input_is_answered_once_by_a_retire_whose_later_step_fails`
//!   (`failed_retire_end`);
//! - the sweep of a retired runtime's pending inputs:
//!   `an_input_interrupted_after_a_retire_is_answered_once_by_the_retired_sweep`
//!   (`retired_sweep_end`);
//! - a stop that leaves the registration standing:
//!   `an_interrupted_input_is_answered_once_when_the_runtime_is_stopped`
//!   (`stop_end`);
//! - the registration's unregister, whose teardown stops the runtime:
//!   [`an_interrupted_input_is_answered_once_when_its_registration_is_unregistered`];
//! - the unregister the runtime starts itself when an executor reports that
//!   its session requires teardown and the loop exits, for an input the
//!   failed run held and one that waited behind it (no marked record):
//!   `a_loop_that_stops_by_itself_answers_what_its_run_held_and_what_waited_behind_it`
//!   in `comms_drain::tests::peer_input_ended_unrun`.
//!
//! A destroy whose step fails after its durable commit or whose task ends
//! before it answers, and a destroy or a sweep of a retired runtime whose
//! caller is dropped before its pass, run no pass: what is owed then stays
//! owed, unsent. No row reaches them; the `unanswered_ends` module lists
//! them from the source.
//!
//! A mob reaches a member's session through these places. Its retirement of
//! a member is named in the mob crate's rows
//! (`runtime::tests::peer_input_ended_unrun`), and its respawn of a member
//! onto a new session, which retires the old one, in that module's
//! `respawn` rows. A respawn that keeps the member's session retires no
//! session: it cancels the member's current run and unregisters the old
//! incarnation's registration, the last place above. Where no build
//! created the seat session, or the mob has no runtime adapter, nothing is
//! unregistered and nothing is ended or sent. No row runs that form; the
//! `unanswered_ends` module lists it.
//!
//! Not ends (the session lives on, the marked record and its mark stand, and
//! nothing is owed or sent for that record):
//!
//! - a reset: `the_machine_decides_the_end_from_its_own_state_for_the_input`
//!   and `an_applied_input_whose_run_is_cancelled_is_answered_when_the_session_ends`
//!   in the parent module;
//! - the recall of one queued input, which ends that input and no other. The
//!   recalled input's own sender is owed the answer for an input that ended
//!   without a run (`an_unrun_end_owes_one_answer` in the parent module, at
//!   its recall end); a marked record stands across it:
//!   [`a_marked_record_stands_when_another_queued_input_is_recalled`];
//! - a cancelled run, which is what marks the record:
//!   `an_applied_request_whose_run_is_cancelled_can_still_be_replied_to` in
//!   the parent module;
//! - a recycle, which keeps the machine's state, and the sweep by which a
//!   replaced executor's inputs end (its reason is `Cancelled`):
//!   [`a_marked_record_stands_across_a_recycle_and_a_replaced_executors_sweep`].
//!
//! Ends that answer nothing, and answers whose send outlasts their pass or
//! that stay owed, are the explicit gaps: the `unanswered_ends` module names
//! each.

use super::*;

/// The registration's unregister, awaited to its terminal.
pub(super) async fn unregister(machine: &Arc<MeerkatMachine>, session_id: &SessionId) -> String {
    let witness = machine
        .current_session_registration_witness(session_id)
        .await
        .expect("the session is registered");
    match tokio::time::timeout(
        BOUND,
        machine.unregister_session_registration_until_terminal_if_current(&witness),
    )
    .await
    {
        Err(_) => "the unregister did not return".to_string(),
        Ok(Ok(done)) => format!("unregistered {done}"),
        Ok(Err(error)) => format!("unregister failed: {error}"),
    }
}

/// A committed round of a run applies the session's one queued peer input of
/// `kind`, and the run is then cancelled: the record stands, marked. Returns
/// the session, its handle, the runtime its drain serves, its machine
/// authority, the interaction and the peer the input came from.
pub(super) async fn interrupted_after_a_committed_round(
    kind: Kind,
) -> (
    Arc<MeerkatMachine>,
    SessionId,
    Arc<dyn PeerInteractionHandle>,
    Arc<RecordingAnswers>,
    Arc<std::sync::Mutex<crate::meerkat_machine::dsl::MeerkatMachineAuthority>>,
    PeerCorrelationId,
    PeerId,
) {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
    let authority = authority_of(&machine, &session_id).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let (input_id, _waiter) =
        admit(&machine, &session_id, &handle, kind, interaction, sender).await;
    let run_id = take_into_a_run_and_apply(&machine, &session_id, &input_id).await;
    crate::meerkat_machine::cancel_runtime_loop_run(
        &driver_of(&machine, &session_id).await,
        run_id,
    )
    .await
    .expect("the cancelled run terminalizes");
    (
        machine,
        session_id,
        handle,
        runtime,
        authority,
        interaction,
        sender,
    )
}

/// Whether the machine still holds the record of `kind` under `interaction`.
pub(super) fn record_left(
    handle: &Arc<dyn PeerInteractionHandle>,
    kind: Kind,
    interaction: PeerCorrelationId,
) -> bool {
    match kind {
        Kind::Request => handle.inbound_state(interaction).is_some(),
        Kind::Message => handle.inbound_message_sender(interaction).is_some(),
    }
}

/// AN INTERRUPT, THEN THE TEARDOWN. A committed round applied the input; its
/// run is cancelled and the session lives on: nothing is owed and nothing is
/// sent, and the record stands, marked. The registration is then
/// unregistered with no reply in between. The teardown's stop sweeps the
/// runtime's inputs, the driver reports that end for the mark, the marked
/// record becomes the owed unfinished answer, and the teardown sends it
/// through the runtime the session's drain serves before it closes the
/// session's handles: once, to the peer the input came from, and never as an
/// input that ended without a run.
#[tokio::test]
async fn an_interrupted_input_is_answered_once_when_its_registration_is_unregistered() {
    for kind in [Kind::Request, Kind::Message] {
        let (machine, session_id, handle, runtime, authority, interaction, sender) =
            interrupted_after_a_committed_round(kind).await;
        assert_eq!(
            (
                handle.end_answer_owed(interaction),
                is_marked(&authority, interaction),
                record_left(&handle, kind, interaction),
                runtime.sent(),
            ),
            (None, true, true, Vec::new()),
            "{kind:?} at the interrupt: (an answer owed, marked, the record left, answers sent)"
        );

        let ended = unregister(&machine, &session_id).await;
        assert_eq!(
            (
                runtime.sent(),
                handle.end_answer_owed(interaction),
                is_marked(&authority, interaction),
                record_left(&handle, kind, interaction),
            ),
            (
                vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
                None,
                false,
                false,
            ),
            "{kind:?} at the teardown ({ended}): (answers sent, still owed, marked, the record \
             left)"
        );
    }
}

/// NOT ENDS. A marked record stands while the session lives on: across the
/// sweep by which a replaced executor's inputs end (the driver abandons them
/// as `Cancelled`; the row runs that sweep through the driver, with no input
/// left to abandon) and across a recycle, which rebuilds the driver around
/// the machine's kept state. Nothing is owed and nothing is sent at either,
/// and a marked request can still be addressed a response. The retire that
/// follows is an end: the record is answered there, once.
#[tokio::test]
async fn a_marked_record_stands_across_a_recycle_and_a_replaced_executors_sweep() {
    for kind in [Kind::Request, Kind::Message] {
        let (machine, session_id, handle, runtime, authority, interaction, sender) =
            interrupted_after_a_committed_round(kind).await;
        let standing = |at: &str| {
            assert_eq!(
                (
                    handle.end_answer_owed(interaction),
                    is_marked(&authority, interaction),
                    record_left(&handle, kind, interaction),
                    runtime.sent(),
                ),
                (None, true, true, Vec::new()),
                "{kind:?} {at}: (an answer owed, marked, the record left, answers sent)"
            );
            if kind == Kind::Request {
                assert_eq!(
                    handle.resolve_response_addressee(interaction, sender).ok(),
                    Some(meerkat_core::PeerResponseAddresseeVerdict::Requester),
                    "{kind:?} {at}: a response may still be addressed to the requester"
                );
            }
        };
        standing("at the interrupt");

        abandon_through_the_driver(
            &machine,
            &session_id,
            &[],
            crate::input_state::InputAbandonReason::Cancelled,
        )
        .await;
        standing("after a replaced executor's sweep");

        let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
        let recycled = crate::traits::RuntimeControlPlane::recycle(machine.as_ref(), &runtime_id)
            .await
            .map(|report| format!("recycled, {} transferred", report.inputs_transferred))
            .expect("recycle");
        standing(&format!("after a recycle ({recycled})"));

        crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
            .await
            .map(|_| ())
            .expect("retire");
        assert_eq!(
            (
                runtime.sent(),
                handle.end_answer_owed(interaction),
                is_marked(&authority, interaction),
                record_left(&handle, kind, interaction),
            ),
            (
                vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
                None,
                false,
                false,
            ),
            "{kind:?} at the retire: (answers sent, still owed, marked, the record left)"
        );
    }
}

/// THE RECALL OF ONE QUEUED INPUT IS NO END. A record stands, marked. A
/// plain message of the same peer is then accepted and queued, and recalled.
/// The recall ends that message and no other input: its sender is owed the
/// answer for an input that ended without a run. The marked record stands as
/// it was: marked, with nothing owed for it and nothing sent.
#[tokio::test]
async fn a_marked_record_stands_when_another_queued_input_is_recalled() {
    for kind in [Kind::Request, Kind::Message] {
        let (machine, session_id, handle, runtime, authority, interaction, sender) =
            interrupted_after_a_committed_round(kind).await;
        let queued = PeerCorrelationId::new();
        let (queued_input, _waiter) = admit(
            &machine,
            &session_id,
            &handle,
            Kind::Message,
            queued,
            sender,
        )
        .await;
        let recalled = machine
            .recall_queued_input(&session_id, &queued_input)
            .await
            .map(|answer| format!("{answer:?}"))
            .unwrap_or_else(|error| format!("recall failed: {error}"));
        assert_eq!(
            (
                handle.end_answer_owed(queued),
                handle.end_answer_owed(interaction),
                is_marked(&authority, interaction),
                record_left(&handle, kind, interaction),
                runtime.sent(),
            ),
            (unrun(sender), None, true, true, Vec::new()),
            "{kind:?} after the recall ({recalled}): (owed for the recalled message, owed for \
             the marked record, marked, the record left, answers sent)"
        );
    }
}
