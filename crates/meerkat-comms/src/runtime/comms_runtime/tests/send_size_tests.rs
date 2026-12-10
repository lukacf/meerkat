//! What a send answers when the message is larger than the stream
//! transport carries, through the agent's own `send_message` tool.
//!
//! The stream transport (TCP, unix sockets) carries one frame of at most
//! [`crate::transport::MAX_PAYLOAD_SIZE`] bytes. The in-process lane hands the
//! message over without a frame and has no such limit.

use super::*;
use crate::mcp::tools::{RuntimeCommsCommandHandle, ToolContext, handle_tools_call};
use serde_json::json;

/// The stream transport's frame limit, in bytes.
pub(super) const LIMIT: usize = crate::transport::MAX_PAYLOAD_SIZE as usize;

/// A blob id the rows store their image under.
const IMAGE_BLOB_ID: &str = "sha256:send-size-image";

/// Base64 text of `LIMIT` plus one kibibyte: an image that alone is larger
/// than one frame. Its length is a multiple of four.
fn image_over_the_limit() -> String {
    "A".repeat(LIMIT + 1024)
}

/// A blob store that holds `data` as a PNG under [`IMAGE_BLOB_ID`].
fn blob_store_holding(data: String) -> Arc<dyn BlobStore> {
    let store = TestBlobStore::default();
    let blob_id = BlobId::from(IMAGE_BLOB_ID.to_string());
    store.blobs.lock().insert(
        blob_id.clone(),
        BlobPayload {
            blob_id,
            media_type: "image/png".to_string(),
            data,
        },
    );
    Arc::new(store)
}

/// A sender, the tool context an agent of it calls `send_message` with, and
/// a receiver the two trust each other with.
pub(super) struct Pair {
    pub(super) context: ToolContext,
    sender: Arc<CommsRuntime>,
    pub(super) receiver: Arc<CommsRuntime>,
    pub(super) receiver_name: String,
    pub(super) finalizer: Arc<meerkat_runtime::TestPeerIngressRuntimeFinalizer>,
}

impl Pair {
    /// `sender` and `receiver` trusting each other, the sender reaching the
    /// receiver at `receiver_address`. The receiver's runtime is a machine
    /// with `receiver_host_store` as its own blob store, or one with none.
    async fn trusting(
        sender: CommsRuntime,
        receiver: CommsRuntime,
        receiver_address: &str,
        receiver_host_store: Option<Arc<dyn BlobStore>>,
    ) -> Self {
        let sender_name = sender.participant_name().to_string();
        let receiver_name = receiver.participant_name().to_string();
        let finalizer = match receiver_host_store {
            Some(blob_store) => {
                install_test_peer_ingress_runtime_with_blob_store(&receiver, blob_store)
            }
            None => install_test_peer_ingress_runtime(&receiver),
        };
        add_trusted_peer_with_generated_authority(
            &sender,
            trusted_descriptor(&receiver_name, receiver.public_key(), receiver_address),
        )
        .await;
        add_trusted_peer_with_generated_authority(
            &receiver,
            trusted_descriptor(
                &sender_name,
                sender.public_key(),
                &format!("inproc://{sender_name}"),
            ),
        )
        .await;
        let sender = Arc::new(sender);
        Self {
            context: ToolContext {
                router: sender.router_arc(),
                trusted_peers: sender.trusted_peers_shared(),
                runtime: Some(RuntimeCommsCommandHandle::new(sender.clone())),
            },
            sender,
            receiver: Arc::new(receiver),
            receiver_name,
            finalizer,
        }
    }

    pub(super) fn receiver_peer_id(&self) -> String {
        crate::router::peer_id_from_pubkey(&self.receiver.public_key()).to_string()
    }

    /// How many entries the receiver's ingress queue holds.
    pub(super) async fn receiver_queue_depth(&self) -> usize {
        CoreCommsRuntime::peer_ingress_queue_snapshot(self.receiver.as_ref())
            .await
            .expect("the receiver's queue snapshot")
            .total_count
    }

    /// The receiver's runtime taking the next message of its queue, as a
    /// running member's runtime does. A send over the stream transport is
    /// acknowledged only once the receiver has taken the message.
    fn receive(&self) -> tokio::task::JoinHandle<meerkat_core::interaction::PeerInputCandidate> {
        spawn_runtime_finalization(Arc::clone(&self.receiver), Arc::clone(&self.finalizer))
    }

    /// The agent's `send_message` call with `body` and, when `with_image`,
    /// the stored image as a blob-backed `image_ref`.
    async fn send_message(
        &self,
        body: &str,
        with_image: bool,
    ) -> Result<serde_json::Value, String> {
        let mut args = json!({
            "peer_id": self.receiver_peer_id(),
            "display_name": self.receiver_name,
            "body": body,
            "handling_mode": "queue",
        });
        if with_image {
            args["blocks"] = json!([{
                "type": "image_ref",
                "source": "blob",
                "blob_id": IMAGE_BLOB_ID,
                "media_type": "image/png",
            }]);
        }
        handle_tools_call(&self.context, "send_message", &args).await
    }

    /// The agent's `send_message` call with `body` to the peer id `peer_id`,
    /// whoever that names.
    async fn send_message_to(
        &self,
        peer_id: &str,
        body: &str,
    ) -> Result<serde_json::Value, String> {
        let args = json!({
            "peer_id": peer_id,
            "body": body,
            "handling_mode": "queue",
        });
        handle_tools_call(&self.context, "send_message", &args).await
    }
}

/// The message `received` took: its body, and the length of its first inline
/// image if it has one.
async fn taken(
    received: tokio::task::JoinHandle<meerkat_core::interaction::PeerInputCandidate>,
) -> (String, Option<usize>) {
    let interaction = timeout(Duration::from_secs(30), received)
        .await
        .expect("the receiver takes the message")
        .expect("the receiver's runtime ends its take")
        .interaction;
    let meerkat_core::InteractionContent::Message { body, blocks, .. } = interaction.content else {
        panic!("the receiver takes a message, not another kind of interaction");
    };
    let image = blocks.iter().flatten().find_map(|block| match block {
        ContentBlock::Image {
            data: ImageData::Inline { data },
            ..
        } => Some(data.len()),
        _ => None,
    });
    (body, image)
}

fn runtimes(blob_store: Option<Arc<dyn BlobStore>>) -> (CommsRuntime, CommsRuntime) {
    let suffix = Uuid::new_v4().simple().to_string();
    let mut sender =
        CommsRuntime::inproc_only(&format!("send-size-sender-{suffix}")).expect("sender runtime");
    if let Some(blob_store) = blob_store {
        sender.set_blob_store(blob_store);
    }
    let receiver = CommsRuntime::inproc_only(&format!("send-size-receiver-{suffix}"))
        .expect("receiver runtime");
    (sender, receiver)
}

/// A sender whose peer listens on a loopback TCP socket of its own: the
/// message crosses the stream transport, and the peer is there to take it.
pub(super) async fn sender_and_listening_receiver(blob_store: Option<Arc<dyn BlobStore>>) -> Pair {
    sender_and_listening_receiver_on_a_host(blob_store, None).await
}

/// [`sender_and_listening_receiver`] whose receiving runtime is a machine
/// with `receiver_host_store` as its own blob store, or one with none.
pub(super) async fn sender_and_listening_receiver_on_a_host(
    blob_store: Option<Arc<dyn BlobStore>>,
    receiver_host_store: Option<Arc<dyn BlobStore>>,
) -> Pair {
    let (sender, receiver) = runtimes(blob_store);
    listening(sender, receiver, receiver_host_store).await
}

/// [`sender_and_listening_receiver`] whose receiver's listener does not
/// authenticate its peers, so it reads no delivery mark of a message.
pub(super) async fn sender_and_listening_receiver_that_does_not_authenticate(
    blob_store: Option<Arc<dyn BlobStore>>,
) -> Pair {
    let (sender, mut receiver) = runtimes(blob_store);
    receiver.require_peer_auth = false;
    listening(sender, receiver, None).await
}

/// `sender` and `receiver` as a pair, the receiver listening on a loopback
/// TCP socket of its own.
async fn listening(
    sender: CommsRuntime,
    mut receiver: CommsRuntime,
    receiver_host_store: Option<Arc<dyn BlobStore>>,
) -> Pair {
    receiver
        .set_listen_tcp_for_unstarted_runtime(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        .expect("configure the receiver's TCP listener");
    receiver
        .start_listeners()
        .await
        .expect("start the receiver's TCP listener");
    let listener = receiver
        .bound_tcp_listener_address()
        .expect("the receiver's TCP listener is bound");
    Pair::trusting(
        sender,
        receiver,
        &format!("tcp://{listener}"),
        receiver_host_store,
    )
    .await
}

/// A sender whose peer is in its own process.
pub(super) async fn sender_and_receiver_of_one_process(
    blob_store: Option<Arc<dyn BlobStore>>,
) -> Pair {
    let (sender, receiver) = runtimes(blob_store);
    let address = format!("inproc://{}", receiver.participant_name());
    Pair::trusting(sender, receiver, &address, None).await
}

/// The refusal a send over the limit answers: its own code, the limit, and
/// that nothing was sent. Never the answer of an uncertain delivery or of an
/// unreachable peer, which tell the sender something else happened.
pub(super) fn assert_answered_as_too_large(answer: Result<serde_json::Value, String>) -> String {
    let refusal = answer.expect_err("a message over the limit is refused");
    assert!(
        refusal.starts_with("message_too_large:"),
        "the refusal has its own code: {refusal}"
    );
    assert!(
        refusal.contains(&LIMIT.to_string()),
        "the refusal names the limit: {refusal}"
    );
    assert!(
        refusal.contains("nothing was sent"),
        "the refusal says nothing was sent: {refusal}"
    );
    assert!(
        !refusal.contains("ambiguous"),
        "the delivery is not uncertain: {refusal}"
    );
    assert!(
        !refusal.contains("peer_unreachable"),
        "the peer is not unreachable: {refusal}"
    );
    refusal
}

/// A message whose text alone is larger than one frame is refused as too
/// large, and the listening peer's queue holds nothing.
#[tokio::test]
async fn a_message_over_the_stream_limit_is_answered_as_too_large_and_nothing_is_sent() {
    let pair = sender_and_listening_receiver(None).await;

    let answer = pair.send_message(&"a".repeat(LIMIT + 1024), false).await;

    assert_answered_as_too_large(answer);
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// A short message with an image larger than one frame is refused as too
/// large, the refusal names the image's media type, and the listening peer's
/// queue holds nothing.
#[tokio::test]
async fn an_image_over_the_stream_limit_is_answered_as_too_large_and_nothing_is_sent() {
    let pair =
        sender_and_listening_receiver(Some(blob_store_holding(image_over_the_limit()))).await;

    let answer = pair.send_message("the image is attached", true).await;

    let refusal = assert_answered_as_too_large(answer);
    assert!(
        refusal.contains("image/png"),
        "the refusal names what made the message too large: {refusal}"
    );
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// The runtime's own answer to the same send is typed: the limit, the
/// message's size on the wire and the size of its largest attachment.
#[tokio::test]
async fn the_runtime_answers_an_image_over_the_stream_limit_with_the_limit_and_the_sizes() {
    let image = image_over_the_limit();
    let pair = sender_and_listening_receiver(Some(blob_store_holding(image.clone()))).await;

    let answer = CoreCommsRuntime::send(
        pair.sender.as_ref(),
        CommsCommand::PeerMessage {
            objective_id: None,
            content_taint: None,
            blocks: Some(vec![ContentBlock::Image {
                media_type: "image/png".to_string(),
                data: ImageData::Blob {
                    blob_id: BlobId::from(IMAGE_BLOB_ID.to_string()),
                },
            }]),
            to: peer_route(&pair.receiver_name, pair.receiver.public_key()),
            body: "the image is attached".to_string(),
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            in_reply_to: None,
        },
    )
    .await;

    match answer {
        Err(SendError::MessageTooLarge {
            limit_bytes,
            actual_bytes,
            largest_attachment,
        }) => {
            assert_eq!(limit_bytes, u64::from(crate::transport::MAX_PAYLOAD_SIZE));
            assert!(actual_bytes > limit_bytes, "{actual_bytes}");
            assert_eq!(
                largest_attachment,
                Some(meerkat_core::comms::InlineAttachmentSize::new(
                    "image/png",
                    u64::try_from(image.len()).expect("the image's length"),
                ))
            );
        }
        other => panic!(
            "the send is refused as too large: {:?}",
            other.map(|_| "sent")
        ),
    }
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// A message under the limit reaches the listening peer whole: the pair's
/// socket carries a send, so a refusal in the rows above comes from the size
/// alone.
#[tokio::test]
async fn a_message_under_the_stream_limit_reaches_the_listening_peer() {
    let pair = sender_and_listening_receiver(None).await;
    let body = "a".repeat(LIMIT / 2);

    let received = pair.receive();
    pair.send_message(&body, false)
        .await
        .expect("a message under the limit is sent");

    let (taken_body, _) = taken(received).await;
    assert_eq!(taken_body.len(), body.len(), "the message arrives whole");
}

/// The in-process lane has no frame: the same image reaches a peer of the
/// sender's own process whole.
#[tokio::test]
async fn an_image_over_the_stream_limit_reaches_a_peer_of_the_same_process() {
    let image = image_over_the_limit();
    let pair = sender_and_receiver_of_one_process(Some(blob_store_holding(image.clone()))).await;

    let received = pair.receive();
    pair.send_message("the image is attached", true)
        .await
        .expect("the in-process lane carries the image");

    let (_, taken_image) = taken(received).await;
    assert_eq!(taken_image, Some(image.len()), "the image arrives whole");
}

/// A request with an image larger than one frame is refused as too large,
/// as a message is, and the listening peer's queue holds nothing.
#[tokio::test]
async fn a_request_over_the_stream_limit_is_answered_as_too_large_and_nothing_is_sent() {
    let pair =
        sender_and_listening_receiver(Some(blob_store_holding(image_over_the_limit()))).await;
    let machine = meerkat_runtime::MeerkatMachine::ephemeral();
    let bindings = machine
        .prepare_bindings(SessionId::new())
        .await
        .expect("the requester's machine prepares its bindings");
    pair.sender
        .install_peer_request_response_authority(PeerRequestResponseAuthority::new(
            Arc::clone(bindings.peer_interaction()),
            Arc::clone(bindings.interaction_stream()),
        ));

    let answer = handle_tools_call(
        &pair.context,
        "send_request",
        &json!({
            "peer_id": pair.receiver_peer_id(),
            "display_name": pair.receiver_name,
            "intent": "checksum_token",
            "params": {"subject": "image_receipt_check"},
            "blocks": [{
                "type": "image_ref",
                "source": "blob",
                "blob_id": IMAGE_BLOB_ID,
                "media_type": "image/png",
            }],
            "handling_mode": "queue",
        }),
    )
    .await;

    let refusal = assert_answered_as_too_large(answer);
    assert!(
        refusal.contains("image/png"),
        "the refusal names what made the request too large: {refusal}"
    );
    assert_eq!(pair.receiver_queue_depth().await, 0);
}

/// A peer the sender does not trust answers the same for every size. The
/// size is judged only after the sender's own trust store has named the
/// peer and its transport, so a message over the limit tells a sender
/// nothing about a peer it may not reach: not that it exists, and not how it
/// is reached. The peer here is real and listens on a socket of its own; the
/// sender holds no trust entry for it.
#[tokio::test]
async fn a_message_over_the_stream_limit_to_a_peer_the_sender_does_not_trust_answers_as_a_small_one()
 {
    let pair = sender_and_listening_receiver(None).await;
    let (_, mut stranger) = runtimes(None);
    stranger
        .set_listen_tcp_for_unstarted_runtime(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        .expect("configure the stranger's TCP listener");
    stranger
        .start_listeners()
        .await
        .expect("start the stranger's TCP listener");
    let stranger_peer_id = crate::router::peer_id_from_pubkey(&stranger.public_key()).to_string();

    let small = pair
        .send_message_to(&stranger_peer_id, "hello")
        .await
        .expect_err("a peer the sender does not trust is refused");
    let large = pair
        .send_message_to(&stranger_peer_id, &"a".repeat(LIMIT + 1024))
        .await
        .expect_err("a peer the sender does not trust is refused");

    assert!(
        small.starts_with("peer_not_found_or_not_trusted:"),
        "the refusal of a peer that is not trusted: {small}"
    );
    assert_eq!(large, small, "the answer does not depend on the size");
}
