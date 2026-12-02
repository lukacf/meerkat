//! A brief and attachments on one message.
//!
//! The send tool reads both optional arguments with one private reader, so a
//! message can carry both delivery marks. Either mark that does not read
//! refuses the call before anything is sent: the message never goes out with
//! only the other one.

use super::*;
use crate::mcp::tools::ToolContext;

/// The tool context of the pair's sender without its runtime: a send through
/// the router alone, which reads the same blob store.
fn without_a_runtime(pair: &Pair) -> ToolContext {
    ToolContext {
        router: Arc::clone(&pair.context.router),
        trusted_peers: pair.context.trusted_peers.clone(),
        runtime: None,
    }
}

/// A `send_message` with `brief` and `attachments` reaches the receiver's
/// queue claim with both marks, and the answer names both as taken in the
/// one fixed order, through the runtime and without one.
#[tokio::test]
async fn a_brief_and_attachments_on_one_message_are_both_carried_and_both_answered() {
    for with_runtime in [true, false] {
        let pair = sender_and_listening_receiver(Some(senders_store())).await;
        let context = if with_runtime {
            None
        } else {
            Some(without_a_runtime(&pair))
        };
        let context = context.as_ref().unwrap_or(&pair.context);

        let received = receive(&pair);
        let sent = handle_tools_call_with_context(
            context,
            "send_message",
            &send_arguments(
                &pair,
                "the report, as it stands now",
                json!({
                    "brief": { "topic": "report" },
                    "attachments": [{ "blob_id": DOCUMENT, "name": "report.pdf" }],
                }),
            ),
            &ToolDispatchContext::default(),
        )
        .await
        .expect("the message is sent with both marks");
        let (marks, body, _image) = taken(received).await;

        assert_eq!(body, "the report, as it stands now");
        assert_eq!(
            marks.brief.as_ref().map(|brief| brief.topic.as_str()),
            Some("report"),
            "with a runtime: {with_runtime}"
        );
        let attachments = marks.attachments.as_deref().unwrap_or_default();
        assert_eq!(
            attachments
                .iter()
                .map(|attachment| attachment.name.as_deref())
                .collect::<Vec<_>>(),
            [Some("report.pdf")],
            "with a runtime: {with_runtime}"
        );
        assert_eq!(
            sent["marks_delivery"],
            json!({ "taken": ["brief", "attachments"] }),
            "with a runtime: {with_runtime}: {sent}"
        );
        assert_eq!(sent.get("attachments_left_out"), None, "{sent}");
    }
}

/// With both arguments on one call, a mark that does not read refuses the
/// call whichever of the two it is, and nothing is sent: not the message
/// with the other mark alone, and not the message without any.
#[tokio::test]
async fn a_mark_that_does_not_read_refuses_a_call_with_both_and_nothing_is_sent() {
    for with_runtime in [true, false] {
        let pair = sender_and_receiver_of_one_process(Some(senders_store())).await;
        let context = if with_runtime {
            None
        } else {
            Some(without_a_runtime(&pair))
        };
        let context = context.as_ref().unwrap_or(&pair.context);
        let refused = async |extra: Value| match handle_tools_call_typed(
            context,
            "send_message",
            &send_arguments(&pair, "the report, as it stands now", extra),
            &ToolDispatchContext::default(),
        )
        .await
        {
            Err(CommsToolCallError::InvalidArguments(reason)) => reason,
            other => panic!("the call is refused as invalid arguments: {other:?}"),
        };

        // The brief does not read; the attachment is one the store holds.
        let of_the_brief = refused(json!({
            "brief": { "topic": " report" },
            "attachments": [{ "blob_id": DOCUMENT, "name": "report.pdf" }],
        }))
        .await;
        assert!(
            of_the_brief.contains("brief.topic"),
            "with a runtime: {with_runtime}: {of_the_brief}"
        );
        assert_eq!(pair.receiver_queue_depth().await, 0);

        // The brief reads; the attachment names a blob the store does not hold.
        let of_the_attachment = refused(json!({
            "brief": { "topic": "report" },
            "attachments": [{ "blob_id": "sha256:attachment-not-held" }],
        }))
        .await;
        assert_eq!(
            of_the_attachment,
            "attachment_not_readable: attachment 0 is not readable here; nothing was sent",
            "with a runtime: {with_runtime}"
        );
        assert_eq!(pair.receiver_queue_depth().await, 0);

        // The brief reads; the attachments cannot travel with a steered message.
        let mut steered = send_arguments(
            &pair,
            "the report, as it stands now",
            json!({
                "brief": { "topic": "report" },
                "attachments": [{ "blob_id": DOCUMENT }],
            }),
        );
        steered["handling_mode"] = json!("steer");
        let of_the_steer = match handle_tools_call_typed(
            context,
            "send_message",
            &steered,
            &ToolDispatchContext::default(),
        )
        .await
        {
            Err(CommsToolCallError::InvalidArguments(reason)) => reason,
            other => panic!("the call is refused as invalid arguments: {other:?}"),
        };
        assert!(
            of_the_steer.starts_with("invalid attachments:"),
            "with a runtime: {with_runtime}: {of_the_steer}"
        );
        assert_eq!(pair.receiver_queue_depth().await, 0);
    }
}
