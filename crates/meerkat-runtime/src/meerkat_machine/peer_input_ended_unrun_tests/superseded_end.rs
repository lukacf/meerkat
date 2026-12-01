//! A peer input and the two ends that are no abandon and no run: superseded
//! and coalesced.
//!
//! The machine's arm for a plain message whose input ended names three
//! phases: a run finished with it, a later input superseded it, or an
//! aggregate absorbed it. Nothing is owed for such a message and its
//! sender's record ends.
//!
//! - A later plain message under the same supersession key supersedes an
//!   earlier one that is still unread. The ingress projection gives a key
//!   only to a brief, a message its sender marked as its latest word on a
//!   topic, and the key names that sender. The earlier message ends
//!   superseded: it is answered to nobody and its sender's record ends.
//! - A later request under the same key displaces nothing: no admission
//!   supersedes a request, so both stay queued, both records stand, and
//!   each ends on its own.
//! - Only the progress of a peer response coalesces (the admission arm
//!   `peer_response_progress`), and the machine records neither a requester
//!   nor a sender for a response's progress.
//!
//! Both of the first two are in
//! [`a_later_message_under_one_key_supersedes_and_a_request_displaces_nothing`].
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
/// - A second REQUEST displaces nothing: both inputs stay queued, nothing is
///   owed and nothing is sent, and the machine holds a record for each. The
///   retire that follows ends both without a run: each is answered, once,
///   under its own id.
/// - A second MESSAGE supersedes the first: the first ends superseded with
///   no attempt and no run, nothing is owed for it, nothing is sent and its
///   sender's record ends; the second stays queued with its record. The
///   retire that follows ends the second alone, answered once under its id.
#[tokio::test]
async fn a_later_message_under_one_key_supersedes_and_a_request_displaces_nothing() {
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
                match kind {
                    Kind::Request => "Queued, attempts 0, run on record false".to_string(),
                    Kind::Message => "Superseded, attempts 0, run on record false".to_string(),
                },
                "Queued, attempts 0, run on record false".to_string(),
                [None, None],
                match kind {
                    Kind::Request => [true, true],
                    Kind::Message => [false, true],
                },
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
                match kind {
                    Kind::Request => "retired, 2 abandoned".to_string(),
                    Kind::Message => "retired, 1 abandoned".to_string(),
                },
                match kind {
                    Kind::Request => vec![
                        (first, sender, PeerInputEndOutcome::EndedWithoutRun),
                        (second, sender, PeerInputEndOutcome::EndedWithoutRun),
                    ],
                    Kind::Message => vec![(second, sender, PeerInputEndOutcome::EndedWithoutRun)],
                },
                [None, None],
                [false, false],
            ),
            "{kind:?} at the retire: (the retire's answer, answers sent with the first's first, \
             the answers still owed for the two, their records left)"
        );
    }
}

/// THE CONTRAST: AN EARLIER MESSAGE A RUN HAS TAKEN STAYS. A peer sends a
/// plain message, a run takes it, and the peer then sends another under the
/// same supersession key. The first is no longer unread: it stays with its
/// run and does not end. The second waits behind it. Both records stand,
/// nothing is owed and nothing is sent.
#[tokio::test]
async fn a_later_message_under_one_key_does_not_supersede_one_a_run_has_taken() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let first = PeerCorrelationId::new();
    let second = PeerCorrelationId::new();
    let queued = "Queued, attempts 0, run on record false";

    let first_input =
        admit_with_the_key(&machine, &session_id, &handle, Kind::Message, first, sender).await;
    take_into_a_run(&machine, &session_id).await;
    let taken = stored(&machine, &session_id, &first_input).await;
    assert_ne!(taken, queued, "a run took the first message");

    let second_input = admit_with_the_key(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        second,
        sender,
    )
    .await;
    assert_eq!(
        (
            stored(&machine, &session_id, &first_input).await,
            stored(&machine, &session_id, &second_input).await,
            [first, second].map(|interaction| handle.end_answer_owed(interaction)),
            [first, second].map(|interaction| handle.inbound_message_sender(interaction).is_some()),
            runtime.sent(),
        ),
        (
            taken,
            queued.to_string(),
            [None, None],
            [true, true],
            Vec::new(),
        ),
        "after the second message: (the first's stored input as the run left it, the second's, \
         the answers owed for the two, their records left, answers sent)"
    );
}

/// ANOTHER AUTHORITY BATCH STAYS. Two plain messages of one peer under one
/// supersession key, admitted for two different requesters: inputs of
/// different requesters never share a run, and the later one does not end
/// the earlier one either. Both stay queued, each with its record.
#[tokio::test]
async fn a_later_message_under_one_key_leaves_one_of_another_requester_in_place() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let sender = PeerId::new();
    let queued = "Queued, attempts 0, run on record false";
    let requester = |name: &str| {
        meerkat_core::PrincipalRef::in_domain(
            meerkat_core::PrincipalKind::ServiceAccount,
            name,
            meerkat_core::TrustDomainId::new("native-test").expect("a trust domain"),
        )
        .expect("a qualified principal")
    };

    let mut inputs = Vec::new();
    let mut interactions = Vec::new();
    for name in ["one", "other"] {
        let interaction = PeerCorrelationId::new();
        handle
            .message_received(interaction, sender)
            .expect("the inbound message's sender is recorded");
        let mut input = with_the_key(peer_input(Kind::Message, interaction, sender));
        input.header_mut().requester = Some(requester(name));
        let (input_id, _waiter) = accept(&machine, &session_id, input).await;
        inputs.push(input_id);
        interactions.push(interaction);
    }

    assert_eq!(
        (
            stored(&machine, &session_id, &inputs[0]).await,
            stored(&machine, &session_id, &inputs[1]).await,
            [interactions[0], interactions[1]]
                .map(|interaction| handle.inbound_message_sender(interaction).is_some()),
        ),
        (queued.to_string(), queued.to_string(), [true, true]),
        "(the first's stored input, the second's, their records left)"
    );
}
