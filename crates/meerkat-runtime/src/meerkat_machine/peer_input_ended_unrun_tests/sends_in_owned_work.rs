//! The answer for an ended peer input is sent in work the runtime owns, and
//! its send is not cut.
//!
//! A pass that sends what a session owes waits for its sends for the bound
//! of a pass and then goes on. Before, it ended them at that bound: an
//! answer whose send was in flight was claimed, cut, and never sent again.
//! The rows here park the transport of a claimed answer for longer than the
//! bound and read what its caller and the answer do.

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
