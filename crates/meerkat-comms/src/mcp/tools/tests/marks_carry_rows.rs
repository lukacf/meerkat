//! Every place that hands a peer message's optional delivery marks on, from
//! a send to the receiver's claim in process, carries them unchanged: the
//! marked send through the comms runtime, plain and fenced, the send of a
//! message whose blocks are rebuilt for the transport, the receiver's queue
//! claim, and the send without a runtime. The command, the signed kind, the
//! interaction content and the receipt keep their released forms.

use super::*;
use meerkat_core::comms::{PeerAttachment, PeerBrief, PeerBriefTopic, PeerMessageMarks};

fn both_marks() -> PeerMessageMarks {
    PeerMessageMarks::default()
        .with_brief(PeerBrief::new(
            PeerBriefTopic::parse("status").expect("a topic"),
        ))
        .with_attachments(vec![PeerAttachment::too_large(
            Some("report.pdf".to_string()),
            "application/pdf",
            7_000_000,
            1_048_576,
        )])
}

fn command(
    peer_id: meerkat_core::comms::PeerId,
    blocks: Option<Vec<meerkat_core::types::ContentBlock>>,
) -> CommsCommand {
    CommsCommand::PeerMessage {
        to: meerkat_core::comms::PeerRoute::new(peer_id),
        body: "status: all done".to_string(),
        blocks,
        content_taint: None,
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        objective_id: None,
        in_reply_to: None,
    }
}

/// The receiver's next queue claim: the marks it holds, then the candidate
/// the runtime finalizes from it.
fn spawn_claim_read(
    receiver: Arc<CommsRuntime>,
    finalizer: Arc<meerkat_runtime::TestPeerIngressRuntimeFinalizer>,
) -> tokio::task::JoinHandle<(
    PeerMessageMarks,
    meerkat_core::interaction::PeerInputCandidate,
)> {
    tokio::spawn(async move {
        let claim = loop {
            if let Some(claim) =
                CoreCommsRuntime::claim_classified_inbox_interaction(receiver.as_ref())
                    .await
                    .expect("test runtime claim surface must be available")
            {
                break claim;
            }
            tokio::task::yield_now().await;
        };
        let marks = claim.message_marks().clone();
        let candidate = finalizer
            .finalize(claim)
            .await
            .expect("the runtime finalizes the exact claim");
        (marks, candidate)
    })
}

/// A marked send through the comms runtime reaches the receiver's queue
/// claim with both marks, and the interaction content is the released form.
#[tokio::test]
async fn a_marked_send_through_the_runtime_carries_the_marks_to_the_receivers_claim() {
    let (_ctx, peer_id, sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    let read = spawn_claim_read(receiver, finalizer);

    let marked =
        CoreCommsRuntime::send_marked(sender.as_ref(), command(peer_id, None), both_marks(), None)
            .await
            .expect("the runtime sends the marked message");
    assert!(
        matches!(marked.receipt, SendReceipt::PeerMessageSent { .. }),
        "{:?}",
        marked.receipt
    );
    // The receipt says what the receiver took: both marks.
    assert_eq!(
        marked.marks_delivery.taken,
        Some(vec![
            meerkat_core::comms::PeerMessageMember::Brief,
            meerkat_core::comms::PeerMessageMember::Attachments,
        ])
    );
    assert_eq!(
        marked
            .marks_delivery
            .took(&meerkat_core::comms::PeerMessageMember::Brief),
        Some(true)
    );

    let (marks, candidate) = read.await.expect("claim task");
    assert_eq!(marks, both_marks());
    assert!(
        matches!(
            &candidate.interaction.content,
            meerkat_core::InteractionContent::Message { body, .. } if body == "status: all done"
        ),
        "{:?}",
        candidate.interaction.content
    );
}

/// A fenced message to a member that is not placed where the fence says: the
/// receiver refuses it, after building its claim.
fn unplaced_recipient() -> meerkat_core::comms::PeerRecipientIncarnation {
    meerkat_core::comms::PeerRecipientIncarnation {
        mob_id: "mob".to_string(),
        agent_identity: "worker".to_string(),
        host_id: "host".to_string(),
        binding_generation: 1,
        member_session_id: "different-session".to_string(),
        generation: 1,
        fence_token: 7,
    }
}

fn fenced_command(
    peer_id: meerkat_core::comms::PeerId,
    expected_recipient: meerkat_core::comms::PeerRecipientIncarnation,
) -> CommsCommand {
    CommsCommand::IncarnationFencedPeerMessage {
        to: meerkat_core::comms::PeerRoute::new(peer_id),
        body: "fenced work".to_string(),
        blocks: None,
        content_taint: None,
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        objective_id: None,
        expected_recipient,
    }
}

/// A marked fenced message through the comms runtime, to a receiver placed
/// as the member its fence names, reaches the receiver's queue claim with
/// both marks, and the send's receipt says both were taken.
#[tokio::test]
async fn a_marked_fenced_send_through_the_runtime_carries_the_marks_to_the_receivers_claim() {
    let (_ctx, peer_id, sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    let expected_recipient = finalizer
        .place_test_member()
        .await
        .expect("the receiving session is placed as a member");
    let read = spawn_claim_read(receiver, finalizer);
    let fenced = fenced_command(peer_id, expected_recipient);

    let send = tokio::spawn(async move {
        CoreCommsRuntime::send_marked(sender.as_ref(), fenced, both_marks(), None).await
    });

    let (marks, candidate) = read.await.expect("claim task");
    assert_eq!(marks, both_marks());
    assert!(
        matches!(
            candidate.interaction.content,
            meerkat_core::InteractionContent::IncarnationFencedMessage { .. }
        ),
        "{:?}",
        candidate.interaction.content
    );
    let marked = send
        .await
        .expect("send task")
        .expect("the fenced message is admitted");
    assert_eq!(
        marked.marks_delivery.taken,
        Some(vec![
            meerkat_core::comms::PeerMessageMember::Brief,
            meerkat_core::comms::PeerMessageMember::Attachments,
        ])
    );
}

/// A marked fenced message sent without a runtime keeps both marks.
#[tokio::test]
async fn a_marked_fenced_send_without_a_runtime_carries_the_marks() {
    let (ctx, peer_id, _sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    let read = spawn_claim_read(receiver, finalizer);

    // The fence of this send does not hold, so the send ends with the
    // receiver's durable answer; the claim was built with the marks before.
    let send = tokio::spawn(async move {
        dispatch_marked(
            &ctx,
            fenced_command(peer_id, unplaced_recipient()),
            both_marks(),
            None,
        )
        .await
    });

    let (marks, candidate) = read.await.expect("claim task");
    assert_eq!(marks, both_marks());
    assert!(matches!(
        candidate.interaction.content,
        meerkat_core::InteractionContent::IncarnationFencedMessage { .. }
    ));
    let _ = send.await.expect("send task");
}

/// A message with blocks is rebuilt for the transport before it is sent;
/// the marks ride beside the rebuilt message.
#[tokio::test]
async fn a_marked_message_with_blocks_keeps_the_marks_when_it_is_rebuilt_for_the_transport() {
    let (_ctx, peer_id, sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    let read = spawn_claim_read(receiver, finalizer);
    let blocks = vec![meerkat_core::types::ContentBlock::Text {
        text: "status: all done".to_string(),
    }];

    CoreCommsRuntime::send_marked(
        sender.as_ref(),
        command(peer_id, Some(blocks)),
        both_marks(),
        None,
    )
    .await
    .expect("the runtime sends the marked message");

    let (marks, candidate) = read.await.expect("claim task");
    assert!(
        matches!(
            &candidate.interaction.content,
            meerkat_core::InteractionContent::Message {
                blocks: Some(_),
                ..
            }
        ),
        "the message arrives with its blocks: {:?}",
        candidate.interaction.content
    );
    assert_eq!(marks, both_marks());
}

/// A marked message sent by a tool context that has a runtime goes through
/// the runtime's marked send.
#[tokio::test]
async fn a_marked_dispatch_with_a_runtime_carries_the_marks() {
    let (mut ctx, peer_id, sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    ctx.runtime = Some(RuntimeCommsCommandHandle::new(sender));
    let read = spawn_claim_read(receiver, finalizer);

    dispatch_marked(&ctx, command(peer_id, None), both_marks(), None)
        .await
        .expect("the send through the runtime is delivered");

    let (marks, _candidate) = read.await.expect("claim task");
    assert_eq!(marks, both_marks());
}

/// A marked message sent without a runtime, straight through the router,
/// keeps both marks.
#[tokio::test]
async fn a_marked_send_without_a_runtime_carries_the_marks() {
    let (ctx, peer_id, _sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    let read = spawn_claim_read(receiver, finalizer);

    dispatch_marked(&ctx, command(peer_id, None), both_marks(), None)
        .await
        .expect("the send without a runtime is delivered");

    let (marks, _candidate) = read.await.expect("claim task");
    assert_eq!(marks, both_marks());
}

/// Marks come from what the sender's runtime carried beside the signed
/// envelope only, never from the body: a message whose body text spells out
/// marks, sent without any, leaves the receiver's claim without a mark and
/// its body as it was written.
#[tokio::test]
async fn a_body_that_claims_marks_leaves_the_receivers_claim_without_any() {
    let (_ctx, peer_id, sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    let read = spawn_claim_read(receiver, finalizer);
    let claiming_body = serde_json::json!({
        "marks": both_marks(),
        "brief": { "topic": "status" },
    })
    .to_string();
    let command = CommsCommand::PeerMessage {
        to: meerkat_core::comms::PeerRoute::new(peer_id),
        body: claiming_body.clone(),
        blocks: None,
        content_taint: None,
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        objective_id: None,
        in_reply_to: None,
    };

    CoreCommsRuntime::send(sender.as_ref(), command)
        .await
        .expect("the runtime sends the message");

    let (marks, candidate) = read.await.expect("claim task");
    assert!(marks.is_empty(), "{marks:?}");
    assert!(
        matches!(
            &candidate.interaction.content,
            meerkat_core::InteractionContent::Message { body, .. } if *body == claiming_body
        ),
        "{:?}",
        candidate.interaction.content
    );
}

/// A send without a mark leaves the receiver's claim without any, and a
/// mark on a command that is not a peer message is refused by the runtime
/// and by the send without one: a request or a lifecycle notice is never
/// sent with marks, and never sent without the marks it was given.
#[tokio::test]
async fn an_unmarked_send_carries_no_mark_and_only_a_peer_message_takes_one() {
    let (ctx, peer_id, sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    let read = spawn_claim_read(receiver, finalizer);

    // A send given no mark through the marked send is the plain send: the
    // claim holds no mark and the receipt names none as taken.
    let unmarked = CoreCommsRuntime::send_marked(
        sender.as_ref(),
        command(peer_id, None),
        PeerMessageMarks::default(),
        None,
    )
    .await
    .expect("the runtime sends the message");
    assert!(unmarked.marks_delivery.is_empty());
    let (marks, _candidate) = read.await.expect("claim task");
    assert!(marks.is_empty(), "{marks:?}");

    let lifecycle = CommsCommand::PeerLifecycle {
        to: meerkat_core::comms::PeerRoute::new(peer_id),
        kind: meerkat_core::comms::PeerLifecycleKind::PeerAdded,
        params: serde_json::json!({}),
    };
    let refused =
        CoreCommsRuntime::send_marked(sender.as_ref(), lifecycle.clone(), both_marks(), None).await;
    assert!(
        matches!(refused, Err(SendError::Validation(_))),
        "{refused:?}"
    );
    let request = CommsCommand::PeerRequest {
        to: meerkat_core::comms::PeerRoute::new(peer_id),
        intent: "review".to_string(),
        params: serde_json::json!({}),
        blocks: None,
        content_taint: None,
        handling_mode: meerkat_core::types::HandlingMode::Queue,
        objective_id: None,
        stream: meerkat_core::comms::InputStreamMode::None,
    };
    let refused = CoreCommsRuntime::send_marked(sender.as_ref(), request, both_marks(), None).await;
    assert!(
        matches!(refused, Err(SendError::Validation(_))),
        "{refused:?}"
    );

    let refused = dispatch_marked(&ctx, lifecycle, both_marks(), None).await;
    assert!(refused.is_err(), "{refused:?}");
}
