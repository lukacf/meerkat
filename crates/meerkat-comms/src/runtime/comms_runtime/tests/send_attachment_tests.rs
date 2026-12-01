//! What a message attaches, through the agent's own `send_message` and
//! `reply_to_peer` tools.
//!
//! An entry of the optional argument `attachments` names a blob of the
//! sender's own store. The host reads the blob's media type and size from
//! that store, never from the call, and the entry travels as a typed
//! reference in the message's marks.
//!
//! An entry may ask to be carried in the message (`inline`, for an image).
//! It is then the inline block a message carries today, unless the blob's
//! own size is over the most one message to that peer carries: then the
//! block is left out, the message is still sent, and the entry travels as
//! the typed fact that it was too large. A peer of the same process has no
//! such bound. A message that is too large for any other reason is refused
//! whole, as before.

use super::send_size_tests::{
    LIMIT, Pair, assert_answered_as_too_large, sender_and_listening_receiver,
    sender_and_receiver_of_one_process,
};
use super::*;
use crate::mcp::tools::{
    SendMessageInput, comms_tool_operation_target, handle_tools_call_with_context, tools_list,
};
use meerkat_core::comms::{
    COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY, PeerAttachment, PeerMessageMarks, PeerReplyCapability,
    PeerReplyDeliveryKind, PeerReplyDispatchContext,
};
use meerkat_core::{PeerSendKind, ToolDispatchContext, ToolOperationTarget};
use serde_json::{Value, json};

const SMALL_IMAGE: &str = "sha256:attachment-small-image";
const BIG_IMAGE: &str = "sha256:attachment-big-image";
const HALF_IMAGE: &str = "sha256:attachment-half-image";
const DOCUMENT: &str = "sha256:attachment-document";
const BIG_DOCUMENT: &str = "sha256:attachment-big-document";

/// Base64 text of eight bytes.
const SMALL_DATA: &str = "iVBORw0KGgo=";
/// Base64 text of five bytes.
const DOCUMENT_DATA: &str = "JVBERi0=";

/// Base64 text of a blob whose own size is three kibibytes over the bound.
fn data_over_the_bound() -> String {
    "A".repeat(4 * (LIMIT / 3 + 1024))
}

/// Base64 text of a blob that fits one message alone, and not twice.
fn data_of_more_than_half_a_message() -> String {
    "A".repeat(LIMIT / 10 * 6 / 4 * 4)
}

/// The size of the bytes `data` encodes.
fn decoded_len(data: &str) -> u64 {
    let padding = data.bytes().rev().take_while(|byte| *byte == b'=').count();
    u64::try_from(data.len() / 4 * 3 - padding).expect("a size")
}

/// The sender's blob store with the five blobs the rows attach.
fn senders_store() -> Arc<dyn BlobStore> {
    let store = TestBlobStore::default();
    for (id, media_type, data) in [
        (SMALL_IMAGE, "image/png", SMALL_DATA.to_string()),
        (BIG_IMAGE, "image/png", data_over_the_bound()),
        (HALF_IMAGE, "image/png", data_of_more_than_half_a_message()),
        (DOCUMENT, "application/pdf", DOCUMENT_DATA.to_string()),
        (BIG_DOCUMENT, "application/pdf", data_over_the_bound()),
    ] {
        let blob_id = BlobId::from(id.to_string());
        store.blobs.lock().insert(
            blob_id.clone(),
            BlobPayload {
                blob_id,
                media_type: media_type.to_string(),
                data,
            },
        );
    }
    Arc::new(store)
}

/// A blob store that cannot be read.
struct UnreadableStore;

#[async_trait]
impl BlobStore for UnreadableStore {
    async fn put_image(&self, _media_type: &str, _data: &str) -> Result<BlobRef, BlobStoreError> {
        Err(BlobStoreError::WriteFailed(
            "the store's volume is gone".to_string(),
        ))
    }

    async fn get(&self, _blob_id: &BlobId) -> Result<BlobPayload, BlobStoreError> {
        Err(BlobStoreError::ReadFailed(
            "the store's volume is gone".to_string(),
        ))
    }

    async fn delete(&self, _blob_id: &BlobId) -> Result<(), BlobStoreError> {
        Err(BlobStoreError::DeleteFailed(
            "the store's volume is gone".to_string(),
        ))
    }

    fn is_persistent(&self) -> bool {
        true
    }
}

/// The agent's `send_message` call to the pair's receiver with `extra`
/// arguments beside the peer, the body and the queue handling mode.
async fn send(pair: &Pair, body: &str, extra: Value) -> Result<Value, String> {
    let mut args = json!({
        "peer_id": pair.receiver_peer_id(),
        "body": body,
        "handling_mode": "queue",
    });
    for (key, value) in extra.as_object().expect("extra arguments are a map") {
        args[key] = value.clone();
    }
    handle_tools_call_with_context(
        &pair.context,
        "send_message",
        &args,
        &ToolDispatchContext::default(),
    )
    .await
}

/// The turn context of an agent that may reply to one delivery of the
/// pair's receiver.
fn reply_context(pair: &Pair) -> ToolDispatchContext {
    let context = PeerReplyDispatchContext {
        deliveries: vec![PeerReplyCapability {
            in_reply_to: meerkat_core::interaction::InteractionId(Uuid::from_u128(7)),
            peer_id: crate::router::peer_id_from_pubkey(&pair.receiver.public_key()),
            display_name: None,
            kind: PeerReplyDeliveryKind::Message,
        }],
    };
    ToolDispatchContext::default().with_turn_metadata(std::collections::BTreeMap::from([(
        COMMS_PEER_REPLY_DISPATCH_CONTEXT_KEY.to_string(),
        serde_json::to_value(&context).expect("reply context serializes"),
    )]))
}

/// The agent's `reply_to_peer` call with `args`.
async fn reply(pair: &Pair, args: Value) -> Result<Value, String> {
    handle_tools_call_with_context(&pair.context, "reply_to_peer", &args, &reply_context(pair))
        .await
}

/// The receiver's runtime taking the next message of its queue, as a
/// running member's runtime does: the marks its claim holds, the message's
/// body, and the length of its first inline image if it has one.
fn receive(pair: &Pair) -> tokio::task::JoinHandle<(PeerMessageMarks, String, Option<usize>)> {
    let runtime = Arc::clone(&pair.receiver);
    let finalizer = Arc::clone(&pair.finalizer);
    tokio::spawn(async move {
        let claim = loop {
            if let Some(claim) =
                CoreCommsRuntime::claim_classified_inbox_interaction(runtime.as_ref())
                    .await
                    .expect("the receiver's claim surface")
            {
                break claim;
            }
            tokio::task::yield_now().await;
        };
        let marks = claim.message_marks().clone();
        let interaction = finalizer
            .finalize(claim)
            .await
            .expect("the receiver's runtime takes the message")
            .interaction;
        let meerkat_core::InteractionContent::Message { body, blocks, .. } = interaction.content
        else {
            panic!("the receiver takes a message, not another kind of interaction");
        };
        let image = blocks.iter().flatten().find_map(|block| match block {
            ContentBlock::Image {
                data: ImageData::Inline { data },
                ..
            } => Some(data.len()),
            _ => None,
        });
        (marks, body, image)
    })
}

/// What `received` took, within the bound.
async fn taken(
    received: tokio::task::JoinHandle<(PeerMessageMarks, String, Option<usize>)>,
) -> (PeerMessageMarks, String, Option<usize>) {
    timeout(Duration::from_secs(30), received)
        .await
        .expect("the receiver takes the message")
        .expect("the receiver's runtime ends its take")
}

/// A reference travels as a typed fact with the name the call gives and the
/// media type and size the sender's store holds, and nothing of the blob's
/// bytes is in the message.
#[tokio::test]
async fn a_reference_travels_with_the_type_and_size_the_senders_store_holds() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let received = receive(&pair);
    send(
        &pair,
        "the report is attached",
        json!({ "attachments": [{ "blob_id": DOCUMENT, "name": "report.pdf" }] }),
    )
    .await
    .expect("the message is sent");

    let (marks, body, image) = taken(received).await;
    assert_eq!(body, "the report is attached");
    assert_eq!(image, None);
    assert_eq!(
        marks.attachments,
        Some(vec![PeerAttachment::blob(
            Some("report.pdf".to_string()),
            "application/pdf",
            decoded_len(DOCUMENT_DATA),
            BlobId::from(DOCUMENT.to_string()),
        )])
    );
}

/// A reference is a few bytes whatever the blob's size: a blob larger than
/// one message travels as a reference with its size, never as the fact that
/// it was left out.
#[tokio::test]
async fn a_reference_to_a_blob_larger_than_one_message_is_still_a_reference() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let received = receive(&pair);
    send(
        &pair,
        "the archive is attached",
        json!({ "attachments": [{ "blob_id": BIG_DOCUMENT }] }),
    )
    .await
    .expect("the message is sent");

    let (marks, _, _) = taken(received).await;
    assert_eq!(
        marks.attachments,
        Some(vec![PeerAttachment::blob(
            None,
            "application/pdf",
            decoded_len(&data_over_the_bound()),
            BlobId::from(BIG_DOCUMENT.to_string()),
        )])
    );
}

/// An image the entry asks to carry in the message, and that is under the
/// bound, travels as the inline image a message carries today, and the
/// message names no attachment for it.
#[tokio::test]
async fn an_inline_image_under_the_bound_travels_in_the_message() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let received = receive(&pair);
    send(
        &pair,
        "here is the mockup",
        json!({ "attachments": [{ "blob_id": SMALL_IMAGE, "name": "mockup.png", "inline": true }] }),
    )
    .await
    .expect("the message is sent");

    let (marks, body, image) = taken(received).await;
    assert_eq!(body, "here is the mockup");
    assert_eq!(image, Some(SMALL_DATA.len()));
    assert_eq!(marks.attachments, None);
}

/// An image the entry asks to carry in the message, whose own size is over
/// the most one message to that peer carries, is left out. The message is
/// still sent and arrives with its text, and the entry travels as the typed
/// fact: the name, the media type and the size the sender's store holds,
/// and the bound.
#[tokio::test]
async fn an_inline_image_over_the_bound_is_left_out_and_the_message_arrives_with_the_fact() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let received = receive(&pair);
    send(
        &pair,
        "here is the capture",
        json!({ "attachments": [{ "blob_id": BIG_IMAGE, "name": "capture.png", "inline": true }] }),
    )
    .await
    .expect("the message is sent without the image");

    let (marks, body, image) = taken(received).await;
    assert_eq!(body, "here is the capture");
    assert_eq!(image, None, "the image was left out");
    assert_eq!(
        marks.attachments,
        Some(vec![PeerAttachment::too_large(
            Some("capture.png".to_string()),
            "image/png",
            decoded_len(&data_over_the_bound()),
            u64::try_from(LIMIT).expect("the bound"),
        )])
    );
}

/// The sender is told too. The result of a send that left an attachment out
/// lists it with the four facts the receiver is shown: its name, its media
/// type, its size and the limit. A send that left nothing out lists nothing.
#[tokio::test]
async fn the_sender_is_told_what_was_left_out_of_its_message() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let received = receive(&pair);
    let sent = send(
        &pair,
        "here is the capture",
        json!({ "attachments": [
            { "blob_id": BIG_IMAGE, "name": "capture.png", "inline": true },
            { "blob_id": DOCUMENT, "name": "report.pdf" },
        ] }),
    )
    .await
    .expect("the message is sent without the image");
    taken(received).await;

    assert_eq!(sent["status"], "sent");
    assert_eq!(
        sent["attachments_left_out"],
        json!([{
            "name": "capture.png",
            "media_type": "image/png",
            "size_bytes": decoded_len(&data_over_the_bound()),
            "limit_bytes": LIMIT,
        }])
    );

    let received = receive(&pair);
    let sent = send(
        &pair,
        "the report is attached",
        json!({ "attachments": [{ "blob_id": DOCUMENT }] }),
    )
    .await
    .expect("the message is sent");
    taken(received).await;

    assert_eq!(sent["status"], "sent");
    assert_eq!(sent.get("attachments_left_out"), None);
}

/// A peer of the sender's own process has no frame and no bound: the same
/// image reaches it in the message, whole.
#[tokio::test]
async fn the_same_inline_image_reaches_a_peer_of_the_same_process_in_the_message() {
    let pair = sender_and_receiver_of_one_process(Some(senders_store())).await;

    let received = receive(&pair);
    send(
        &pair,
        "here is the capture",
        json!({ "attachments": [{ "blob_id": BIG_IMAGE, "name": "capture.png", "inline": true }] }),
    )
    .await
    .expect("the message is sent");

    let (marks, _, image) = taken(received).await;
    assert_eq!(image, Some(data_over_the_bound().len()));
    assert_eq!(marks.attachments, None);
}

/// Each inline entry is judged alone. Two images that each fit one message
/// and together do not are a message that is too large: it is refused whole
/// as any such message is, and nothing is cut.
#[tokio::test]
async fn two_inline_images_that_fit_alone_and_not_together_refuse_the_message_whole() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let answer = send(
        &pair,
        "two captures",
        json!({ "attachments": [
            { "blob_id": HALF_IMAGE, "inline": true },
            { "blob_id": HALF_IMAGE, "inline": true },
        ] }),
    )
    .await;

    assert_answered_as_too_large(answer);
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// A message whose text is too large is refused in the released words with
/// a reference beside it too: a reference changes nothing of that answer.
#[tokio::test]
async fn a_too_large_message_with_a_reference_is_refused_as_before() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let answer = send(
        &pair,
        &"a".repeat(LIMIT + 1024),
        json!({ "attachments": [{ "blob_id": DOCUMENT }] }),
    )
    .await;

    assert_answered_as_too_large(answer);
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// A blob the sender's store does not hold, a store that cannot be read and
/// a sender with no blob store refuse the call in the same words, with the
/// entry asking to be inline or not, and nothing is sent.
#[tokio::test]
async fn a_blob_the_senders_store_does_not_hold_or_cannot_read_refuses_the_call_alike() {
    let stores: [(&str, Option<Arc<dyn BlobStore>>); 3] = [
        (
            "the store does not hold the blob",
            Some(Arc::new(TestBlobStore::default())),
        ),
        ("the store cannot be read", Some(Arc::new(UnreadableStore))),
        ("the sender has no blob store", None),
    ];
    let mut refusals = Vec::new();
    for (case, store) in stores {
        for inline in [false, true] {
            let pair = sender_and_receiver_of_one_process(store.clone()).await;
            let refusal = send(
                &pair,
                "the report is attached",
                json!({ "attachments": [{ "blob_id": DOCUMENT, "inline": inline }] }),
            )
            .await
            .expect_err("the call is refused");
            assert_eq!(pair.receiver_queue_depth().await, 0, "{case}");
            refusals.push((case, inline, refusal));
        }
    }

    for (case, inline, refusal) in &refusals {
        assert_eq!(
            refusal, "attachment_not_readable: attachment 0 is not readable here; nothing was sent",
            "{case}, inline {inline}"
        );
    }
}

/// The size and the media type are the store's. An entry that states either
/// is refused as an invalid argument, and nothing is sent.
#[tokio::test]
async fn an_entry_cannot_state_its_size_or_its_media_type() {
    let pair = sender_and_receiver_of_one_process(Some(senders_store())).await;

    for stated in ["size_bytes", "media_type"] {
        let mut entry = json!({ "blob_id": DOCUMENT });
        entry[stated] = json!(1);
        let refusal = send(&pair, "the report", json!({ "attachments": [entry] }))
            .await
            .expect_err("the call is refused");
        assert!(
            refusal.contains(&format!("unknown field `{stated}`")),
            "{refusal}"
        );
    }
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// Only an image is carried in a message. An entry of another media type
/// that asks to be inline is refused as an invalid argument: it does not
/// fall back to a reference.
#[tokio::test]
async fn only_an_image_can_ask_to_be_carried_in_the_message() {
    let pair = sender_and_receiver_of_one_process(Some(senders_store())).await;

    let refusal = send(
        &pair,
        "the report",
        json!({ "attachments": [{ "blob_id": DOCUMENT, "inline": true }] }),
    )
    .await
    .expect_err("the call is refused");

    assert_eq!(
        refusal,
        "invalid attachments: attachment 0 cannot be carried in the message: only an image is; nothing was sent"
    );
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// A message names at most sixteen attachments. A call that names more is
/// refused before the store is read, and nothing is sent.
#[tokio::test]
async fn a_call_that_names_more_attachments_than_a_message_may_is_refused() {
    let pair = sender_and_receiver_of_one_process(Some(senders_store())).await;
    let attachments: Vec<Value> = (0..17).map(|_| json!({ "blob_id": DOCUMENT })).collect();

    let refusal = send(&pair, "the reports", json!({ "attachments": attachments }))
        .await
        .expect_err("the call is refused");

    assert_eq!(
        refusal,
        "invalid attachments: a message names at most 16 attachments; this one names 17; nothing was sent"
    );
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// Attachments travel with a queued message. Both tools refuse them with a
/// steered message in words that say what to do and that name no peer, and
/// nothing is sent.
#[tokio::test]
async fn attachments_with_a_steered_message_are_refused_by_both_tools() {
    let pair = sender_and_receiver_of_one_process(Some(senders_store())).await;
    let attachments = json!([{ "blob_id": DOCUMENT }]);

    let from_send = send(
        &pair,
        "urgent",
        json!({ "attachments": attachments, "handling_mode": "steer" }),
    )
    .await
    .expect_err("send_message refuses the call");
    let from_reply = reply(
        &pair,
        json!({ "body": "urgent", "handling_mode": "steer", "attachments": attachments }),
    )
    .await
    .expect_err("reply_to_peer refuses the call");

    for refusal in [&from_send, &from_reply] {
        assert_eq!(
            refusal,
            "invalid attachments: attachments travel with a queued message; send it with handling_mode \"queue\"; nothing was sent"
        );
        assert!(!refusal.contains(&pair.receiver_peer_id()), "{refusal}");
        assert!(!refusal.contains(&pair.receiver_name), "{refusal}");
    }
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// A reply is a peer message too: it carries its attachments.
#[tokio::test]
async fn a_reply_carries_its_attachments() {
    let pair = sender_and_listening_receiver(Some(senders_store())).await;

    let received = receive(&pair);
    reply(
        &pair,
        json!({
            "body": "the report you asked for",
            "handling_mode": "queue",
            "attachments": [{ "blob_id": DOCUMENT, "name": "report.pdf" }],
        }),
    )
    .await
    .expect("the reply is sent");

    let (marks, body, _) = taken(received).await;
    assert_eq!(body, "the report you asked for");
    assert_eq!(
        marks.attachments,
        Some(vec![PeerAttachment::blob(
            Some("report.pdf".to_string()),
            "application/pdf",
            decoded_len(DOCUMENT_DATA),
            BlobId::from(DOCUMENT.to_string()),
        )])
    );
}

/// The reply tool refuses every other argument it does not know, with
/// attachments beside it or not, in the released reader's own words.
#[tokio::test]
async fn a_reply_with_another_unknown_argument_is_refused_as_before() {
    let pair = sender_and_receiver_of_one_process(Some(senders_store())).await;

    for args in [
        json!({ "body": "hello", "handling_mode": "queue", "surprise": 1 }),
        json!({
            "body": "hello",
            "handling_mode": "queue",
            "surprise": 1,
            "attachments": [{ "blob_id": DOCUMENT }],
        }),
    ] {
        let refusal = reply(&pair, args).await.expect_err("the call is refused");
        assert!(
            refusal.starts_with("Invalid arguments: unknown field `surprise`"),
            "{refusal}"
        );
    }
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// The operation target of each tool is read from a call with attachments
/// as from one without, and the reply tool's target still refuses another
/// unknown argument.
#[tokio::test]
async fn the_operation_target_reads_a_call_with_attachments() {
    let pair = sender_and_receiver_of_one_process(Some(senders_store())).await;
    let peer = crate::router::peer_id_from_pubkey(&pair.receiver.public_key());
    let to_the_receiver = || ToolOperationTarget::PeerSend {
        peer,
        kind: PeerSendKind::Message,
    };
    let attachments = json!([{ "blob_id": DOCUMENT }]);

    assert_eq!(
        comms_tool_operation_target(
            "send_message",
            &json!({
                "peer_id": pair.receiver_peer_id(),
                "body": "hello",
                "handling_mode": "queue",
                "attachments": attachments,
            }),
            &ToolDispatchContext::default(),
        ),
        Ok(to_the_receiver())
    );
    assert_eq!(
        comms_tool_operation_target(
            "reply_to_peer",
            &json!({ "body": "hello", "handling_mode": "queue", "attachments": attachments }),
            &reply_context(&pair),
        ),
        Ok(to_the_receiver())
    );
    let refusal = comms_tool_operation_target(
        "reply_to_peer",
        &json!({
            "body": "hello",
            "handling_mode": "queue",
            "attachments": attachments,
            "surprise": 1,
        }),
        &reply_context(&pair),
    )
    .expect_err("another unknown argument has no target");
    assert!(refusal.contains("unknown field `surprise`"), "{refusal}");
}

/// The released input of `send_message` reads a call with attachments as it
/// reads the same call without them: it passes over the argument.
#[test]
fn the_released_send_message_input_reads_a_call_with_attachments_and_one_without_alike() {
    let peer_id = meerkat_core::comms::PeerId::new();
    let without = json!({ "peer_id": peer_id, "body": "hello", "handling_mode": "queue" });
    let mut with = without.clone();
    with["attachments"] = json!([{ "blob_id": DOCUMENT, "inline": true }]);

    let read = |args: &Value| {
        let input: SendMessageInput =
            serde_json::from_value(args.clone()).expect("the released input reads the call");
        (
            input.peer_id,
            input.display_name,
            input.body,
            input.handling_mode,
            input.blocks.is_none(),
        )
    };

    assert_eq!(read(&with), read(&without));
    assert_eq!(read(&without).0, peer_id);
}

/// The schema the model is given for `tool`.
fn schema_of(tool: &str) -> Value {
    tools_list()
        .iter()
        .find(|entry| entry["name"] == tool)
        .map(|entry| entry["inputSchema"].clone())
        .expect("the tool is listed")
}

/// The names under `key` of `schema`, in order of name: its arguments
/// (`properties`, a map) or the arguments it requires (`required`, a list).
fn names(schema: &Value, key: &str) -> Vec<String> {
    let mut names: Vec<String> = match &schema[key] {
        Value::Object(map) => map.keys().cloned().collect(),
        Value::Array(list) => list
            .iter()
            .filter_map(|name| name.as_str().map(str::to_string))
            .collect(),
        _ => Vec::new(),
    };
    names.sort();
    names
}

/// Each of the two tools gains the one argument: the released arguments and
/// the ones a call must give are as they were, the argument reads the same
/// on both tools and names no definition outside itself, and the reply tool
/// still takes no argument it does not name.
#[test]
fn the_two_tools_gain_the_attachments_argument() {
    let send = schema_of("send_message");
    let send_names = names(&send, "properties");
    for released in [
        "attachments",
        "blocks",
        "body",
        "display_name",
        "handling_mode",
        "peer_id",
    ] {
        assert!(
            send_names.iter().any(|name| name == released),
            "{released} of {send_names:?}"
        );
    }
    assert_eq!(
        names(&send, "required"),
        ["body", "handling_mode", "peer_id"]
    );

    let reply = schema_of("reply_to_peer");
    assert_eq!(
        names(&reply, "properties"),
        ["attachments", "blocks", "body", "handling_mode", "reply_to"]
    );
    assert_eq!(names(&reply, "required"), ["body", "handling_mode"]);
    assert_eq!(reply["additionalProperties"], json!(false));

    let argument = &send["properties"]["attachments"];
    assert_eq!(&reply["properties"]["attachments"], argument);
    assert!(
        !argument.to_string().contains("$ref"),
        "the argument names no other definition: {argument}"
    );
    let entry = &argument["items"];
    assert_eq!(names(entry, "properties"), ["blob_id", "inline", "name"]);
    assert_eq!(names(entry, "required"), ["blob_id"]);
    assert_eq!(entry["additionalProperties"], json!(false));
}
