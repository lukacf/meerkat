//! Every place that hands a peer message's optional delivery marks on, from
//! a send to the receiver's claim in process, carries them unchanged: the
//! marked send through the comms runtime, plain and fenced, the send of a
//! message whose blocks are rebuilt for the transport, the receiver's queue
//! claim, and the send without a runtime. The command, the signed kind, the
//! interaction content and the receipt keep their released forms.
//!
//! The `send_message` tool takes one mark from its arguments, `brief`: the
//! rows at the end show the argument reaching the claim, the answer's
//! `marks_delivery` beside the released receipt, the released answer of a
//! send without a brief, and the refusal of a brief that does not read.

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

/// The arguments of a `send_message` call that marks its message as a brief
/// on `topic`.
fn brief_arguments(peer_id: meerkat_core::comms::PeerId, topic: &str) -> Value {
    json!({
        "peer_id": peer_id,
        "body": "status: all done",
        "handling_mode": "queue",
        "brief": { "topic": topic },
    })
}

/// The keys of a tool answer, sorted.
fn answer_keys(answer: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = answer
        .as_object()
        .expect("the answer is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

/// `send_message` takes a brief: the receiver's queue claim holds the brief
/// mark with the topic the call named, and the answer says, beside the
/// released receipt, that the receiver took it.
#[tokio::test]
async fn the_send_tool_takes_a_brief_and_the_answer_says_the_receiver_took_it() {
    let (mut ctx, peer_id, sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    ctx.runtime = Some(RuntimeCommsCommandHandle::new(sender));
    let read = spawn_claim_read(receiver, finalizer);

    let answer = handle_tools_call(&ctx, "send_message", &brief_arguments(peer_id, "status"))
        .await
        .expect("the marked send is delivered");

    let (marks, candidate) = read.await.expect("claim task");
    assert_eq!(
        marks,
        PeerMessageMarks::default().with_brief(PeerBrief::new(
            PeerBriefTopic::parse("status").expect("a topic")
        )),
        "the claim holds the brief the call named and no other mark"
    );
    assert!(
        matches!(
            &candidate.interaction.content,
            meerkat_core::InteractionContent::Message { body, .. } if body == "status: all done"
        ),
        "{:?}",
        candidate.interaction.content
    );
    assert_eq!(
        answer_keys(&answer),
        ["kind", "marks_delivery", "receipt", "status"],
        "{answer}"
    );
    assert_eq!(answer["marks_delivery"], json!({ "taken": ["brief"] }));
    assert_eq!(answer["status"], "sent");
    assert!(answer["receipt"].is_object(), "{answer}");
}

/// The same call from a tool context without a runtime: the brief reaches
/// the receiver's claim and the answer says what the receiver took.
#[tokio::test]
async fn the_send_tool_takes_a_brief_without_a_runtime() {
    let (ctx, peer_id, _sender, receiver, finalizer) =
        make_runtime_less_inproc_delivery_pair().await;
    let read = spawn_claim_read(receiver, finalizer);

    let answer = handle_tools_call(&ctx, "send_message", &brief_arguments(peer_id, "status"))
        .await
        .expect("the marked send is delivered");

    let (marks, _candidate) = read.await.expect("claim task");
    assert_eq!(
        marks.brief.as_ref().map(|brief| brief.topic.as_str()),
        Some("status")
    );
    assert_eq!(marks.attachments, None);
    assert_eq!(answer["marks_delivery"], json!({ "taken": ["brief"] }));
}

/// A send without a brief answers the released shape: no key beside
/// `status`, `kind` and `receipt`, with and without a runtime.
#[tokio::test]
async fn a_send_without_a_brief_answers_the_released_shape() {
    for with_runtime in [true, false] {
        let (mut ctx, peer_id, sender, receiver, finalizer) =
            make_runtime_less_inproc_delivery_pair().await;
        if with_runtime {
            ctx.runtime = Some(RuntimeCommsCommandHandle::new(sender));
        }
        let read = spawn_claim_read(receiver, finalizer);

        let answer = handle_tools_call(
            &ctx,
            "send_message",
            &json!({
                "peer_id": peer_id,
                "body": "status: all done",
                "handling_mode": "queue",
            }),
        )
        .await
        .expect("the send is delivered");

        let (marks, _candidate) = read.await.expect("claim task");
        assert!(marks.is_empty(), "{marks:?}");
        assert_eq!(
            answer_keys(&answer),
            ["kind", "receipt", "status"],
            "{answer}"
        );
    }
}

/// A brief whose topic does not read is refused as an argument the caller
/// can correct, and nothing is sent: not the message without its mark
/// either.
#[tokio::test]
async fn a_brief_whose_topic_does_not_read_is_refused_and_nothing_is_sent() {
    let too_long = "t".repeat(129);
    for (topic, with_runtime) in [
        ("", true),
        (" status", true),
        (too_long.as_str(), true),
        ("", false),
    ] {
        let (mut ctx, peer_id, sender, receiver, _finalizer) =
            make_runtime_less_inproc_delivery_pair().await;
        if with_runtime {
            ctx.runtime = Some(RuntimeCommsCommandHandle::new(sender));
        }

        let refused = handle_tools_call_typed(
            &ctx,
            "send_message",
            &brief_arguments(peer_id, topic),
            &ToolDispatchContext::default(),
        )
        .await;
        assert!(
            matches!(
                &refused,
                Err(CommsToolCallError::InvalidArguments(reason)) if reason.contains("brief.topic")
            ),
            "topic {topic:?}: {refused:?}"
        );
        let claim = CoreCommsRuntime::claim_classified_inbox_interaction(receiver.as_ref())
            .await
            .expect("test runtime claim surface must be available");
        assert!(
            claim.is_none(),
            "topic {topic:?}: nothing reached the receiver"
        );
    }
}

/// A `brief` that is not an object with a topic is refused as well: the
/// call is never sent as an unmarked message.
#[tokio::test]
async fn a_brief_of_another_shape_is_refused_and_nothing_is_sent() {
    for brief in [json!("status"), json!({}), json!({ "topic": 7 })] {
        let (mut ctx, peer_id, sender, receiver, _finalizer) =
            make_runtime_less_inproc_delivery_pair().await;
        ctx.runtime = Some(RuntimeCommsCommandHandle::new(sender));
        let mut arguments = brief_arguments(peer_id, "status");
        arguments["brief"] = brief.clone();

        let refused = handle_tools_call(&ctx, "send_message", &arguments).await;
        assert!(refused.is_err(), "brief {brief}: {refused:?}");
        let claim = CoreCommsRuntime::claim_classified_inbox_interaction(receiver.as_ref())
            .await
            .expect("test runtime claim surface must be available");
        assert!(
            claim.is_none(),
            "brief {brief}: nothing reached the receiver"
        );
    }
}

/// The schema of `send_message` is the released input's schema and the two
/// optional properties that set a delivery mark, `brief` and `attachments`:
/// every released property and the list of required ones are unchanged, and
/// no other property is added.
#[test]
fn the_send_tool_schema_is_the_released_one_and_the_two_optional_marks() {
    let released = schema_for::<SendMessageInput>();
    let tools = tools_list();
    let schema = tools
        .iter()
        .find(|tool| tool["name"] == "send_message")
        .map(|tool| &tool["inputSchema"])
        .expect("the send_message tool");

    let mut properties = schema["properties"]
        .as_object()
        .expect("properties")
        .clone();
    let brief = properties.remove("brief").expect("the brief property");
    let attachments = properties
        .remove("attachments")
        .expect("the attachments property");
    assert_eq!(
        Value::Object(properties),
        released["properties"],
        "the released properties are unchanged and nothing else is added"
    );
    assert_eq!(schema["required"], released["required"]);
    assert_eq!(schema["type"], released["type"]);
    let brief_text = brief.to_string();
    assert!(brief_text.contains("topic"), "{brief_text}");
    let attachments_text = attachments.to_string();
    assert!(attachments_text.contains("blob_id"), "{attachments_text}");
}

/// The send tools tell a model how to read `marks_delivery`: which messages
/// answer it, that a mark not listed was not taken, that the empty value
/// means the receiver named nothing, and that taken is not readable. Without
/// these sentences a model cannot tell the forms apart.
#[test]
fn the_send_tools_say_how_to_read_marks_delivery() {
    let tools = tools_list();
    let description = |name: &str| -> String {
        tools
            .iter()
            .find(|tool| tool["name"] == name)
            .and_then(|tool| tool["description"].as_str())
            .expect("the tool's description")
            .to_string()
    };

    let send = description("send_message");
    for said in [
        "an attachment that is not an inline image carried in the message itself, answers marks_delivery",
        "a mark you sent that is not listed was not taken",
        "{} means the receiver named nothing",
        "not that it can read the file",
        "A result without marks_delivery carried no brief and no such attachment",
    ] {
        assert!(send.contains(said), "{said}: {send}");
    }
    let reply = description("reply_to_peer");
    assert!(
        reply.contains("marks_delivery in the result reads as for send_message"),
        "{reply}"
    );
}
