//! The order in which a listener that authenticates its peers treats a
//! received frame: the signature and the sender's trust come first, and the
//! envelope's `kind` is decoded into its typed form only for a frame that
//! passed both. A request with the supervisor bridge intent is the one frame
//! an untrusted key may send, so it is decoded once its signature holds. A
//! listener that does not authenticate decodes every frame, as before.
//!
//! The same order holds for a frame of a send status read and on a host's
//! listener, where an envelope kept for its sender's trust row stays
//! undecoded until that row is in. Which refusal an untrusted key's envelope
//! gets stays the inbox's own judgement: a full inbox refuses it as full.

use super::*;
use crate::transport::codec::typed_decode_probe;
use crate::transport::send_status_frame::{SendStatusBody, SendStatusFrame};

/// Bound on one connection: it only turns a hang into a failure.
#[cfg(feature = "workspace-tests")]
const DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(feature = "workspace-tests")]
fn message(body: &str) -> MessageKind {
    MessageKind::Message {
        objective_id: None,
        content_taint: None,
        blocks: None,
        body: body.to_string(),
        handling_mode: None,
        in_reply_to: None,
    }
}

/// A connection on which `bytes` arrive, handled until the listener is done
/// with it or `DEADLINE` passes.
#[cfg(feature = "workspace-tests")]
async fn handled(
    bytes: Vec<u8>,
    require_peer_auth: bool,
    receiver: &Keypair,
    inbox_sender: &InboxSender,
) -> Option<Result<(), IoTaskError>> {
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    client
        .write_all(&bytes)
        .await
        .expect("the frame is written");
    tokio::time::timeout(
        DEADLINE,
        handle_connection(server, require_peer_auth, receiver, inbox_sender),
    )
    .await
    .ok()
}

/// Whether the frame in `bytes` was handed to the typed decode while the
/// listener handled its connection. The row stops watching as soon as it
/// was: a frame that is admitted keeps its connection until it is consumed.
#[cfg(feature = "workspace-tests")]
async fn decoded_while_handled(
    bytes: Vec<u8>,
    require_peer_auth: bool,
    receiver: &Keypair,
    inbox_sender: &InboxSender,
) -> bool {
    let payload = bytes[4..].to_vec();
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    client
        .write_all(&bytes)
        .await
        .expect("the frame is written");
    let watching = async {
        while !typed_decode_probe::attempted(&payload) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        _ = handle_connection(server, require_peer_auth, receiver, inbox_sender) => {}
        () = watching => {}
        () = tokio::time::sleep(DEADLINE) => {}
    }
    typed_decode_probe::attempted(&payload)
}

#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_frame_with_a_bad_signature_is_refused_before_its_kind_is_decoded() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&sender.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

    // A well-formed envelope that names a trusted key and is not signed by it.
    let envelope = Envelope {
        id: Uuid::new_v4(),
        from: sender.public_key(),
        to: receiver.public_key(),
        kind: message("hello"),
        sig: Signature::new([0u8; 64]),
    };
    let bytes = envelope_to_bytes(&envelope).await;
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::InvalidSignature { envelope_id })) if envelope_id == envelope.id
        ),
        "the frame is refused for its signature: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "a frame that fails its signature is not decoded into its typed form"
    );

    // The same with a kind the typed decode would refuse: the refusal is the
    // signature's, because the kind was never decoded.
    let id = Uuid::new_v4();
    let payload = typed_decode_probe::unknown_kind_payload(
        id,
        &sender.public_key(),
        &receiver.public_key(),
        &Signature::new([0u8; 64]),
    );
    let result = handled(
        typed_decode_probe::framed(&payload),
        true,
        &receiver,
        &inbox_sender,
    )
    .await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::InvalidSignature { envelope_id })) if envelope_id == id
        ),
        "an undecodable kind behind a bad signature is refused for the signature: {result:?}"
    );
    assert!(!typed_decode_probe::attempted(&payload));
}

#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_frame_signed_by_an_untrusted_key_is_refused_before_its_kind_is_decoded() {
    let known = make_keypair();
    let stranger = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&known.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

    let envelope = make_signed_envelope(&stranger, receiver.public_key(), message("hello"));
    let bytes = envelope_to_bytes(&envelope).await;
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::IngressDropped(
                DropReason::UntrustedSender
            )))
        ),
        "a correctly signed frame from an untrusted key is refused as untrusted: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "a frame from an untrusted key is not decoded into its typed form"
    );
}

#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_bridge_request_from_an_untrusted_key_is_decoded_once_its_signature_holds() {
    let known = make_keypair();
    let stranger = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&known.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

    let bridge_request = |intent: &str| MessageKind::Request {
        intent: intent.to_string(),
        params: serde_json::json!({}),
        blocks: None,
        reply_endpoint: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
    };

    // Correctly signed: the frame reaches the typed decode, and what becomes
    // of the request is the ingress classification's to say.
    let envelope = make_signed_envelope(
        &stranger,
        receiver.public_key(),
        bridge_request(meerkat_core::SUPERVISOR_BRIDGE_INTENT),
    );
    let bytes = envelope_to_bytes(&envelope).await;
    assert!(
        decoded_while_handled(bytes, true, &receiver, &inbox_sender).await,
        "a signed bridge request from an untrusted key is decoded"
    );

    // Any other intent from that key is refused before the decode.
    let envelope = make_signed_envelope(
        &stranger,
        receiver.public_key(),
        bridge_request("another.intent"),
    );
    let bytes = envelope_to_bytes(&envelope).await;
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::IngressDropped(
                DropReason::UntrustedSender
            )))
        ),
        "{result:?}"
    );
    assert!(!typed_decode_probe::attempted(&bytes[4..]));
}

#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn without_peer_authentication_a_frame_is_decoded_as_before() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&sender.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, false);

    // Not signed by the key it names: a listener that does not authenticate
    // its peers does not ask, and decodes the frame.
    let envelope = Envelope {
        id: Uuid::new_v4(),
        from: sender.public_key(),
        to: receiver.public_key(),
        kind: message("hello"),
        sig: Signature::new([0u8; 64]),
    };
    let bytes = envelope_to_bytes(&envelope).await;
    assert!(
        decoded_while_handled(bytes, false, &receiver, &inbox_sender).await,
        "a listener that does not authenticate decodes the frame"
    );
}

/// The receive judgement of an envelope from a key its identity does not
/// trust stays the inbox's own: with the one place of the inbox taken, the
/// refusal is the full inbox's, and it is made before the envelope is
/// decoded.
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn an_untrusted_senders_envelope_for_a_full_inbox_is_refused_as_full_before_it_is_decoded() {
    let known = make_keypair();
    let stranger = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&known.public_key());
    let (inbox, inbox_sender) = Inbox::new_classified_with_capacity_for_test(
        test_support::classification_context_shared(trusted.clone(), true),
        1,
    );

    // The inbox's one place is taken by a trusted sender's envelope that
    // nothing has consumed yet.
    let first = make_signed_envelope(&known, receiver.public_key(), message("first"));
    let first_bytes = envelope_to_bytes(&first).await;
    let (mut first_client, first_server) = tokio::io::duplex(64 * 1024);
    first_client
        .write_all(&first_bytes)
        .await
        .expect("the first frame is written");
    let first_connection = {
        let (receiver, inbox_sender) = (receiver.clone(), inbox_sender.clone());
        tokio::spawn(async move {
            handle_connection(first_server, true, &receiver, &inbox_sender).await
        })
    };
    tokio::time::timeout(DEADLINE, async {
        while inbox.test_classified_entries_snapshot().len() != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the trusted sender's envelope is queued");

    let envelope = make_signed_envelope(&stranger, receiver.public_key(), message("second"));
    let bytes = envelope_to_bytes(&envelope).await;
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(
        matches!(result, Some(Err(IoTaskError::InboxFull))),
        "the refusal is the full inbox's: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "an envelope refused for a full inbox, from an untrusted key, is not decoded"
    );
    first_connection.abort();
}

#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_kind_this_build_does_not_read_is_refused_without_a_decode_attempt() {
    let sender = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&sender.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

    // Correctly signed by a trusted key, over a kind no build knows.
    let id = Uuid::new_v4();
    let signable =
        typed_decode_probe::unknown_kind_signable(id, &sender.public_key(), &receiver.public_key());
    let payload = typed_decode_probe::unknown_kind_payload(
        id,
        &sender.public_key(),
        &receiver.public_key(),
        &sender.sign(&signable),
    );
    let result = handled(
        typed_decode_probe::framed(&payload),
        true,
        &receiver,
        &inbox_sender,
    )
    .await;
    assert!(
        matches!(
            &result,
            Some(Err(IoTaskError::Io(error))) if error.kind() == std::io::ErrorKind::InvalidData
        ),
        "the frame is refused as one this listener cannot decode: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&payload),
        "a kind this build does not read is refused from the frame's header"
    );
}

/// Before a frame is decoded, the listener reads the type of its kind, and a
/// request's intent, as plain text under the text keys of a map that is the
/// frame itself. No encoder of this build writes them another way. A frame
/// that does is refused without a decode attempt: the type as a byte string,
/// as the variant's position or as a tagged text; a request's intent as a
/// byte string or a tagged text, from a key the identity does not trust; the
/// frame's map inside a tag.
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_frame_that_names_its_kind_other_than_in_plain_text_is_refused_without_a_decode_attempt()
{
    use crate::transport::codec::test_frames::{frame_bytes, signed_map, text};
    use ciborium::value::Value;

    /// A tag no part of the protocol uses.
    const TAG: u64 = 4242;
    let known = make_keypair();
    let stranger = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&known.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
    let tagged = |value: Value| Value::Tag(TAG, Box::new(value));
    let refused_as_undecodable = |result: &Option<Result<(), IoTaskError>>| {
        matches!(
            result,
            Some(Err(IoTaskError::Io(error))) if error.kind() == std::io::ErrorKind::InvalidData
        )
    };

    // The type of the kind, in a frame a trusted key signed as it is sent.
    for (case, kind_type) in [
        ("a byte string", Value::Bytes(b"message".to_vec())),
        ("the variant's position", Value::Integer(0.into())),
        ("a tagged text", tagged(text("message"))),
    ] {
        let kind = Value::Map(vec![
            (text("type"), kind_type),
            (text("body"), text("hello")),
        ]);
        let (_, entries) = signed_map(&known, &receiver.public_key(), kind.clone(), kind);
        let bytes = frame_bytes(entries);
        let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
        assert!(
            refused_as_undecodable(&result),
            "a type written as {case}: the frame is refused as one this listener cannot decode: {result:?}"
        );
        assert!(
            !typed_decode_probe::attempted(&bytes[4..]),
            "a type written as {case}: the frame is refused from its header"
        );
    }

    // A request's intent, in a frame signed by a key the identity does not
    // trust: it is not the one request such a key gets decoded.
    for (case, intent) in [
        ("a byte string", Value::Bytes(b"supervisor.bridge".to_vec())),
        ("a tagged text", tagged(text("supervisor.bridge"))),
    ] {
        let kind = Value::Map(vec![
            (text("type"), text("request")),
            (text("intent"), intent),
            (text("params"), Value::Map(Vec::new())),
        ]);
        let (_, entries) = signed_map(&stranger, &receiver.public_key(), kind.clone(), kind);
        let bytes = frame_bytes(entries);
        let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
        assert!(
            matches!(
                result,
                Some(Err(IoTaskError::IngressDropped(
                    DropReason::UntrustedSender
                )))
            ),
            "an intent written as {case}: the request is refused as untrusted: {result:?}"
        );
        assert!(
            !typed_decode_probe::attempted(&bytes[4..]),
            "an intent written as {case}: the request is not decoded into its typed form"
        );
    }

    // The frame's map inside a tag, signed by a trusted key over its members.
    let kind = Value::Map(vec![
        (text("type"), text("message")),
        (text("body"), text("hello")),
    ]);
    let (_, entries) = signed_map(&known, &receiver.public_key(), kind.clone(), kind);
    let mut payload = Vec::new();
    ciborium::into_writer(&tagged(Value::Map(entries)), &mut payload).expect("the frame encodes");
    let result = handled(
        typed_decode_probe::framed(&payload),
        true,
        &receiver,
        &inbox_sender,
    )
    .await;
    assert!(
        refused_as_undecodable(&result),
        "a frame inside a tag is refused as one this listener cannot decode: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&payload),
        "a frame inside a tag is refused from its header"
    );
}

/// The bytes of the frame `frame` travels as.
#[cfg(feature = "workspace-tests")]
fn status_frame_bytes(frame: &SendStatusFrame) -> Vec<u8> {
    let mut payload = Vec::new();
    ciborium::into_writer(frame, &mut payload).expect("the status frame encodes");
    typed_decode_probe::framed(&payload)
}

#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_status_question_is_checked_before_it_is_decoded() {
    let known = make_keypair();
    let stranger = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&known.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
    let asks = || SendStatusBody::Query {
        envelope_id: Uuid::new_v4(),
    };

    // Names a trusted key and is not signed by it.
    let question = SendStatusFrame::unsigned(known.public_key(), receiver.public_key(), asks());
    let bytes = status_frame_bytes(&question);
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::InvalidSignature { envelope_id })) if envelope_id == question.id
        ),
        "the question is refused for its signature: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "a question that fails its signature is not decoded into its typed form"
    );

    // Correctly signed by a key the identity does not trust.
    let question = SendStatusFrame::signed(&stranger, receiver.public_key(), asks());
    let bytes = status_frame_bytes(&question);
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::IngressDropped(
                DropReason::UntrustedSender
            )))
        ),
        "a question from an untrusted key is refused as untrusted: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "a question from an untrusted key is not decoded into its typed form"
    );

    // Correctly signed by a trusted key: decoded and answered.
    let question = SendStatusFrame::signed(&known, receiver.public_key(), asks());
    let bytes = status_frame_bytes(&question);
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(matches!(result, Some(Ok(()))), "{result:?}");
    assert!(typed_decode_probe::attempted(&bytes[4..]));
}

/// A status frame from a key the identity does not answer is refused as
/// untrusted whatever its body holds: an answer where a question belongs,
/// or a body no build reads, is not looked at, because the frame is not
/// decoded.
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_status_frame_from_an_untrusted_key_is_refused_as_untrusted_whatever_its_body_holds() {
    let known = make_keypair();
    let stranger = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&known.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
    let refused_as_untrusted = |result: &Option<Result<(), IoTaskError>>| {
        matches!(
            result,
            Some(Err(IoTaskError::IngressDropped(
                DropReason::UntrustedSender
            )))
        )
    };

    // An answer where a question belongs, correctly signed.
    let answer = SendStatusFrame::signed(
        &stranger,
        receiver.public_key(),
        SendStatusBody::Answer {
            in_reply_to: Uuid::new_v4(),
            answer: crate::types::SendStatusAnswer::NotKnown,
        },
    );
    let bytes = status_frame_bytes(&answer);
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(
        refused_as_untrusted(&result),
        "an answer from an untrusted key is refused as untrusted: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "an answer from an untrusted key is not decoded into its typed form"
    );

    // A body no build reads, correctly signed over the frame as sent.
    let (_, payload) =
        crate::transport::send_status_frame::unread_body_payload(&stranger, &receiver.public_key());
    let result = handled(
        typed_decode_probe::framed(&payload),
        true,
        &receiver,
        &inbox_sender,
    )
    .await;
    assert!(
        refused_as_untrusted(&result),
        "a body no build reads, from an untrusted key, is refused as untrusted: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&payload),
        "a body no build reads, from an untrusted key, is not decoded"
    );

    // The same body from a trusted key is decoded, and refused there.
    let (_, payload) =
        crate::transport::send_status_frame::unread_body_payload(&known, &receiver.public_key());
    let result = handled(
        typed_decode_probe::framed(&payload),
        true,
        &receiver,
        &inbox_sender,
    )
    .await;
    assert!(
        matches!(
            &result,
            Some(Err(IoTaskError::Io(error))) if error.kind() == std::io::ErrorKind::InvalidData
        ),
        "a body no build reads, from a trusted key, is refused where it is decoded: {result:?}"
    );
    assert!(
        typed_decode_probe::attempted(&payload),
        "a status frame that passed its checks is handed to the typed decode"
    );
}

/// A connection on the host acceptor path on which `bytes` arrive, handled
/// until the acceptor is done with it or `DEADLINE` passes.
#[cfg(feature = "workspace-tests")]
async fn handled_by_the_host(
    bytes: Vec<u8>,
    registry: &HostAcceptorIdentityRegistry,
) -> Option<Result<(), IoTaskError>> {
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    client
        .write_all(&bytes)
        .await
        .expect("the frame is written");
    tokio::time::timeout(DEADLINE, handle_connection_demux(server, registry))
        .await
        .ok()
}

#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn on_a_host_an_envelope_its_identity_does_not_take_is_refused_before_it_is_decoded() {
    let known = make_keypair();
    let stranger = make_keypair();
    let member = make_keypair();
    let trusted = make_trusted_peers(&known.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
    let (registry, _owner) = demux_registry(&[(&member, &inbox_sender)]);

    // Correctly signed by a key the addressed identity does not trust.
    let envelope = make_signed_envelope(&stranger, member.public_key(), message("hello"));
    let bytes = envelope_to_bytes(&envelope).await;
    let result = handled_by_the_host(bytes.clone(), &registry).await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::IngressDropped(
                DropReason::UntrustedSender
            )))
        ),
        "a correctly signed frame from an untrusted key is refused as untrusted: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "a frame from an untrusted key is not decoded into its typed form"
    );

    // Correctly signed, for a key no identity on this host has.
    let envelope = make_signed_envelope(&known, make_keypair().public_key(), message("hello"));
    let bytes = envelope_to_bytes(&envelope).await;
    let result = handled_by_the_host(bytes.clone(), &registry).await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::Misaddressed { envelope_id })) if envelope_id == envelope.id
        ),
        "a frame for a key no identity has is refused as misaddressed: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "a frame for a key no identity has is not decoded into its typed form"
    );
}

/// While a host owes an identity its trust rows, an envelope from a key the
/// identity does not trust yet is kept, undecoded. It is decoded when the
/// sender's row is in, and then taken once and acknowledged.
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn on_a_host_a_kept_envelope_is_decoded_only_once_its_senders_row_is_in() {
    let sender = make_keypair();
    let member = make_keypair();
    let trusted = make_trusted_peers(&make_keypair().public_key());
    let (inbox, inbox_sender, finalizer) = classified_inbox_for_trust_with_runtime(&trusted, true);
    let inbox = Arc::new(inbox);
    let (registry, owner) = demux_registry(&[]);
    let registry = Arc::new(registry);
    registry
        .register_identity_owing_rows(
            &owner,
            member.public_key(),
            Arc::new(member.clone()),
            inbox_sender.clone(),
        )
        .expect("the identity registers owing rows");
    let mut kept = registry.parked_connections();

    let envelope = make_signed_envelope(&sender, member.public_key(), message("hello"));
    let envelope_id = envelope.id;
    let bytes = envelope_to_bytes(&envelope).await;
    let payload = bytes[4..].to_vec();
    let (client, server) = tokio::io::duplex(64 * 1024);
    let (mut client_read, mut client_write) = tokio::io::split(client);
    client_write
        .write_all(&bytes)
        .await
        .expect("the frame is written");
    let connection = {
        let registry = registry.clone();
        tokio::spawn(async move { handle_connection_demux(server, &registry).await })
    };
    tokio::time::timeout(DEADLINE, kept.wait_for(|kept_open| *kept_open == 1))
        .await
        .expect("the acceptor keeps the connection")
        .expect("the registry outlives the row");
    assert!(
        !typed_decode_probe::attempted(&payload),
        "an envelope kept for its sender's row is not decoded while it is kept"
    );
    assert!(inbox.test_classified_entries_snapshot().is_empty());

    trusted
        .write()
        .insert(test_trust_entry(
            "late-sender",
            &sender.public_key(),
            "tcp://127.0.0.1:4201",
        ))
        .expect("the late sender's row is inserted");
    registry.trust_rows_changed();
    let finalize = spawn_finalize_next_runtime(inbox.clone(), finalizer);
    let ack = tokio::time::timeout(DEADLINE, read_one_envelope(&mut client_read))
        .await
        .expect("an answer arrives once the row is in")
        .expect("the envelope is acknowledged");
    assert!(matches!(
        ack.kind,
        MessageKind::Ack { in_reply_to } if in_reply_to == envelope_id
    ));
    assert!(typed_decode_probe::attempted(&payload));
    let candidate = tokio::time::timeout(DEADLINE, finalize)
        .await
        .expect("the envelope is consumed")
        .expect("the finalizer ran");
    assert_eq!(candidate.interaction.id.0, envelope_id);
    tokio::time::timeout(DEADLINE, connection)
        .await
        .expect("the connection ends")
        .expect("the connection task ran")
        .expect("the kept envelope is taken");
}

/// The frame of a request whose params nest `depth` arrays, written by
/// `sender` for `to`: signed over `signed_depth` levels and sent with
/// `depth`, so it verifies exactly when the two are equal. With the frame's
/// envelope id.
#[cfg(feature = "workspace-tests")]
fn nested_request_bytes(
    sender: &Keypair,
    to: &PubKey,
    signed_depth: usize,
    depth: usize,
) -> (Uuid, Vec<u8>) {
    use crate::transport::codec::test_frames::{frame_bytes, signed_map, text};
    use ciborium::value::Value;

    let request = |depth: usize| {
        let mut nested = Value::Integer(0.into());
        for _ in 0..depth {
            nested = Value::Array(vec![nested]);
        }
        Value::Map(vec![
            (text("type"), text("request")),
            (text("intent"), text("probe")),
            (text("params"), nested),
        ])
    };
    let (id, entries) = signed_map(sender, to, request(signed_depth), request(depth));
    (id, frame_bytes(entries))
}

/// A frame nested as deep as the frame reader takes it is refused for its
/// signature, or for its sender's missing trust row, like any other: what
/// its `kind` holds is never decoded.
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_deeply_nested_frame_is_refused_for_authentication_before_its_kind_is_decoded() {
    /// The reader takes 256 levels in all; the envelope and its kind are two.
    const DEPTH: usize = 250;
    let known = make_keypair();
    let stranger = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&known.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

    // Names a trusted key; the signature does not cover what was sent.
    let (id, bytes) = nested_request_bytes(&known, &receiver.public_key(), 1, DEPTH);
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::InvalidSignature { envelope_id })) if envelope_id == id
        ),
        "the frame is refused for its signature: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "a deeply nested frame that fails its signature is not decoded into its typed form"
    );

    // Correctly signed by a key the identity does not trust.
    let (_, bytes) = nested_request_bytes(&stranger, &receiver.public_key(), DEPTH, DEPTH);
    let result = handled(bytes.clone(), true, &receiver, &inbox_sender).await;
    assert!(
        matches!(
            result,
            Some(Err(IoTaskError::IngressDropped(
                DropReason::UntrustedSender
            )))
        ),
        "the frame is refused as untrusted: {result:?}"
    );
    assert!(
        !typed_decode_probe::attempted(&bytes[4..]),
        "a deeply nested frame from an untrusted key is not decoded into its typed form"
    );
}

#[cfg(feature = "workspace-tests")]
fn request(intent: &str) -> MessageKind {
    MessageKind::Request {
        intent: intent.to_string(),
        params: serde_json::json!({}),
        blocks: None,
        reply_endpoint: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
    }
}

/// An envelope kind of every type, with requests under intents that are not
/// the supervisor bridge's: what no untrusted key gets decoded.
#[cfg(feature = "workspace-tests")]
fn kinds_an_untrusted_key_does_not_get_decoded() -> Vec<MessageKind> {
    let kinds = vec![
        message("hello"),
        MessageKind::IncarnationFencedMessage {
            body: "fenced".to_string(),
            blocks: None,
            content_taint: None,
            handling_mode: None,
            objective_id: None,
            expected_recipient: meerkat_core::comms::PeerRecipientIncarnation {
                mob_id: "mob".to_string(),
                agent_identity: "worker".to_string(),
                host_id: "host".to_string(),
                binding_generation: 1,
                member_session_id: "session".to_string(),
                generation: 2,
                fence_token: 3,
            },
        },
        request("another.intent"),
        request(""),
        request("supervisor.bridge.more"),
        request("Supervisor.Bridge"),
        request(" supervisor.bridge"),
        MessageKind::Lifecycle {
            kind: meerkat_core::comms::PeerLifecycleKind::PeerAdded,
            params: serde_json::json!({ "peer": "added" }),
        },
        MessageKind::Response {
            in_reply_to: Uuid::new_v4(),
            status: crate::types::Status::Completed,
            result: serde_json::json!({ "ok": true }),
            blocks: None,
            content_taint: None,
            handling_mode: None,
            objective_id: None,
        },
        MessageKind::Ack {
            in_reply_to: Uuid::new_v4(),
        },
    ];
    for kind in &kinds {
        // A new kind fails to compile here until it is in the list above.
        match kind {
            MessageKind::Message { .. }
            | MessageKind::IncarnationFencedMessage { .. }
            | MessageKind::Request { .. }
            | MessageKind::Lifecycle { .. }
            | MessageKind::Response { .. }
            | MessageKind::Ack { .. } => {}
        }
    }
    kinds
}

/// Whether the frame in `bytes` was handed to the typed decode while a
/// host's listener handled its connection.
#[cfg(feature = "workspace-tests")]
async fn decoded_while_handled_by_the_host(
    bytes: Vec<u8>,
    registry: &HostAcceptorIdentityRegistry,
) -> bool {
    let payload = bytes[4..].to_vec();
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    client
        .write_all(&bytes)
        .await
        .expect("the frame is written");
    let watching = async {
        while !typed_decode_probe::attempted(&payload) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        _ = handle_connection_demux(server, registry) => {}
        () = watching => {}
        () = tokio::time::sleep(DEADLINE) => {}
    }
    typed_decode_probe::attempted(&payload)
}

/// The one door: of everything a key the identity does not trust can sign,
/// only a request whose intent is exactly the supervisor bridge's is
/// decoded, on a single identity's listener and on a host's. A signature
/// there proves no more than that the sender holds the key it names. Every
/// other kind, and a request under any other intent, is refused undecoded.
/// A second kind or intent that got decoded would fail this row.
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn the_supervisor_bridge_request_is_the_one_frame_an_untrusted_key_gets_decoded() {
    let known = make_keypair();
    let stranger = make_keypair();
    let receiver = make_keypair();
    let trusted = make_trusted_peers(&known.public_key());
    let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
    let (registry, _owner) = demux_registry(&[(&receiver, &inbox_sender)]);

    for kind in kinds_an_untrusted_key_does_not_get_decoded() {
        let envelope = make_signed_envelope(&stranger, receiver.public_key(), kind.clone());
        let bytes = envelope_to_bytes(&envelope).await;
        for (listener, result) in [
            (
                "a single identity's listener",
                handled(bytes.clone(), true, &receiver, &inbox_sender).await,
            ),
            (
                "a host's listener",
                handled_by_the_host(bytes.clone(), &registry).await,
            ),
        ] {
            assert!(
                matches!(
                    result,
                    Some(Err(IoTaskError::IngressDropped(
                        DropReason::UntrustedSender
                    )))
                ),
                "{listener} refuses {kind:?} from an untrusted key as untrusted: {result:?}"
            );
        }
        assert!(
            !typed_decode_probe::attempted(&bytes[4..]),
            "{kind:?} from an untrusted key is not decoded"
        );
    }

    let bridge = request(meerkat_core::SUPERVISOR_BRIDGE_INTENT);
    let envelope = make_signed_envelope(&stranger, receiver.public_key(), bridge.clone());
    assert!(
        decoded_while_handled(
            envelope_to_bytes(&envelope).await,
            true,
            &receiver,
            &inbox_sender
        )
        .await,
        "a single identity's listener decodes a signed bridge request from an untrusted key"
    );
    let envelope = make_signed_envelope(&stranger, receiver.public_key(), bridge);
    assert!(
        decoded_while_handled_by_the_host(envelope_to_bytes(&envelope).await, &registry).await,
        "a host's listener decodes a signed bridge request from an untrusted key"
    );
}

/// An untrusted key's frame is counted and recorded exactly as admission
/// counts and records it. For each kind: the refusal, what the drop adds to
/// the inbox's counter, and the ingress authority's phase afterwards, with
/// nothing queued. Admission counts the drop of an acknowledgement or a
/// response on that counter, and not the drop of a kind that waits for its
/// delivery (a message, a request, a lifecycle notice).
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn an_untrusted_keys_frame_is_counted_and_recorded_as_admission_does_it() {
    use crate::peer_types::PeerIngressState;

    let known = make_keypair();
    let stranger = make_keypair();
    let receiver = make_keypair();
    for (kind, counted, phase) in [
        (message("hello"), 0, PeerIngressState::Dropped),
        (request("another.intent"), 0, PeerIngressState::Dropped),
        (
            MessageKind::Ack {
                in_reply_to: Uuid::new_v4(),
            },
            1,
            PeerIngressState::Dropped,
        ),
    ] {
        let trusted = make_trusted_peers(&known.public_key());
        let (inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
        assert_eq!(inbox.dropped_count(), Some(0));

        let envelope = make_signed_envelope(&stranger, receiver.public_key(), kind.clone());
        let bytes = envelope_to_bytes(&envelope).await;
        let result = handled(bytes, true, &receiver, &inbox_sender).await;
        assert!(
            matches!(
                result,
                Some(Err(IoTaskError::IngressDropped(
                    DropReason::UntrustedSender
                )))
            ),
            "{kind:?} is refused as untrusted: {result:?}"
        );
        assert_eq!(
            inbox.dropped_count(),
            Some(counted),
            "what the drop of {kind:?} adds to the counter"
        );
        assert_eq!(
            inbox.peer_authority_test_snapshot(),
            Some((phase, 0)),
            "the ingress authority's phase after the drop of {kind:?}, and nothing queued"
        );
    }
}
