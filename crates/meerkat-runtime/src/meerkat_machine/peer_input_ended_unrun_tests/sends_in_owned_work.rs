//! The answer for an ended peer input is sent in work the runtime owns, and
//! its send is not cut.
//!
//! A pass that sends what a session owes waits for its sends for the bound
//! of a pass and then goes on. Before, it ended them at that bound: an
//! answer whose send was in flight was claimed, cut, and never sent again.
//! The rows here park the transport of a claimed answer for longer than the
//! bound and read what its caller and the answer do: for the exact cancel
//! of a queued input and a retire, and for the pass of a stop, of an
//! unregister, of a destroy and of the sweep of a retired runtime.

use super::*;

/// Longer than the bound of a pass (5 seconds).
const PAST_THE_PASS_BOUND: Duration = Duration::from_millis(6_500);

/// A runtime the session's drain serves that claims an owed answer as the
/// comms runtime does and then waits for its transport, which the row
/// answers when it chooses, with success or with the transport's refusal.
struct ParkedTransport {
    notify: Arc<crate::tokio::sync::Notify>,
    peer_handle: Arc<dyn PeerInteractionHandle>,
    claimed: std::sync::atomic::AtomicUsize,
    transport: tokio::sync::Semaphore,
    transport_refuses: std::sync::atomic::AtomicBool,
    sent: std::sync::Mutex<Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>>,
}

impl ParkedTransport {
    async fn installed(
        machine: &Arc<MeerkatMachine>,
        session_id: &SessionId,
        peer_handle: &Arc<dyn PeerInteractionHandle>,
    ) -> Arc<Self> {
        let runtime = Arc::new(Self {
            notify: Arc::new(crate::tokio::sync::Notify::new()),
            peer_handle: Arc::clone(peer_handle),
            claimed: std::sync::atomic::AtomicUsize::new(0),
            transport: tokio::sync::Semaphore::new(0),
            transport_refuses: std::sync::atomic::AtomicBool::new(false),
            sent: std::sync::Mutex::new(Vec::new()),
        });
        machine
            .test_authorize_direct_comms_drain_runtime(session_id, runtime.clone())
            .await
            .expect("the drain's runtime is installed");
        runtime
    }

    /// How many answers were claimed and handed to the transport.
    fn claimed(&self) -> usize {
        self.claimed.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The transport answers one send, as delivered.
    fn answer(&self) {
        self.transport.add_permits(1);
    }

    /// The transport answers one send with its own refusal.
    fn refuse(&self) {
        self.transport_refuses
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.transport.add_permits(1);
    }

    fn sent(&self) -> Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)> {
        self.sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait::async_trait]
impl meerkat_core::agent::CommsRuntime for ParkedTransport {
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
        self.claimed
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // The frame is with the transport from here: the send ends when the
        // transport answers.
        let answered = self.transport.acquire().await;
        if let Ok(answered) = answered {
            answered.forget();
        }
        if self
            .transport_refuses
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(meerkat_core::comms::SendError::Validation(
                "the transport refused the frame at its own bound".to_string(),
            ));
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

/// A session whose machine holds a marked record: a peer message a committed
/// round applied, whose run was then cancelled while the session lived on.
/// A retire makes its answer owed and sends it in the retire's own pass.
async fn session_with_a_marked_message(
    machine: &Arc<MeerkatMachine>,
) -> (
    SessionId,
    Arc<dyn PeerInteractionHandle>,
    Arc<ParkedTransport>,
    PeerCorrelationId,
    PeerId,
) {
    let (session_id, handle) = idle_session(machine).await;
    let runtime = ParkedTransport::installed(machine, &session_id, &handle).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let (input_id, _waiter) = admit(
        machine,
        &session_id,
        &handle,
        Kind::Message,
        interaction,
        sender,
    )
    .await;
    let run_id = take_into_a_run_and_apply(machine, &session_id, &input_id).await;
    crate::meerkat_machine::cancel_runtime_loop_run(&driver_of(machine, &session_id).await, run_id)
        .await
        .expect("the cancelled run terminalizes");
    (session_id, handle, runtime, interaction, sender)
}

/// What a retire did while its pass's send waited for the transport past
/// the bound of a pass: (the retire returned while the send was in flight,
/// answers claimed by then, the retire's answer, answers sent once the
/// transport had answered, the answer still owed).
type Retired = (
    bool,
    usize,
    Result<(), String>,
    Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>,
    bool,
);

async fn retire_with_the_transport_parked_past_the_bound(
    transport_refuses: bool,
) -> (Retired, PeerCorrelationId, PeerId) {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle, runtime, interaction, sender) =
        session_with_a_marked_message(&machine).await;
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let retiring = async {
        crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    };
    tokio::pin!(retiring);
    let in_flight = tokio::time::timeout(PAST_THE_PASS_BOUND, &mut retiring).await;
    let claimed = runtime.claimed();
    if transport_refuses {
        runtime.refuse();
    } else {
        runtime.answer();
    }
    let (returned_in_flight, retired) = match in_flight {
        Ok(retired) => (true, retired),
        Err(_) => (
            false,
            tokio::time::timeout(BOUND, &mut retiring)
                .await
                .expect("the retire answers once the transport has answered"),
        ),
    };
    // The send ends once the transport has answered it, in work the runtime
    // owns: wait for it, as a caller that takes the wire away next would.
    tokio::time::timeout(BOUND, machine.wait_owed_peer_end_answer_sends(&session_id))
        .await
        .expect("the send in flight ends once its transport has answered");
    (
        (
            returned_in_flight,
            claimed,
            retired,
            runtime.sent(),
            handle.end_answer_owed(interaction).is_some(),
        ),
        interaction,
        sender,
    )
}

/// A RETIRE WHOSE PASS'S SEND OUTLASTS THE BOUND OF A PASS. The retire makes
/// a marked message's answer owed and its pass claims it; the transport
/// answers only after more than the bound.
///
/// - The retire answers at the bound of its pass, while the claimed
///   answer's send is still in flight: a retire always answers.
/// - The send is not cut at the bound: once the transport answers, the
///   answer is sent, once.
#[tokio::test]
async fn a_retire_answers_at_the_bound_of_its_pass_and_its_send_is_not_cut() {
    let (retired, interaction, sender) =
        retire_with_the_transport_parked_past_the_bound(false).await;
    assert_eq!(
        retired,
        (
            true,
            1,
            Ok(()),
            vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
            false
        ),
        "(the retire returned while the send was in flight, answers claimed by then, the \
         retire's answer, answers sent once the transport had answered, the answer still owed)"
    );
}

/// THE TRANSPORT REFUSES AFTER THE RETIRE HAS ANSWERED. The same retire; the
/// transport answers the claimed send with its refusal, after more than the
/// bound of a pass.
///
/// - The retire has answered by then, at the bound of its pass.
/// - The send ends with the transport's own outcome. The claimed answer is
///   not owed again and nothing is sent later, as for every send a
///   transport refuses.
#[tokio::test]
async fn a_send_the_transport_refuses_after_the_retire_answered_is_not_sent_again() {
    let (retired, _interaction, _sender) =
        retire_with_the_transport_parked_past_the_bound(true).await;
    assert_eq!(
        retired,
        (true, 1, Ok(()), Vec::new(), false),
        "(the retire returned while the send was in flight, answers claimed by then, the \
         retire's answer, answers sent once the transport had answered, the answer still owed)"
    );
}

/// A MARKED MESSAGE, BEFORE THE WIRE GOES. The session's machine holds a
/// marked record. A caller that ends the session and is about to take the
/// wire to its peers away has the runtime send what the session still owes,
/// through the comms runtime it hands it, before any retire; then the
/// session is retired.
///
/// - The call ends the session for the marked record: its answer is sent
///   before any retire, as unfinished, and after it nothing is owed and no
///   mark stands.
/// - The retire that follows finds nothing left to end: it answers, and no
///   further answer is claimed or sent.
#[tokio::test]
async fn a_marked_message_is_answered_before_the_wire_goes_and_the_retire_after_it_ends_nothing() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle, runtime, interaction, sender) =
        session_with_a_marked_message(&machine).await;
    let authority = authority_of(&machine, &session_id).await;
    let comms: Arc<dyn meerkat_core::agent::CommsRuntime> = runtime.clone();
    // The transport answers the one send as soon as it is handed over.
    runtime.answer();

    tokio::time::timeout(BOUND, async {
        machine
            .send_owed_peer_end_answers_before_wire_removal(&session_id, &comms)
            .await;
        machine.wait_owed_peer_end_answer_sends(&session_id).await;
    })
    .await
    .expect("the send before the wire goes ends");
    let before_any_retire = (
        runtime.sent(),
        handle.end_answer_owed(interaction).is_some(),
        is_marked(&authority, interaction),
    );

    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let retired = tokio::time::timeout(
        BOUND,
        crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id),
    )
    .await
    .expect("the retire answers")
    .map(|_| ())
    .map_err(|error| error.to_string());
    tokio::time::timeout(BOUND, machine.wait_owed_peer_end_answer_sends(&session_id))
        .await
        .expect("no send is in flight after the retire");
    assert_eq!(
        (
            before_any_retire,
            retired,
            runtime.claimed(),
            runtime.sent().len()
        ),
        (
            (
                vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
                false,
                false
            ),
            Ok(()),
            1,
            1
        ),
        "((answers sent before any retire, an answer still owed then, the record still \
         marked then), the retire's answer, answers claimed in all, answers sent in all)"
    );
}

/// A COMMS RUNTIME THAT IS NOT THE SESSION'S. The session's machine holds a
/// marked record; its caller hands the send before the wire goes the comms
/// runtime of another session of the same machine. Both runtimes here claim
/// an owed answer as the comms runtime does: through their own session's
/// peer interaction handle, before any transport.
///
/// - Nothing is claimed and nothing is sent, through either runtime: the
///   handed runtime's own session owes no answer under the id.
/// - The session is ended for its marked record all the same, and the
///   answer stays owed in the session it belongs to.
#[tokio::test]
async fn a_comms_runtime_of_another_session_sends_nothing_before_the_wire_goes() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle, runtime, interaction, sender) =
        session_with_a_marked_message(&machine).await;
    let authority = authority_of(&machine, &session_id).await;
    let (other_session, other_handle) = idle_session(&machine).await;
    let other_runtime = ParkedTransport::installed(&machine, &other_session, &other_handle).await;
    let other_comms: Arc<dyn meerkat_core::agent::CommsRuntime> = other_runtime.clone();
    // Either transport would answer a send as soon as it is handed over.
    runtime.answer();
    other_runtime.answer();

    tokio::time::timeout(BOUND, async {
        machine
            .send_owed_peer_end_answers_before_wire_removal(&session_id, &other_comms)
            .await;
        machine.wait_owed_peer_end_answer_sends(&session_id).await;
    })
    .await
    .expect("the send before the wire goes ends");
    assert_eq!(
        (
            other_runtime.claimed(),
            other_runtime.sent(),
            runtime.claimed(),
            runtime.sent(),
            handle.end_answer_owed(interaction),
            is_marked(&authority, interaction),
        ),
        (0, Vec::new(), 0, Vec::new(), unfinished(sender), false),
        "(answers claimed through the handed runtime, answers it sent, answers claimed through \
         the session's own runtime, answers that one sent, the answer owed in the session, the \
         record still marked)"
    );
}

/// AN END IN FLIGHT WHEN THE WIRE IS ABOUT TO GO. Another holder keeps the
/// session's mutation gate, as an end does while it makes its answers owed;
/// nothing is owed yet when the caller has the runtime send what the session
/// still owes. The holder then ends a queued message, which makes its answer
/// owed, and lets the gate go.
///
/// - The call does not return while the gate is held: it decides nothing by
///   a read made without the gate.
/// - Once the gate is free it sends the answer that end made owed.
#[tokio::test]
async fn the_send_before_the_wire_goes_waits_for_an_end_that_holds_the_gate() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = ParkedTransport::installed(&machine, &session_id, &handle).await;
    let comms: Arc<dyn meerkat_core::agent::CommsRuntime> = runtime.clone();
    // The transport answers the one send as soon as it is handed over.
    runtime.answer();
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

    let gate = machine
        .session_mutation_gate(&session_id)
        .await
        .expect("the session's mutation gate");
    let held = gate
        .lock_settled(crate::meerkat_machine::session_mutation_gate::SettledGateWait::TestFixture)
        .await;
    let mut sending = tokio::spawn({
        let machine = Arc::clone(&machine);
        let session_id = session_id.clone();
        async move {
            machine
                .send_owed_peer_end_answers_before_wire_removal(&session_id, &comms)
                .await;
        }
    });
    let returned_while_the_gate_was_held =
        tokio::time::timeout(Duration::from_millis(500), &mut sending)
            .await
            .is_ok();
    abandon_through_the_driver(
        &machine,
        &session_id,
        std::slice::from_ref(&input_id),
        InputAbandonReason::Cancelled,
    )
    .await;
    let owed_under_the_gate = handle.end_answer_owed(interaction).is_some();
    drop(held);
    if !returned_while_the_gate_was_held {
        tokio::time::timeout(BOUND, sending)
            .await
            .expect("the call returns once the gate is free")
            .expect("the call's task is not dropped");
    }
    tokio::time::timeout(BOUND, machine.wait_owed_peer_end_answer_sends(&session_id))
        .await
        .expect("no send is left in flight");
    assert_eq!(
        (
            returned_while_the_gate_was_held,
            owed_under_the_gate,
            runtime.sent(),
            handle.end_answer_owed(interaction).is_some(),
        ),
        (
            false,
            true,
            vec![(interaction, sender, PeerInputEndOutcome::EndedWithoutRun)],
            false
        ),
        "(the call returned while the gate was held, the answer was made owed under the gate, \
         answers sent once the gate was free, the answer still owed)"
    );
}

/// A REGISTRATION REMOVED WHILE A SEND IS IN FLIGHT. The exact cancel of a
/// queued peer message claims its answer and goes on at the bound of its
/// pass while the transport has not answered; the session is then
/// unregistered.
///
/// - The send is still counted for the session with its registration gone:
///   a caller that waits for the session's sends in flight still waits.
/// - Once the transport answers, the wait ends and the answer is sent, once.
#[tokio::test]
async fn a_send_in_flight_is_still_counted_after_its_registration_is_gone() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = ParkedTransport::installed(&machine, &session_id, &handle).await;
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
    let cancelled = machine
        .cancel_input_if_present(&session_id, &input_id, "the row cancels the message")
        .await
        .map_err(|error| error.to_string());
    let claimed = runtime.claimed();
    let unregistered = end_queued(&machine, &session_id, &input_id, End::Unregister).await;
    let registered_after = machine.contains_session(&session_id).await;
    let still_waiting = tokio::time::timeout(
        Duration::from_millis(300),
        machine.wait_owed_peer_end_answer_sends(&session_id),
    )
    .await
    .is_err();
    runtime.answer();
    let settled = tokio::time::timeout(BOUND, machine.wait_owed_peer_end_answer_sends(&session_id))
        .await
        .is_ok();
    assert_eq!(
        (
            cancelled,
            claimed,
            unregistered.starts_with("unregistered"),
            registered_after,
            still_waiting,
            settled,
            runtime.sent(),
        ),
        (
            Ok(true),
            1,
            true,
            false,
            true,
            true,
            vec![(interaction, sender, PeerInputEndOutcome::EndedWithoutRun)],
        ),
        "(the cancel's answer, answers claimed when it answered, the session was unregistered: \
         {unregistered}, it is still registered, a waiter for its sends in flight still waits, \
         the wait ended once the transport answered, answers sent)"
    );
}

/// The ends of a session other than a retire that send what they make owed:
/// a stop that leaves the registration standing, an unregister, a destroy,
/// and the sweep of a retired runtime.
#[derive(Debug, Clone, Copy)]
enum Teardown {
    /// `MeerkatMachine::stop_runtime_executor_until_terminal_if_current`.
    Stop,
    /// `MeerkatMachine::unregister_session_registration_until_terminal_if_current`.
    Unregister,
    /// `RuntimeControlPlane::destroy`.
    Destroy,
    /// `MeerkatMachine::abandon_retired_pending_inputs`.
    RetiredSweep,
}

/// A retired runtime whose loop is attached and whose machine holds a marked
/// record, set up as the row of the retired sweep sets it up
/// (`retired_sweep_end`): a run of the loop takes a peer message, a committed
/// round applies it, the runtime is retired while the run is in flight (the
/// retire sweeps nothing), and the run is then cancelled. The retired sweep
/// makes the record's answer owed and sends it in its own pass.
async fn retired_with_a_marked_message(
    machine: &Arc<MeerkatMachine>,
) -> (
    SessionId,
    Arc<dyn PeerInteractionHandle>,
    Arc<ParkedTransport>,
    PeerCorrelationId,
    PeerId,
) {
    let session_id = SessionId::new();
    let (started, mut starts) = crate::tokio::sync::mpsc::unbounded_channel();
    let release = Arc::new(crate::tokio::sync::Semaphore::new(0));
    machine
        .register_session_with_executor(
            session_id.clone(),
            Box::new(super::retired_sweep_end::CancelledWhenReleased {
                started,
                release: Arc::clone(&release),
            }),
        )
        .await
        .expect("register the session with its executor");
    let handle = peer_handle(machine, &session_id).await;
    let runtime = ParkedTransport::installed(machine, &session_id, &handle).await;
    let authority = authority_of(machine, &session_id).await;
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let (input_id, _waiter) = admit(
        machine,
        &session_id,
        &handle,
        Kind::Message,
        interaction,
        sender,
    )
    .await;
    let (run_id, _taken) = tokio::time::timeout(BOUND, starts.recv())
        .await
        .expect("a run takes the input")
        .expect("the executor reports its run");
    {
        let driver = driver_of(machine, &session_id).await;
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
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
        .await
        .expect("retire");
    release.add_permits(1);
    tokio::time::timeout(BOUND, async {
        while !is_marked(&authority, interaction) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the cancelled run marks the record");
    (session_id, handle, runtime, interaction, sender)
}

/// What an end did while its pass's send waited for the transport past the
/// bound of a pass: (the end answered without a failure, it returned while
/// the send was in flight, answers claimed by then, the send was still
/// counted for the session after the end had returned, answers sent once the
/// transport had answered, the answer still owed).
type Ended = (
    bool,
    bool,
    usize,
    bool,
    Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>,
    bool,
);

/// One end of a session whose machine holds a marked message, with the
/// transport of the answer it makes owed parked for longer than the bound
/// of a pass. Returns what the end did, the end's own answer as text, and
/// the message's id and sender.
async fn teardown_with_the_transport_parked_past_the_bound(
    end: Teardown,
) -> (Ended, String, PeerCorrelationId, PeerId) {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle, runtime, interaction, sender) = match end {
        Teardown::RetiredSweep => retired_with_a_marked_message(&machine).await,
        Teardown::Stop | Teardown::Unregister | Teardown::Destroy => {
            session_with_a_marked_message(&machine).await
        }
    };
    let ending = async {
        match end {
            Teardown::Stop => {
                let registration = machine
                    .current_session_registration_witness(&session_id)
                    .await
                    .expect("the session is registered");
                machine
                    .stop_runtime_executor_until_terminal_if_current(&registration, "operator stop")
                    .await
                    .map(|stopped| format!("stopped {stopped}"))
                    .unwrap_or_else(|error| format!("stop failed: {error}"))
            }
            Teardown::Unregister => {
                let registration = machine
                    .current_session_registration_witness(&session_id)
                    .await
                    .expect("the session is registered");
                machine
                    .unregister_session_registration_until_terminal_if_current(&registration)
                    .await
                    .map(|done| format!("unregistered {done}"))
                    .unwrap_or_else(|error| format!("unregister failed: {error}"))
            }
            Teardown::Destroy => {
                let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
                crate::traits::RuntimeControlPlane::destroy(machine.as_ref(), &runtime_id)
                    .await
                    .map(|report| format!("destroyed, {} abandoned", report.inputs_abandoned))
                    .unwrap_or_else(|error| format!("destroy failed: {error}"))
            }
            Teardown::RetiredSweep => machine
                .abandon_retired_pending_inputs(&session_id, "retired cleanup")
                .await
                .map(|swept| format!("swept, {swept} abandoned"))
                .unwrap_or_else(|error| format!("sweep failed: {error}")),
        }
    };
    tokio::pin!(ending);
    let in_flight = tokio::time::timeout(PAST_THE_PASS_BOUND, &mut ending).await;
    let claimed = runtime.claimed();
    let (returned_in_flight, ended) = match in_flight {
        Ok(ended) => (true, ended),
        Err(_) => {
            // The end waits for its send: let the transport answer so that
            // the row reads what the end then says.
            runtime.answer();
            (
                false,
                tokio::time::timeout(BOUND, &mut ending)
                    .await
                    .expect("the end answers once the transport has answered"),
            )
        }
    };
    // A caller that takes the wire away next waits for the session's sends
    // in flight: with the transport still parked that wait does not end.
    let still_counted = tokio::time::timeout(
        Duration::from_millis(300),
        machine.wait_owed_peer_end_answer_sends(&session_id),
    )
    .await
    .is_err();
    if returned_in_flight {
        runtime.answer();
    }
    tokio::time::timeout(BOUND, machine.wait_owed_peer_end_answer_sends(&session_id))
        .await
        .expect("the send in flight ends once its transport has answered");
    (
        (
            !ended.contains("failed"),
            returned_in_flight,
            claimed,
            still_counted,
            runtime.sent(),
            handle.end_answer_owed(interaction).is_some(),
        ),
        ended,
        interaction,
        sender,
    )
}

/// What every one of the four ends leaves: it answers at the bound of its
/// pass with the claimed answer's send still in flight and counted for the
/// session, and once the transport answers, the answer is sent, once.
fn answered_at_the_bound_and_sent_once(interaction: PeerCorrelationId, sender: PeerId) -> Ended {
    (
        true,
        true,
        1,
        true,
        vec![(interaction, sender, PeerInputEndOutcome::EndedUnfinished)],
        false,
    )
}

const ENDED: &str = "(the end answered without a failure, it returned while the send was in \
                     flight, answers claimed by then, the send was still counted for the session \
                     after the end had returned, answers sent once the transport had answered, \
                     the answer still owed)";

/// A STOP WHOSE SEND OUTLASTS THE BOUND OF A PASS. A stop that leaves the
/// registration standing makes a marked message's answer owed and its
/// cleanup claims it; the transport answers only after more than the bound.
///
/// - The stop answers while the send is in flight: the row gives it a
///   little more than the bound of a pass, with the transport parked.
/// - The send is not cut at the bound: it is still counted for the session,
///   and once the transport answers, the answer is sent, once.
#[tokio::test]
async fn a_stop_does_not_cut_a_claimed_answers_send_at_the_bound_of_its_pass() {
    let (ended, answer, interaction, sender) =
        teardown_with_the_transport_parked_past_the_bound(Teardown::Stop).await;
    assert_eq!(
        ended,
        answered_at_the_bound_and_sent_once(interaction, sender),
        "{ENDED}; the stop's answer: {answer}"
    );
}

/// AN UNREGISTER WHOSE SEND OUTLASTS THE BOUND OF A PASS. The unregister
/// makes a marked message's answer owed and the pass it owns claims it; the
/// transport answers only after more than the bound.
///
/// - The unregister answers while the send is in flight: the row gives it
///   a little more than the bound of a pass, with the transport parked.
/// - The send is not cut at the bound: it is still counted for the session
///   with its registration gone, and once the transport answers, the answer
///   is sent, once.
#[tokio::test]
async fn an_unregister_does_not_cut_a_claimed_answers_send_at_the_bound_of_its_pass() {
    let (ended, answer, interaction, sender) =
        teardown_with_the_transport_parked_past_the_bound(Teardown::Unregister).await;
    assert_eq!(
        ended,
        answered_at_the_bound_and_sent_once(interaction, sender),
        "{ENDED}; the unregister's answer: {answer}"
    );
}

/// A DESTROY WHOSE SEND OUTLASTS THE BOUND OF A PASS. The destroy makes a
/// marked message's answer owed and the pass it owns claims it; the
/// transport answers only after more than the bound.
///
/// - The destroy answers while the send is in flight: the row gives it a
///   little more than the bound of a pass, with the transport parked.
/// - The send is not cut at the bound: it is still counted for the session
///   with its runtime destroyed, and once the transport answers, the answer
///   is sent, once.
#[tokio::test]
async fn a_destroy_does_not_cut_a_claimed_answers_send_at_the_bound_of_its_pass() {
    let (ended, answer, interaction, sender) =
        teardown_with_the_transport_parked_past_the_bound(Teardown::Destroy).await;
    assert_eq!(
        ended,
        answered_at_the_bound_and_sent_once(interaction, sender),
        "{ENDED}; the destroy's answer: {answer}"
    );
}

/// A RETIRED SWEEP WHOSE SEND OUTLASTS THE BOUND OF A PASS. The sweep of a
/// retired runtime makes a marked message's answer owed and the pass it
/// owns claims it; the transport answers only after more than the bound.
///
/// - The sweep answers while the send is in flight: the row gives it a
///   little more than the bound of a pass, with the transport parked.
/// - The send is not cut at the bound: it is still counted for the session,
///   and once the transport answers, the answer is sent, once.
#[tokio::test]
async fn a_retired_sweep_does_not_cut_a_claimed_answers_send_at_the_bound_of_its_pass() {
    let (ended, answer, interaction, sender) =
        teardown_with_the_transport_parked_past_the_bound(Teardown::RetiredSweep).await;
    assert_eq!(
        ended,
        answered_at_the_bound_and_sent_once(interaction, sender),
        "{ENDED}; the sweep's answer: {answer}"
    );
}
