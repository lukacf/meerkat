//! A peer input and the two ends that are no abandon and no run: superseded
//! and coalesced.
//!
//! The machine's arm for a plain message whose input ended names three
//! phases: a run finished with it, a later input superseded it, or an
//! aggregate absorbed it. Nothing is owed for such a message and its
//! sender's record ends. Only the first of the three arises for a peer's
//! plain message or request today:
//!
//! - no admission supersedes a queued input: the machine's admission plan
//!   names an existing queued input only to coalesce it;
//! - only the progress of a peer response coalesces (the admission arm
//!   `peer_response_progress`), and the machine records neither a requester
//!   nor a sender for a response's progress.
//!
//! So a later message or request under the same supersession key displaces
//! nothing: both inputs stay queued, both records stand, and each ends on
//! its own
//! ([`a_later_peer_input_under_the_same_supersession_key_displaces_nothing`]).
//! The consumed arm has its row in the comms drain's rows.

use super::*;

const KEY: &str = "the same subject";

fn with_the_key(mut input: Input) -> Input {
    if let Input::Peer(peer) = &mut input {
        peer.header.supersession_key = Some(crate::identifiers::SupersessionKey::new(KEY));
    }
    input
}

/// Record the peer as ingress does, then hand the runtime the input with
/// the row's supersession key.
async fn admit_with_the_key(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
    handle: &Arc<dyn PeerInteractionHandle>,
    kind: Kind,
    interaction: PeerCorrelationId,
    from: PeerId,
) -> InputId {
    match kind {
        Kind::Request => handle
            .request_received(interaction, meerkat_core::types::HandlingMode::Queue, from)
            .expect("the inbound request is recorded"),
        Kind::Message => handle
            .message_received(interaction, from)
            .expect("the inbound message's sender is recorded"),
    }
    let (input_id, _waiter) = accept(
        machine,
        session_id,
        with_the_key(peer_input(kind, interaction, from)),
    )
    .await;
    input_id
}

/// TWO INPUTS OF ONE PEER UNDER ONE SUPERSESSION KEY. A peer sends a plain
/// message, or a request, and then another of the same kind under the same
/// supersession key while the first is still queued.
///
/// - The second displaces nothing: both inputs stay queued, nothing is owed
///   and nothing is sent, and the machine holds a record for each.
/// - The retire that follows ends both without a run: each is answered,
///   once, under its own id.
#[tokio::test]
async fn a_later_peer_input_under_the_same_supersession_key_displaces_nothing() {
    for kind in [Kind::Request, Kind::Message] {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, handle) = idle_session(&machine).await;
        let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
        let sender = PeerId::new();
        let first = PeerCorrelationId::new();
        let second = PeerCorrelationId::new();
        let first_input =
            admit_with_the_key(&machine, &session_id, &handle, kind, first, sender).await;
        let second_input =
            admit_with_the_key(&machine, &session_id, &handle, kind, second, sender).await;
        let record_left = |interaction: PeerCorrelationId| match kind {
            Kind::Request => handle.inbound_state(interaction).is_some(),
            Kind::Message => handle.inbound_message_sender(interaction).is_some(),
        };

        assert_eq!(
            (
                stored(&machine, &session_id, &first_input).await,
                stored(&machine, &session_id, &second_input).await,
                [first, second].map(|interaction| handle.end_answer_owed(interaction)),
                [first, second].map(record_left),
                runtime.sent(),
            ),
            (
                "Queued, attempts 0, run on record false".to_string(),
                "Queued, attempts 0, run on record false".to_string(),
                [None, None],
                [true, true],
                Vec::new(),
            ),
            "{kind:?} after the second input: (the first's stored input, the second's, the \
             answers owed for the two, their records left, answers sent)"
        );

        let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
        let retired = crate::traits::RuntimeControlPlane::retire(machine.as_ref(), &runtime_id)
            .await
            .map(|report| format!("retired, {} abandoned", report.inputs_abandoned))
            .unwrap_or_else(|error| format!("retire failed: {error}"));
        let mut sent = runtime.sent();
        sent.sort_by_key(|(interaction, _, _)| *interaction != first);
        assert_eq!(
            (
                retired,
                sent,
                [first, second].map(|interaction| handle.end_answer_owed(interaction)),
                [first, second].map(record_left),
            ),
            (
                "retired, 2 abandoned".to_string(),
                vec![
                    (first, sender, PeerInputEndOutcome::EndedWithoutRun),
                    (second, sender, PeerInputEndOutcome::EndedWithoutRun),
                ],
                [None, None],
                [false, false],
            ),
            "{kind:?} at the retire: (the retire's answer, answers sent with the first's first, \
             the answers still owed for the two, their records left)"
        );
    }
}
