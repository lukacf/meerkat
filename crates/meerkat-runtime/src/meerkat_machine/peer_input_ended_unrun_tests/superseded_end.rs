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

/// ANOTHER AUTHORITY BATCH STAYS. Three plain messages of one peer under one
/// supersession key: the first admitted for one requester, the second and
/// the third for another. Inputs of different requesters never share a run,
/// and a later message does not end an earlier one of another requester
/// either. The third ends the second, which is of its own requester, and
/// leaves the first, which waits ahead of both, in place with its record.
#[tokio::test]
async fn a_later_message_under_one_key_ends_only_one_of_its_own_requester() {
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
    for name in ["other", "one", "one"] {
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
            stored(&machine, &session_id, &inputs[2]).await,
            [interactions[0], interactions[1], interactions[2]]
                .map(|interaction| handle.inbound_message_sender(interaction).is_some()),
        ),
        (
            queued.to_string(),
            "Superseded, attempts 0, run on record false".to_string(),
            queued.to_string(),
            [true, false, true],
        ),
        "(the stored input of the other requester's message, of the first and of the second \
         message of one requester, their records left)"
    );
}

/// OLD, THEN NEW. A run holds the earlier message when the later one under
/// the same supersession key is accepted, so nothing is superseded: no plan
/// to supersede outlives the later message's accept step. The run then
/// fails and the earlier message returns to its lane. It is not superseded
/// then, nor when another input is accepted afterwards: both messages wait,
/// the earlier one ahead of the later one in the backlog, each with its
/// record, and nothing is owed or sent.
#[tokio::test]
async fn an_earlier_message_a_run_held_returns_ahead_of_the_later_one_and_is_not_superseded() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let runtime = RecordingAnswers::installed(&machine, &session_id, &handle).await;
    let sender = PeerId::new();
    let first = PeerCorrelationId::new();
    let second = PeerCorrelationId::new();

    let first_input =
        admit_with_the_key(&machine, &session_id, &handle, Kind::Message, first, sender).await;
    let run_id = take_into_a_run(&machine, &session_id).await;
    let second_input = admit_with_the_key(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        second,
        sender,
    )
    .await;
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

    // Another input of another peer, with no key: its accept step ends
    // nothing either.
    let other = PeerCorrelationId::new();
    let other_sender = PeerId::new();
    let (other_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        other,
        other_sender,
    )
    .await;

    let waiting: Vec<InputId> =
        <MeerkatMachine as SessionServiceRuntimeExt>::list_session_inputs(&machine, &session_id, 8)
            .await
            .expect("the session's inputs are read")
            .waiting
            .into_iter()
            .map(|row| row.input_id)
            .collect();
    assert_eq!(
        (
            stored(&machine, &session_id, &first_input).await,
            stored(&machine, &session_id, &second_input).await,
            waiting,
            [first, second].map(|interaction| handle.end_answer_owed(interaction)),
            [first, second].map(|interaction| handle.inbound_message_sender(interaction).is_some()),
            runtime.sent(),
        ),
        (
            "Queued, attempts 1, run on record false".to_string(),
            "Queued, attempts 0, run on record false".to_string(),
            vec![first_input, second_input, other_input],
            [None, None],
            [true, true],
            Vec::new(),
        ),
        "after the run failed and another input was accepted: (the first's stored input, the \
         second's, the backlog in order, the answers owed for the two, their records left, \
         answers sent)"
    );
}

/// A WAITER FOR THE SUPERSEDED INPUT'S NEXT STEP IS TOLD. The earlier
/// message ends inside the later message's accept step, which emits no
/// lifecycle effect for it, so the driver publishes that end itself. The row
/// counts the committed input steps the driver publishes: an accept that
/// ends nothing, and then the accept that supersedes the earlier message,
/// which publishes exactly one step more.
#[tokio::test]
async fn a_supersede_tells_the_waiters_of_an_inputs_next_step() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, handle) = idle_session(&machine).await;
    let sender = PeerId::new();
    let steps = driver_of(&machine, &session_id)
        .await
        .lock()
        .await
        .subscribe_input_transitions();
    let published = || *steps.borrow();

    let first_input = admit_with_the_key(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        PeerCorrelationId::new(),
        sender,
    )
    .await;
    let before_plain = published();
    let (_other_input, _waiter) = admit(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        PeerCorrelationId::new(),
        PeerId::new(),
    )
    .await;
    let plain_accept = published() - before_plain;

    let before_supersede = published();
    admit_with_the_key(
        &machine,
        &session_id,
        &handle,
        Kind::Message,
        PeerCorrelationId::new(),
        sender,
    )
    .await;
    let superseding_accept = published() - before_supersede;

    assert_eq!(
        (
            stored(&machine, &session_id, &first_input).await,
            superseding_accept,
        ),
        (
            "Superseded, attempts 0, run on record false".to_string(),
            plain_accept + 1,
        ),
        "(the earlier message's stored input, the input steps published by the accept that \
         superseded it: one more than an accept that ends nothing publishes)"
    );
}
