//! Ends that answer nothing, and answers whose send outlasts their pass or
//! that stay owed: the explicit gaps.
//!
//! An answer for an accepted peer input that ended is the machine's fact
//! while it is owed, and it is held in memory only. It stops being owed when
//! the machine's shell claims it to send it, before the transport is tried:
//! at the input's own end by its completion bridge, or at the next retire,
//! destroy, stop, retired sweep or unregister of the same registration, if
//! one comes. Nothing else sends it and nothing persists it. On the paths
//! below no answer is ever owed, or the end goes on while the send of a
//! claimed answer is still in flight, or
//! an answer stays owed and unsent; each is stated here as it is:
//!
//! - a degraded registration is discarded and reloaded from its store with
//!   no stop, retire or unregister: nothing is sent, and its successor holds
//!   no record of the peers its accepted inputs came from
//!   ([`a_degraded_registration_is_discarded_and_its_senders_read_nothing`]);
//! - the pass that sends what is owed at an end keeps its end for a bound,
//!   and each answer
//!   is claimed before its frame is handed to the transport: an answer whose
//!   send is in flight when the bound passes is already claimed and is not
//!   owed any more. Its send is not cut and is not repeated; whether it
//!   reached the peer, the end that ran the pass
//!   does not learn. An answer the pass had not reached stays owed, in
//!   memory, and is sent at the next end of the same registration, if one
//!   comes
//!   ([`an_answer_in_flight_at_the_bound_is_no_longer_owed_and_one_not_reached_stays_owed`]);
//! - an input whose run failed and that went back to its lane has not
//!   ended, and its delivery's waiter is gone: when it later ends while its
//!   session lives on, its answer is owed, nothing sends it then, and it is
//!   sent at the session's next end, if one comes
//!   ([`an_input_queued_again_after_a_failed_run_is_answered_at_the_sessions_next_end`]);
//! - a registration whose drain serves no runtime has no sender at its
//!   unregister: the entry is left and its handles are closed
//!   (`an_unrun_end_owes_one_answer` in the parent module, at its
//!   unregister end).
//!
//! A process that restarts or dies holds none of these records afterwards:
//! that is the same loss as the first, without a successor in the process.
//!
//! Stated from the source alone. These sentences of the contract's
//! definition, the guide and the changelog's limits have no row: no row
//! reaches them without a hook the product does not have, or the form is
//! not run here. The list is complete for those texts:
//!
//! - a process that restarts or dies answers nothing;
//! - an input that a graceful unregister kept queued for the next start is
//!   not answered when that start ends it (the like case with a row is the
//!   degraded reload above: a registration loaded from the store holds no
//!   record);
//! - a stop or an unregister that fails for another reason than its
//!   sweep's commit or the archival after it still runs its pass (the
//!   stop's cleanup whatever it answered, the unregister's own as the
//!   failed teardown lets go of it); the rows in `failing_ends` run those
//!   two failures on a store-backed session. A retry of an unregister that
//!   failed after it had stopped the session's comms drain finds the
//!   drain's slot empty and sends nothing;
//! - a sweep of a retired runtime that is refused before it starts because
//!   its registration is gone or the session is degraded ends no input and
//!   runs no pass (the refusal of one whose runtime does not read as
//!   retired yet has a row in `failing_ends`:
//!   `a_retired_sweep_before_the_cancelled_runs_commit_is_refused_and_ends_nothing`);
//! - a destroy or a sweep of a retired runtime whose publication of the
//!   inputs it ended cannot be prepared or fails has committed, so its pass
//!   runs (the rows in `pass_owned_by_the_end` and `failing_ends` run the
//!   other failures after the commit: the archival, the session's own
//!   transition, a dropped caller, a task that ends);
//! - an answer that the pass of a committed end does not send, on a
//!   registration that needs a durability reload, is discarded with that
//!   registration at the reload: no store holds which answers were sent,
//!   so the registration loaded in its place cannot owe them again (the
//!   degraded reload above shows that a discard hands nothing off);
//! - a claimed answer's send is tried once, and no timer sends what stays
//!   owed (the bounded-pass row shows that a claimed answer is not sent
//!   again and that the next end sends what stayed owed, not that nothing
//!   else would);
//! - an archive that retires a registration it loaded from the store
//!   removes it before the pass, which then sends nothing;
//! - the replacement of the runtime's executor is no end: the row in
//!   `session_ends` runs that replacement's sweep through the driver, with
//!   its reason, and no replacement;
//! - a respawn that keeps the member's session retires and destroys no
//!   session: it cancels the member's current run, then unregisters the old
//!   incarnation's registration and keeps the session for the successor,
//!   with the eligible queued inputs kept queued where the session commits
//!   each round and every other input stopped. A seat session that no
//!   build created has no registration, and a mob without a runtime
//!   adapter unregisters none: nothing is ended or sent then. The mob
//!   crate's rows run the other form, a successor seated on a new session,
//!   the refusal of this one on a service that keeps no durable sessions
//!   (nothing is ended or sent), and this one carried out on a service
//!   that reports durable sessions, up to the respawn: the unregister ends
//!   a queued message and its sender is told once. No row runs the
//!   successor's wake or the branch that keeps a queued input for it;
//! - where the machine's cleanup runtime could not be started, the pass of
//!   a destroy, a sweep or an unregister runs in the future that released
//!   it, and one dropped unreleased is not run: no row takes the cleanup
//!   runtime away from a machine;
//! - a run that a store fence gap suspended resumes in the same process
//!   with the peers' records standing, and its inputs' waiters were
//!   answered at the suspension. The rows in `suspended_run` take a peer
//!   input through the machine's own steps of a suspension, a resume and a
//!   failure of the resumed run; that the runtime loop takes those steps
//!   at a fence gap, waits for the fence and answers the waiters at the
//!   suspension rests on the loop's own rows and on the source;
//! - a plain message or a request never ends superseded or coalesced
//!   today: no admission supersedes, and only a peer response's progress
//!   coalesces (the row in `superseded_end` shows that a later input under
//!   the same supersession key displaces nothing). The machine's arm for a
//!   message that ended names both phases beside the consumed one, whose
//!   row is in the comms drain's rows;
//! - whether a send still in flight at its pass's bound reached the peer.

use super::*;

/// THE DEGRADED RELOAD. A store-backed session accepts a peer request and a
/// plain peer message, queued and never taken by a run. Its registration
/// then needs a durability reload and is discarded: the reload persists no
/// stop, retirement or abandonment and puts a cold registration in its
/// place. Nothing is owed and nothing is sent at the discard. The successor
/// holds no record of the peers the two inputs came from, so when it ends
/// what it recovered of them (a reset abandons both), nothing is owed
/// either, and the pass of the destroy that follows sends nothing for
/// them: their senders read nothing.
///
/// What each reading of "sent" shows. The runtime installed before the
/// reload stays with the discarded registration: the successor's drain
/// serves no runtime after the discard. Its reading shows that the
/// discarded registration handed nothing off, at the discard or after it.
/// It cannot show a send of the successor, so it says nothing of what the
/// successor owed. The successor's sends are read from a recording runtime
/// of its own, installed as the runtime its drain serves. The row shows
/// that this reading holds what the successor owes: the successor accepts
/// one more message itself, whose sender it has on record; nothing is sent
/// through that runtime before the destroy, and the pass of the destroy
/// sends that input's answer through it, once, and nothing for the two
/// recovered inputs.
#[tokio::test]
async fn a_degraded_registration_is_discarded_and_its_senders_read_nothing() {
    let store = Arc::new(crate::store::InMemoryRuntimeStore::new());
    let machine =
        Arc::new(MeerkatMachine::persistent_without_blobs(store).expect("a store-backed machine"));
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let request = PeerCorrelationId::new();
    let message = PeerCorrelationId::new();
    let (request_input, _request_waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Request,
        request,
        sender,
    )
    .await;
    let (message_input, _message_waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        message,
        sender,
    )
    .await;
    assert_eq!(
        (
            handle.inbound_state(request).is_some(),
            handle.inbound_message_sender(message),
        ),
        (true, Some(sender)),
        "before the reload: (the request on record, the message's sender on record)"
    );

    let predecessor = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("the session is registered");
    assert!(
        machine
            .force_session_durability_reload_required_for_test(&session_id)
            .await,
        "the store-backed registration is degraded"
    );
    let discarded = tokio::time::timeout(
        BOUND,
        machine.recover_or_discard_reload_required_registration_if_current(&predecessor),
    )
    .await
    .expect("the reload returns")
    .map_err(|error| error.to_string());
    assert_eq!(
        discarded,
        Ok(crate::meerkat_machine::ReloadRequiredRegistrationDisposition::Discarded),
        "the degraded registration is discarded and reloaded"
    );
    assert_eq!(
        (
            runtime.sent(),
            handle.end_answer_owed(request),
            handle.end_answer_owed(message),
        ),
        (Vec::new(), None, None),
        "at the discard: (answers sent, owed for the request, owed for the message)"
    );

    let successor = peer_handle(&machine, &session_id).await;
    assert_eq!(
        (
            successor.inbound_state(request),
            successor.inbound_message_sender(message),
            successor.end_answer_owed(request),
            successor.end_answer_owed(message),
        ),
        (None, None, None, None),
        "the successor: (the request on record, the message's sender on record, owed for \
         the request, owed for the message)"
    );
    let successor_serves_a_runtime = machine
        .sessions
        .read()
        .await
        .get(&session_id)
        .and_then(|entry| entry.drain_slot.task_runtime())
        .is_some();
    assert!(
        !successor_serves_a_runtime,
        "the successor's drain serves no runtime: the runtime installed before the reload \
         stayed with the discarded registration"
    );
    // The successor's own sender: what the successor owes is sent through
    // this runtime, at the pass of its destroy below.
    let successor_runtime = RecordingAnswers::installed(&machine, &session_id, &successor).await;
    // What the successor holds of the two inputs: it recovered both from the
    // store, queued and never taken by a run.
    let recovered = (
        stored(&machine, &session_id, &request_input).await,
        stored(&machine, &session_id, &message_input).await,
    );
    assert_eq!(
        recovered,
        (
            "Queued, attempts 0, run on record false".to_string(),
            "Queued, attempts 0, run on record false".to_string(),
        ),
        "the successor recovered both inputs from the store: (the request, the message)"
    );
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let reset = crate::traits::RuntimeControlPlane::reset(machine.as_ref(), &runtime_id)
        .await
        .map(|report| format!("reset, {} abandoned", report.inputs_abandoned))
        .unwrap_or_else(|error| format!("reset failed: {error}"));
    let ended = (
        stored(&machine, &session_id, &request_input).await,
        stored(&machine, &session_id, &message_input).await,
    );
    assert_eq!(
        (reset, ended),
        (
            "reset, 2 abandoned".to_string(),
            (
                "Abandoned, attempts 0, run on record false".to_string(),
                "Abandoned, attempts 0, run on record false".to_string(),
            ),
        ),
        "the successor ended both recovered inputs: (the reset's answer, (the request, the \
         message))"
    );
    assert_eq!(
        (
            successor.end_answer_owed(request),
            successor.end_answer_owed(message),
        ),
        (None, None),
        "after the successor ended what it recovered: (owed for the request, owed for the \
         message)"
    );
    // One message the successor accepts itself: its sender is on the
    // successor's record, so its end is owed an answer.
    let fresh = PeerCorrelationId::new();
    let (_fresh_input, _fresh_waiter) = admit(
        &machine,
        &session_id,
        &successor,
        Kind::Message,
        fresh,
        sender,
    )
    .await;
    assert_eq!(
        (
            successor.inbound_message_sender(fresh),
            successor.end_answer_owed(fresh),
            successor_runtime.sent(),
        ),
        (Some(sender), None, Vec::new()),
        "before the successor's destroy: (the sender on record for the message the \
         successor accepted itself, owed for it, answers sent through the successor's own \
         runtime)"
    );
    // The destroy is an end of the successor's session: its pass sends,
    // through the successor's own runtime, everything the successor owes.
    let destroyed = crate::traits::RuntimeControlPlane::destroy(machine.as_ref(), &runtime_id)
        .await
        .map(|report| format!("destroyed, {} abandoned", report.inputs_abandoned))
        .unwrap_or_else(|error| format!("destroy failed: {error}"));
    assert_eq!(
        (
            destroyed,
            successor_runtime.sent(),
            successor.end_answer_owed(fresh),
            successor.end_answer_owed(request),
            successor.end_answer_owed(message),
        ),
        (
            "destroyed, 1 abandoned".to_string(),
            vec![(fresh, sender, PeerInputEndOutcome::EndedWithoutRun)],
            None,
            None,
            None,
        ),
        "at the successor's destroy: (the destroy's answer, answers its pass sent through \
         the successor's own runtime, still owed for the message the successor accepted, \
         owed for the recovered request, owed for the recovered message)"
    );
    assert_eq!(
        runtime.sent(),
        Vec::new(),
        "the discarded registration's runtime handed nothing off, at the discard or after \
         it; this reading cannot show a send of the successor"
    );
}

/// The runtime a session's drain serves, with the production sender's order
/// (`meerkat_comms::CommsRuntime::send_peer_input_end_answer`): it reads
/// what is owed, claims the entry, and only then awaits the transport. The
/// transport does not return while `stalled` holds; once it is cleared the
/// frame is "sent" and recorded, as `RecordingAnswers` records it.
struct StallingTransport {
    notify: Arc<crate::tokio::sync::Notify>,
    peer_handle: Arc<dyn PeerInteractionHandle>,
    stalled: std::sync::atomic::AtomicBool,
    sent: std::sync::Mutex<Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>>,
}

impl StallingTransport {
    fn sent(&self) -> Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)> {
        self.sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait::async_trait]
impl meerkat_core::agent::CommsRuntime for StallingTransport {
    fn inbox_notify(&self) -> Arc<crate::tokio::sync::Notify> {
        self.notify.clone()
    }

    fn peer_interaction_handle(&self) -> Option<Arc<dyn PeerInteractionHandle>> {
        Some(self.peer_handle.clone())
    }

    async fn send_peer_input_end_answer(
        &self,
        in_reply_to: meerkat_core::InteractionId,
    ) -> Result<meerkat_core::comms::SendReceipt, meerkat_core::comms::SendError> {
        let corr_id = PeerCorrelationId::from_uuid(in_reply_to.0);
        let Some(owed) = self.peer_handle.end_answer_owed(corr_id) else {
            return Err(meerkat_core::comms::SendError::Validation(
                "no answer is owed".to_string(),
            ));
        };
        self.peer_handle
            .end_answer_claimed(corr_id, owed.addressee)
            .map_err(|error| meerkat_core::comms::SendError::Validation(error.to_string()))?;
        // The transport: the entry is claimed by now, as in production.
        if self.stalled.load(std::sync::atomic::Ordering::Acquire) {
            std::future::pending::<()>().await;
        }
        self.sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((corr_id, owed.addressee, owed.outcome));
        Ok(meerkat_core::comms::SendReceipt::PeerResponseSent {
            envelope_id: uuid::Uuid::new_v4(),
            in_reply_to,
            delivery: meerkat_core::comms::PeerDeliveryOutcome::Queued,
        })
    }
}

/// THE BOUNDS OF A RETIRE. Two queued peer messages end without a run at a
/// retire, and the transport of the runtime the session's drain serves does
/// not return: an in-process peer whose queue is full and never drained
/// holds a response's hand-over in the same way, without a bound of its own.
/// The retire's pass takes one answer, claims it and hands it to the
/// transport, in work the runtime owns.
///
/// - The answer that is in flight is no longer owed: it was claimed before
///   the transport was tried. Its send is not cut at the bound of the pass:
///   it stays with its transport, still counted for the session, and no
///   later pass sends it again, at this registration's next end or ever.
/// - The retire answers at the bound of its pass, with the send still in
///   flight: a retire always answers. Whether that answer reaches its peer
///   the runtime does not learn; a caller that takes the wire away after
///   the retire waits for the session's sends in flight first, with a bound
///   of its own, or does so under it.
/// - The pass starts no further send once its bound has passed, so the
///   answer it had not reached stays owed, in memory. No later attempt is
///   scheduled for it. The destroy that follows is the next end of the same
///   registration: its transport returns, and that answer is sent there,
///   once. Had no further end come, it would have stayed unsent too.
#[tokio::test]
async fn an_answer_in_flight_at_the_bound_is_no_longer_owed_and_one_not_reached_stays_owed() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = Arc::new(StallingTransport {
        notify: Arc::new(crate::tokio::sync::Notify::new()),
        peer_handle: Arc::clone(&handle),
        stalled: std::sync::atomic::AtomicBool::new(true),
        sent: std::sync::Mutex::new(Vec::new()),
    });
    machine
        .test_authorize_direct_comms_drain_runtime(&session_id, runtime.clone())
        .await
        .expect("the drain's runtime is installed");
    let sender = PeerId::new();
    let interactions = [PeerCorrelationId::new(), PeerCorrelationId::new()];
    for interaction in interactions {
        let (_input_id, _waiter) = admit(
            &machine,
            &session_id,
            &handle,
            Kind::Message,
            interaction,
            sender,
        )
        .await;
    }

    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    // A little longer than the bound of a pass (5 seconds): the retire
    // answers at that bound, with its claimed send still in flight.
    let retired = tokio::time::timeout(
        Duration::from_millis(6_500),
        crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id),
    )
    .await
    .expect("the retire answers at the bound of its pass")
    .map(|report| report.inputs_abandoned)
    .map_err(|error| error.to_string());
    // The send was not cut: it is still counted for the session.
    let send_still_in_flight = tokio::time::timeout(
        Duration::from_millis(300),
        machine.wait_owed_peer_end_answer_sends(&session_id),
    )
    .await
    .is_err();
    // Which of the two the pass took first is the machine's own order.
    let still_owed: Vec<PeerCorrelationId> = interactions
        .into_iter()
        .filter(|interaction| handle.end_answer_owed(*interaction).is_some())
        .collect();
    assert_eq!(
        (
            retired,
            send_still_in_flight,
            runtime.sent(),
            still_owed.len()
        ),
        (Ok(2), true, Vec::new(), 1),
        "at the retire whose transport stalled: (inputs it abandoned, the claimed send is still \
         in flight, answers sent, answers still owed): one was claimed and is in flight, the \
         other was not reached"
    );
    let not_reached = still_owed[0];
    assert_eq!(
        handle.end_answer_owed(not_reached),
        unrun(sender),
        "the answer the pass had not reached is still owed, as it was"
    );

    runtime
        .stalled
        .store(false, std::sync::atomic::Ordering::Release);
    crate::traits::RuntimeControlPlane::destroy(machine.as_ref(), &runtime_id)
        .await
        .map(|_| ())
        .expect("destroy");
    assert_eq!(
        (
            runtime.sent(),
            interactions.map(|interaction| handle.end_answer_owed(interaction)),
        ),
        (
            vec![(not_reached, sender, PeerInputEndOutcome::EndedWithoutRun)],
            [None, None],
        ),
        "at the destroy that followed: (answers sent, what is still owed for the two): the \
         answer that was in flight at the bound is not owed and is not sent again"
    );
}

/// QUEUED AGAIN AFTER A FAILED RUN, THEN ENDED WHILE THE SESSION LIVES ON. A
/// run takes a plain peer message and fails; the message goes back to its
/// lane with the attempt counted. That is no end: nothing is owed and the
/// sender's record stands. A reset then ends the queued message while the
/// session lives on.
///
/// - The message had been taken up, so the answer owed is the unfinished
///   one, never the one for an input that ended without a run.
/// - Nothing is sent at the reset. A reset runs no pass, and the delivery's
///   waiter resolved at the failed run, so nothing observes this end. The
///   answer stays owed, in memory.
/// - The retire that follows is the session's next end: its pass sends that
///   answer, once. This is the one send the answer gets, not a second try.
///   Had no further end come, it would have stayed unsent.
#[tokio::test]
async fn an_input_queued_again_after_a_failed_run_is_answered_at_the_sessions_next_end() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let (input_id, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        interaction,
        sender,
    )
    .await;
    let run_id = take_into_a_run(&machine, &session_id).await;
    crate::meerkat_machine::fail_runtime_loop_run(
        &driver_of(&machine, &session_id).await,
        run_id,
        meerkat_core::lifecycle::core_executor::CoreApplyFailureCause::executor_internal(
            "ordinary apply failure",
        ),
        crate::meerkat_machine::FailedRunContributorDisposition::Replayed,
    )
    .await
    .expect("the failed run terminalizes");
    assert_eq!(
        (
            stored(&machine, &session_id, &input_id).await,
            handle.end_answer_owed(interaction),
            handle.inbound_message_sender(interaction),
            runtime.sent(),
        ),
        (
            "Queued, attempts 1, run on record false".to_string(),
            None,
            Some(sender),
            Vec::new(),
        ),
        "after the failed run: (the stored input, the answer owed, the sender on record, \
         answers sent)"
    );

    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let reset = crate::traits::RuntimeControlPlane::reset(machine.as_ref(), &runtime_id)
        .await
        .map(|report| format!("reset, {} abandoned", report.inputs_abandoned))
        .unwrap_or_else(|error| format!("reset failed: {error}"));
    assert_eq!(
        (
            reset,
            handle.end_answer_owed(interaction),
            handle.inbound_message_sender(interaction),
            runtime.sent(),
        ),
        (
            "reset, 1 abandoned".to_string(),
            unfinished(sender),
            None,
            Vec::new(),
        ),
        "after the reset, the session living on: (the reset's answer, the answer owed, the \
         sender on record, answers sent)"
    );

    let retired = crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
        .await
        .map(|report| format!("retired, {} abandoned", report.inputs_abandoned))
        .unwrap_or_else(|error| format!("retire failed: {error}"));
    assert_eq!(
        (retired, runtime.sent(), handle.end_answer_owed(interaction)),
        (
            "retired, 0 abandoned".to_string(),
            vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
            None,
        ),
        "at the retire, the session's next end: (the retire's answer, answers sent, still \
         owed)"
    );
}
