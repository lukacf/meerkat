//! Ends that answer nothing, and answers that stay owed: the explicit gaps.
//!
//! An answer for an accepted peer input that ended is the machine's fact
//! while it is owed, and it is held in memory only. It leaves when the
//! machine's shell hands it to the transport: at the input's own end by its
//! completion bridge, or at the next retire, destroy, stop, retired sweep or
//! unregister of the same registration, if one comes. Nothing else sends it
//! and nothing persists it, so these paths lose it or leave it, and each is
//! stated here as it is:
//!
//! - a degraded registration is discarded and reloaded from its store with
//!   no stop, retire or unregister: nothing is sent, and its successor holds
//!   no record of the peers its accepted inputs came from
//!   ([`a_degraded_registration_is_discarded_and_its_senders_read_nothing`]);
//! - the pass that sends what is owed at an end is bounded: an answer the
//!   runtime does not hand off within the bound is not sent at that end and
//!   stays owed, in memory, for the next end of the same registration
//!   ([`an_answer_not_handed_off_within_the_bound_stays_owed_for_the_next_end`]);
//! - a registration whose drain serves no runtime has no sender at its
//!   unregister: the entry is left and its handles are closed
//!   (`an_unrun_end_owes_one_answer` in the parent module, at its
//!   unregister end).
//!
//! A process that restarts or dies holds none of these records afterwards:
//! that is the same loss as the first, without a successor in the process.

use super::*;

/// THE DEGRADED RELOAD. A store-backed session accepts a peer request and a
/// plain peer message, queued and never taken by a run. Its registration
/// then needs a durability reload and is discarded: the reload persists no
/// stop, retirement or abandonment and puts a cold registration in its
/// place. Nothing is owed and nothing is sent at the discard. The successor
/// holds no record of the peers the two inputs came from, so when it ends
/// what it recovered of them, nothing is owed either: their senders read
/// nothing.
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
    let recovered = (
        stored(&machine, &session_id, &request_input).await,
        stored(&machine, &session_id, &message_input).await,
    );
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let reset = crate::traits::RuntimeControlPlane::reset(machine.as_ref(), &runtime_id)
        .await
        .map(|report| format!("reset, {} abandoned", report.inputs_abandoned))
        .unwrap_or_else(|error| format!("reset failed: {error}"));
    assert_eq!(
        (
            runtime.sent(),
            successor.end_answer_owed(request),
            successor.end_answer_owed(message),
        ),
        (Vec::new(), None, None),
        "after the successor ended what it recovered ({recovered:?}; {reset}): (answers \
         sent, owed for the request, owed for the message)"
    );
}

/// The runtime a session's drain serves, whose send of an owed answer does
/// not return while `stalled` holds, and answers as `RecordingAnswers` does
/// once it is cleared.
struct StallingAnswers {
    notify: Arc<crate::tokio::sync::Notify>,
    peer_handle: Arc<dyn PeerInteractionHandle>,
    stalled: std::sync::atomic::AtomicBool,
    sent: std::sync::Mutex<Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)>>,
}

impl StallingAnswers {
    fn sent(&self) -> Vec<(PeerCorrelationId, PeerId, PeerInputEndOutcome)> {
        self.sent
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

#[async_trait::async_trait]
impl meerkat_core::agent::CommsRuntime for StallingAnswers {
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
        if self.stalled.load(std::sync::atomic::Ordering::Acquire) {
            std::future::pending::<()>().await;
        }
        let corr_id = PeerCorrelationId::from_uuid(in_reply_to.0);
        let Some(owed) = self.peer_handle.end_answer_owed(corr_id) else {
            return Err(meerkat_core::comms::SendError::Validation(
                "no answer is owed".to_string(),
            ));
        };
        self.peer_handle
            .end_answer_claimed(corr_id, owed.addressee)
            .map_err(|error| meerkat_core::comms::SendError::Validation(error.to_string()))?;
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

/// THE BOUNDED PASS. A queued peer message ends without a run at a retire.
/// The runtime the session's drain serves does not hand the answer off: the
/// retire's pass stops at its bound and the retire returns. The answer is
/// not sent at that end and no later attempt is scheduled for it: it stays
/// owed, in memory. The destroy that follows is the next end of the same
/// registration; its runtime hands the answer off, and it is sent there,
/// once. Had no further end come, the sender would have read nothing.
#[tokio::test]
async fn an_answer_not_handed_off_within_the_bound_stays_owed_for_the_next_end() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = Arc::new(StallingAnswers {
        notify: Arc::new(crate::tokio::sync::Notify::new()),
        peer_handle: Arc::clone(&handle),
        stalled: std::sync::atomic::AtomicBool::new(true),
        sent: std::sync::Mutex::new(Vec::new()),
    });
    machine
        .test_authorize_direct_comms_drain_runtime(&session_id, runtime.clone())
        .await
        .expect("the drain's runtime is installed");
    let interaction = PeerCorrelationId::new();
    let sender = PeerId::new();
    let (_input_id, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        interaction,
        sender,
    )
    .await;

    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    let retired = tokio::time::timeout(
        BOUND,
        crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id),
    )
    .await
    .expect("the retire returns at the bound of its pass")
    .map(|report| report.inputs_abandoned)
    .map_err(|error| error.to_string());
    assert_eq!(
        (retired, runtime.sent(), handle.end_answer_owed(interaction)),
        (Ok(1), Vec::new(), unrun(sender)),
        "at the retire whose runtime stalled: (inputs it abandoned, answers sent, the answer \
         still owed)"
    );

    runtime
        .stalled
        .store(false, std::sync::atomic::Ordering::Release);
    crate::traits::RuntimeControlPlane::destroy(machine.as_ref(), &runtime_id)
        .await
        .map(|_| ())
        .expect("destroy");
    assert_eq!(
        (runtime.sent(), handle.end_answer_owed(interaction)),
        (
            vec![(interaction, sender, PeerInputEndOutcome::EndedWithoutRun)],
            None
        ),
        "at the destroy that followed: (answers sent, still owed)"
    );
}
