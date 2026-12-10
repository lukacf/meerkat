//! IO task for handling incoming connections.
//!
//! Each incoming connection spawns an IO task that:
//! 1. Reads one frame (with length-prefix framing)
//! 2. Where peers are authenticated: checks the frame's signature, then asks
//!    the inbox seam whether the sender's envelope is taken at all, both
//!    from the frame's header, before anything in the frame is decoded into
//!    a typed form
//! 3. Decodes the envelope
//! 4. Runs ingress admission through the inbox seam
//! 5. If admitted: sends Ack (unless it's an Ack or Response)
//! 6. Closes connection (or keeps alive)

use std::net::SocketAddr;
use std::sync::Arc;

use bytes::Bytes;
use futures::{FutureExt, SinkExt, StreamExt};
use meerkat_core::comms::{PeerMessageMarks, PeerMessageMember};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::Framed;

use crate::identity::{Keypair, PubKey, Signature};
use crate::inbox::{DropReason, InboxSender};
use crate::signed_extras::SignedKindExtras;
use crate::transport::TransportError;
use crate::transport::codec::{EnvelopeFrame, RawFrameCodec, ReceivedFrame, VerifiedEnvelope};
use crate::transport::send_status_frame::{
    SendStatusBody, SendStatusFrame, UncheckedFrame, decode_unchecked_frame,
};
use crate::types::{Envelope, MessageKind};

/// A resolved inbound recipient identity: the addressed identity's signing
/// keypair and its inbox.
///
/// The keypair is load-bearing for acks, not cosmetic: the sender's router
/// accepts an ack only when `ack.from` equals the envelope's original `to`
/// (see `Router::send_on_stream`), so an ack signed by any other local
/// keypair surfaces sender-side as `PeerOffline`.
type ResolvedInboundIdentity = (Arc<Keypair>, InboxSender);

/// Handle an incoming connection.
///
/// Reads envelopes, validates them, admits them through the inbox seam,
/// then sends acks for admitted ingress as appropriate.
///
/// # Arguments
/// * `stream` - The async read/write stream (e.g., TcpStream or UnixStream)
/// * `keypair` - Our keypair for signing acks
/// * `require_peer_auth` - Whether to enforce signature+trusted-peer validation
/// * `inbox_sender` - Channel to send validated messages to the inbox
pub async fn handle_connection<S>(
    stream: S,
    require_peer_auth: bool,
    keypair: &Keypair,
    inbox_sender: &InboxSender,
) -> Result<(), IoTaskError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // The degenerate one-identity resolver: the single runtime identity is
    // addressable, everything else is misaddressed.
    handle_connection_inner(stream, require_peer_auth, None, None, |to| {
        (*to == keypair.public_key()).then(|| (Arc::new(keypair.clone()), inbox_sender.clone()))
    })
    .await
}

/// TCP-specific single-identity handler carrying the kernel-observed remote
/// socket address into ingress classification.
///
/// Keep [`handle_connection`] as the transport-generic wrapper for UDS and
/// duplex-based tests. Production TCP listeners must use this entry point.
pub(crate) async fn handle_tcp_connection<S>(
    stream: S,
    observed_source: SocketAddr,
    require_peer_auth: bool,
    keypair: &Keypair,
    inbox_sender: &InboxSender,
) -> Result<(), IoTaskError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    handle_connection_inner(
        stream,
        require_peer_auth,
        Some(observed_source),
        None,
        |to| {
            (*to == keypair.public_key()).then(|| (Arc::new(keypair.clone()), inbox_sender.clone()))
        },
    )
    .await
}

/// Handle an incoming connection on the multi-identity host acceptor path,
/// demultiplexing by `envelope.to` against the registered identity set.
///
/// Peer auth is deliberately NOT a parameter: the host path verifies
/// envelope signatures by construction (D1) — no field or flag exists that
/// could disable it.
#[cfg(test)]
pub(crate) async fn handle_connection_demux<S>(
    stream: S,
    registry: &crate::host_acceptor::HostAcceptorIdentityRegistry,
) -> Result<(), IoTaskError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    handle_connection_inner(stream, true, None, Some(registry), |to| {
        registry.resolve(to)
    })
    .await
}

/// TCP-specific multi-identity host-demux handler carrying the observed
/// remote socket address into the addressed member's classifier.
pub(crate) async fn handle_tcp_connection_demux<S>(
    stream: S,
    observed_source: SocketAddr,
    registry: &crate::host_acceptor::HostAcceptorIdentityRegistry,
) -> Result<(), IoTaskError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    handle_connection_inner(stream, true, Some(observed_source), Some(registry), |to| {
        registry.resolve(to)
    })
    .await
}

/// What one admitted envelope still owes its sender: the keypair an ack is
/// signed with, or nothing for a kind that is not acknowledged.
type AckOwed = Option<Arc<Keypair>>;

fn refusal_for_drop(reason: DropReason) -> IoTaskError {
    match reason {
        DropReason::SessionClosed => IoTaskError::InboxClosed,
        DropReason::InboxFull => IoTaskError::InboxFull,
        DropReason::UntrustedSender | DropReason::ClassificationRejected => {
            IoTaskError::IngressDropped(reason)
        }
    }
}

/// The refusal of a frame that this listener cannot decode, said without a
/// decode attempt.
fn undecodable(what: &'static str) -> IoTaskError {
    IoTaskError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("CBOR decode error: {what}"),
    ))
}

/// A decoded envelope with what its connection read beside it.
struct DecodedEnvelope {
    envelope: Envelope,
    /// The delivery marks of a peer message; every admission of the envelope
    /// carries the same marks.
    message_marks: PeerMessageMarks,
    /// What an acknowledgement names as taken: the marks this receiver read
    /// from the verified frame. A mark that did not read is not among them.
    took: Option<Vec<PeerMessageMember>>,
}

impl DecodedEnvelope {
    /// The envelope of a frame whose signature was checked. The delivery
    /// marks of a peer message ride as signed entries of the kind's map
    /// beside its typed members, and are read only from such a frame.
    fn verified(frame: EnvelopeFrame) -> Self {
        let message_marks = SignedKindExtras::of_received(&frame).marks;
        Self::with_marks(frame.envelope, message_marks)
    }

    /// The envelope of a listener that does not authenticate its peers: it
    /// reads no marks.
    fn unverified(frame: EnvelopeFrame) -> Self {
        Self::with_marks(frame.envelope, PeerMessageMarks::default())
    }

    fn with_marks(envelope: Envelope, message_marks: PeerMessageMarks) -> Self {
        let took = PeerMessageMember::taken(&message_marks);
        Self {
            envelope,
            message_marks,
            took,
        }
    }
}

/// An envelope as its connection holds it before its first admission.
enum ArrivedEnvelope {
    /// Its signature held and nothing of it is decoded yet: a listener that
    /// authenticates its peers.
    Verified(VerifiedEnvelope),
    /// Decoded at once: a listener that makes no check.
    Decoded(DecodedEnvelope),
}

impl ArrivedEnvelope {
    /// The key the envelope names as its sender and the key it is addressed
    /// to.
    fn sender_and_addressee(&self) -> (PubKey, PubKey) {
        match self {
            Self::Verified(verified) => (verified.header().from, verified.header().to),
            Self::Decoded(decoded) => (decoded.envelope.from, decoded.envelope.to),
        }
    }

    /// The refusal of an envelope that is not decoded yet, judged from its
    /// verified header: no identity has the addressed key, or the addressed
    /// identity's inbox refuses the sender's envelope before it is decoded
    /// ([`InboxSender::refusal_before_decode`]). `None`: the envelope is to
    /// be decoded and admitted, or it is decoded already.
    fn refusal_before_decode<R>(&self, resolve: &R) -> Option<IoTaskError>
    where
        R: Fn(&PubKey) -> Option<ResolvedInboundIdentity>,
    {
        let Self::Verified(verified) = self else {
            return None;
        };
        let header = verified.header();
        let Some(kind) = header.kind_type() else {
            return Some(undecodable("the envelope's kind is none this build reads"));
        };
        let Some((_, inbox_sender)) = resolve(&header.to) else {
            return Some(IoTaskError::Misaddressed {
                envelope_id: header.id,
            });
        };
        inbox_sender
            .refusal_before_decode(&header.from, kind, header.request_intent())
            .map(refusal_for_drop)
    }

    /// The envelope in its typed form, decoded now if it was not yet.
    fn decoded(self) -> Result<DecodedEnvelope, IoTaskError> {
        match self {
            Self::Verified(verified) => verified
                .decode()
                .map(DecodedEnvelope::verified)
                .map_err(IoTaskError::Io),
            Self::Decoded(decoded) => Ok(decoded),
        }
    }
}

/// One admission of one verified envelope: the recipient gate, then the
/// inbox seam. Returns what the sender is still owed, or the typed refusal.
///
/// `message_marks` are the delivery marks read from the envelope's verified
/// frame; every admission of the envelope carries the same marks.
async fn admit_once(
    envelope: &Envelope,
    require_peer_auth: bool,
    observed_tcp_source: Option<SocketAddr>,
    message_marks: &PeerMessageMarks,
    resolved: Option<ResolvedInboundIdentity>,
) -> Result<AckOwed, IoTaskError> {
    // Verify the envelope is addressed to a resolvable local identity. One
    // typed error covers both "never registered" and "registered then
    // removed" recipients.
    let Some((keypair, inbox_sender)) = resolved else {
        return Err(IoTaskError::Misaddressed {
            envelope_id: envelope.id,
        });
    };

    // Ack remains fire-and-forget. Response retains its legacy queue-admission
    // semantics: it neither waits for a handler nor produces another ACK.
    if matches!(
        &envelope.kind,
        MessageKind::Ack { .. } | MessageKind::Response { .. }
    ) {
        return match inbox_sender.send_connection_ingress(envelope.clone(), require_peer_auth) {
            crate::inbox::AdmissionOutcome::Admitted => Ok(None),
            crate::inbox::AdmissionOutcome::Dropped { reason } => Err(refusal_for_drop(reason)),
        };
    }

    // Admit through the inbox seam first. Typed admission outcome: explicit
    // drops are surfaced as `IoTaskError` so the IO task can react (close
    // connection, log, etc.) rather than silently returning `Ok(())`.
    // Runtime-bound peer input is acknowledged only after exact durable
    // admission. Control traffic receives a signed legacy ack as soon as its
    // exact FIFO head is handed to the volatile consumer; that weaker ack does
    // not claim runtime durability.
    let admission = match observed_tcp_source {
        Some(source) => {
            inbox_sender
                .send_tcp_connection_ingress_for_delivery(
                    envelope.clone(),
                    require_peer_auth,
                    source,
                    message_marks.clone(),
                )
                .await
        }
        None => {
            inbox_sender
                .send_connection_ingress_for_delivery(
                    envelope.clone(),
                    require_peer_auth,
                    message_marks.clone(),
                )
                .await
        }
    };
    match admission {
        crate::inbox::IngressDeliveryOutcome::DurablyResolved(
            meerkat_core::interaction::PeerIngressTerminalOutcomeKind::Rejected,
        ) => Err(IoTaskError::DurableAdmissionRejected {
            envelope_id: envelope.id,
        }),
        crate::inbox::IngressDeliveryOutcome::DurablyResolved(_)
        | crate::inbox::IngressDeliveryOutcome::VolatileHandedOff => {
            Ok(should_ack(&envelope.kind).then_some(keypair))
        }
        crate::inbox::IngressDeliveryOutcome::Queued => Ok(None),
        crate::inbox::IngressDeliveryOutcome::Dropped { reason } => Err(refusal_for_drop(reason)),
    }
}

/// Admission on the host acceptor, keeping the connection open while trust
/// rows are owed.
///
/// A member host answers at a placed member's key before the controller has
/// installed the trust rows of that member's wired peers. The envelope is
/// first judged as on any listener, so whatever is taken today is taken at
/// once. The first judgement of an envelope its addressed identity's inbox
/// refuses before it is decoded (no identity has the key, or the inbox does
/// not take that sender's envelope) is made from the verified header, and
/// the envelope stays undecoded; any other envelope is decoded and admitted.
/// When the envelope is refused and the addressed identity does not hold the
/// sender's trust row (or no identity has the key), the refusal is not
/// written while the registry's span is open: the connection waits. When the
/// span ends first, the first refusal stands, exactly as it would have been
/// written; the caller's own connection deadline cuts the wait the same way,
/// with nothing written.
///
/// When the sender's row is in, what follows depends on what the first
/// refusal judged. A refusal that judged only the address or the sender's
/// trust row (no identity had the key, or the identity did not trust the
/// sender) is followed by one admission, of the envelope decoded then if it
/// was not yet, and the envelope is answered. Any other refusal (a full or
/// closed inbox, a classification or durable rejection) stands as first
/// judged and is written at once: such an envelope is never admitted twice.
///
/// `sender_gone` resolves when the sender closes its side or writes again.
/// A sender that left has read that its envelope was not acknowledged. Once
/// the host has seen that close, its kept envelope is dropped with nothing
/// written and nothing of it is taken afterwards. A close that reaches the
/// host just as the row lands can go unseen: the envelope is then taken, its
/// acknowledgement goes unread, and a sender that sends the message again
/// delivers it a second time, since every send of a message carries its own
/// envelope id.
///
/// Whether a refused connection waits depends on the span alone. An envelope
/// for a key no identity has waits exactly like one for an identity that
/// does not trust its sender, so neither the answer nor its timing says
/// whether a key exists here. A sender the addressed identity trusts is
/// never kept: its refusal is written at once. Outside a span nothing waits.
async fn admit_while_rows_are_owed<R, G>(
    registry: &crate::host_acceptor::HostAcceptorIdentityRegistry,
    mut arrived: ArrivedEnvelope,
    require_peer_auth: bool,
    observed_tcp_source: Option<SocketAddr>,
    resolve: &R,
    sender_gone: G,
) -> Result<(DecodedEnvelope, AckOwed), IoTaskError>
where
    R: Fn(&PubKey) -> Option<ResolvedInboundIdentity>,
    G: Future,
{
    let (from, to) = arrived.sender_and_addressee();
    let trusting_recipient =
        || resolve(&to).filter(|(_, inbox_sender)| inbox_sender.trusts_sender(&from));

    // Armed before the first read of the trust store, so a row that lands
    // between a read and the wait still wakes this connection.
    let wake = registry.rows_wake().notified();
    tokio::pin!(wake);
    wake.as_mut().enable();
    tokio::pin!(sender_gone);

    let refusal = match arrived.refusal_before_decode(resolve) {
        Some(refusal) => refusal,
        None => {
            let decoded = arrived.decoded()?;
            match admit_once(
                &decoded.envelope,
                require_peer_auth,
                observed_tcp_source,
                &decoded.message_marks,
                resolve(&to),
            )
            .await
            {
                Ok(owed) => return Ok((decoded, owed)),
                Err(refusal) => {
                    arrived = ArrivedEnvelope::Decoded(decoded);
                    refusal
                }
            }
        }
    };
    let judged_only_address_or_trust = matches!(
        refusal,
        IoTaskError::Misaddressed { .. } | IoTaskError::IngressDropped(DropReason::UntrustedSender)
    );

    let mut kept = None;
    loop {
        if let Some(recipient) = trusting_recipient() {
            if !judged_only_address_or_trust {
                return Err(refusal);
            }
            // Let the reactor report a close that already arrived, then
            // look: a sender that left gets nothing taken.
            tokio::task::yield_now().await;
            if sender_gone.as_mut().now_or_never().is_some() {
                return Err(refusal);
            }
            let decoded = arrived.decoded()?;
            let owed = admit_once(
                &decoded.envelope,
                require_peer_auth,
                observed_tcp_source,
                &decoded.message_marks,
                Some(recipient),
            )
            .await?;
            return Ok((decoded, owed));
        }
        let Some(span_end) = registry.rows_owed_until() else {
            return Err(refusal);
        };
        if kept.is_none() {
            kept = Some(registry.keep_connection());
        }
        tokio::select! {
            biased;
            _ = sender_gone.as_mut() => return Err(refusal),
            () = wake.as_mut() => {}
            () = tokio::time::sleep_until(span_end) => {}
        }
        wake.set(registry.rows_wake().notified());
        wake.as_mut().enable();
    }
}

/// Shared per-connection body, parameterized by recipient-identity
/// resolution.
///
/// A listener that authenticates its peers checks a frame before it decodes
/// it. The frame's header is read from its CBOR tree; the signature is
/// checked over that tree; the addressed identity's inbox is asked whether
/// it takes that sender's envelope at all; and only then is the envelope
/// decoded into its typed form and admitted. A frame that fails a check is
/// refused undecoded. A listener that does not authenticate its peers has
/// nothing to check and decodes the frame at once: frame read, identity
/// gate, inbox admission, ack.
///
/// `rows_owed` is the host acceptor's registry on the demux path and `None`
/// on a single-identity listener, where nothing ever waits.
async fn handle_connection_inner<S, R>(
    stream: S,
    require_peer_auth: bool,
    observed_tcp_source: Option<SocketAddr>,
    rows_owed: Option<&crate::host_acceptor::HostAcceptorIdentityRegistry>,
    resolve: R,
) -> Result<(), IoTaskError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    R: Fn(&PubKey) -> Option<ResolvedInboundIdentity>,
{
    let mut framed = Framed::new(
        stream,
        RawFrameCodec::new(crate::transport::MAX_PAYLOAD_SIZE),
    );
    let raw = match framed.next().await {
        Some(Ok(raw)) => raw,
        Some(Err(err)) => return Err(IoTaskError::Io(err)),
        None => {
            return Err(IoTaskError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "connection closed",
            )));
        }
    };

    let arrived = if require_peer_auth {
        let received = ReceivedFrame::read(raw).map_err(IoTaskError::Io)?;
        let Some(header) = received.envelope_header() else {
            // A send status read is not an envelope. It is answered here, on
            // its own connection, and never reaches the inbox seam.
            let reply = answer_verified_send_status(received, &resolve).await?;
            framed.send(reply).await?;
            return Ok(());
        };
        // Verify signature, over the frame as received: a signed field this
        // build does not know is still covered.
        //
        // A rejected envelope is a *failed* admission, not successful
        // handling. Return a typed auth/address fault (mirroring the
        // `IngressDropped` arm below) so the listener's `Err -> warn` arm
        // records the rejection fact rather than treating the silent
        // `Ok(())` as a clean connection.
        let envelope_id = header.id;
        let Some(verified) = received.verify_envelope(header) else {
            return Err(IoTaskError::InvalidSignature { envelope_id });
        };
        if verified.header().kind_type().is_none() {
            return Err(undecodable("the envelope's kind is none this build reads"));
        }
        ArrivedEnvelope::Verified(verified)
    } else {
        match decode_unchecked_frame(raw).map_err(IoTaskError::Io)? {
            UncheckedFrame::Envelope(frame) => {
                ArrivedEnvelope::Decoded(DecodedEnvelope::unverified(frame))
            }
            UncheckedFrame::SendStatus(question) => {
                // A send status read is not an envelope. It is answered
                // here, on its own connection, and never reaches the inbox
                // seam.
                let resolved = resolve(&question.to);
                let reply = answer_send_status_frame(question, require_peer_auth, resolved).await?;
                framed.send(reply).await?;
                return Ok(());
            }
        }
    };

    let (decoded, owed) = match rows_owed {
        Some(registry) => {
            // One envelope per connection: anything the sender does on it
            // from here on (it closes, or writes again) means it no longer
            // waits for this envelope's answer.
            let sender_gone = framed.next();
            admit_while_rows_are_owed(
                registry,
                arrived,
                require_peer_auth,
                observed_tcp_source,
                &resolve,
                sender_gone,
            )
            .await?
        }
        None => {
            if let Some(refusal) = arrived.refusal_before_decode(&resolve) {
                return Err(refusal);
            }
            let decoded = arrived.decoded()?;
            let owed = admit_once(
                &decoded.envelope,
                require_peer_auth,
                observed_tcp_source,
                &decoded.message_marks,
                resolve(&decoded.envelope.to),
            )
            .await?;
            (decoded, owed)
        }
    };
    if let Some(keypair) = owed {
        framed
            .send(create_ack(&decoded.envelope, &keypair, decoded.took))
            .await?;
    }
    Ok(())
}

/// Determine if we should send an ack for this message kind.
///
/// Per spec:
/// - Message: Yes
/// - Request: Yes
/// - Response: No (legacy queued/no-ack semantics)
/// - Lifecycle: Yes (legacy volatile handoff ack)
/// - Ack: Never (would cause infinite loop)
fn should_ack(kind: &MessageKind) -> bool {
    matches!(
        kind,
        MessageKind::Message { .. }
            | MessageKind::IncarnationFencedMessage { .. }
            | MessageKind::Request { .. }
            | MessageKind::Lifecycle { .. }
    )
}

/// Create the frame of an Ack in reply to the given envelope.
///
/// `took` names the delivery marks of the acknowledged message that this
/// receiver read from its verified frame. With none, the Ack is the released
/// one, byte for byte. With some, they ride as a signed entry of the Ack's
/// kind beside `in_reply_to`: a sender that does not know the entry reads
/// past it and has an ordinary Ack.
fn create_ack(
    original: &Envelope,
    keypair: &Keypair,
    took: Option<Vec<PeerMessageMember>>,
) -> EnvelopeFrame {
    let mut ack = Envelope {
        id: uuid::Uuid::new_v4(),
        from: keypair.public_key(),
        to: original.from,
        kind: MessageKind::Ack {
            in_reply_to: original.id,
        },
        sig: Signature::new([0u8; 64]),
    };
    if took.is_some()
        && let Some(frame) = SignedKindExtras::took(took).frame(ack.clone(), Some(keypair))
    {
        return frame;
    }
    // Nothing taken, or the entry did not encode: the released Ack, which
    // says nothing about marks.
    ack.sign(keypair);
    EnvelopeFrame {
        envelope: ack,
        raw: Arc::new(Bytes::new()),
    }
}

/// Answer one frame of a send status read on a listener that authenticates
/// its peers.
///
/// The frame gets the checks an envelope gets, in the same order, each
/// before the frame is decoded: its signature, the identity it is addressed
/// to, then whether that identity answers the asker at all. Only a frame
/// that passed all three is decoded and answered
/// ([`answer_send_status_frame`]).
async fn answer_verified_send_status<R>(
    received: ReceivedFrame,
    resolve: &R,
) -> Result<SendStatusFrame, IoTaskError>
where
    R: Fn(&PubKey) -> Option<ResolvedInboundIdentity>,
{
    let Some(header) = received.send_status_header() else {
        return Err(undecodable(
            "neither an envelope nor a frame of a send status read",
        ));
    };
    let frame_id = header.id;
    let Some(verified) = received.verify_send_status(header) else {
        return Err(IoTaskError::InvalidSignature {
            envelope_id: frame_id,
        });
    };
    let header = verified.header();
    let Some(resolved) = resolve(&header.to) else {
        return Err(IoTaskError::Misaddressed {
            envelope_id: frame_id,
        });
    };
    if !resolved.1.answers_send_status_of(&header.from, true) {
        return Err(IoTaskError::IngressDropped(DropReason::UntrustedSender));
    }
    let question = verified.decode().map_err(IoTaskError::Io)?;
    answer_send_status_frame(question, true, Some(resolved)).await
}

/// Answer one decoded frame of a send status read, from the runtime's input
/// rows. `resolved` is the identity the frame is addressed to.
///
/// A question is answered with one signed frame for the same connection.
/// Nothing reaches the inbox seam: nothing is admitted, queued or
/// acknowledged. An asker this identity does not answer (untrusted under
/// peer auth, or the inbox has left) gets no frame, as for any refused
/// ingress. An answer is only ever read by the asker on the connection that
/// carried its question; one that arrives as a frame of its own answers
/// nothing.
async fn answer_send_status_frame(
    question: SendStatusFrame,
    require_peer_auth: bool,
    resolved: Option<ResolvedInboundIdentity>,
) -> Result<SendStatusFrame, IoTaskError> {
    let Some((keypair, inbox_sender)) = resolved else {
        return Err(IoTaskError::Misaddressed {
            envelope_id: question.id,
        });
    };
    let SendStatusBody::Query {
        envelope_id: asked_id,
    } = question.send_status
    else {
        return Err(IoTaskError::IngressDropped(
            DropReason::ClassificationRejected,
        ));
    };
    let Some(answer) = inbox_sender
        .answer_send_status(&question.from, asked_id, require_peer_auth)
        .await
    else {
        return Err(IoTaskError::IngressDropped(DropReason::UntrustedSender));
    };
    Ok(SendStatusFrame::signed(
        &keypair,
        question.from,
        SendStatusBody::Answer {
            in_reply_to: question.id,
            answer,
        },
    ))
}

/// Errors that can occur in IO task operations.
#[derive(Debug, thiserror::Error)]
pub enum IoTaskError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("CBOR error: {0}")]
    Cbor(String),
    #[error("Inbox closed")]
    InboxClosed,
    #[error("Inbox full")]
    InboxFull,
    #[error("Ingress dropped: {0:?}")]
    IngressDropped(DropReason),
    #[error("Rejected envelope {envelope_id}: invalid signature")]
    InvalidSignature { envelope_id: uuid::Uuid },
    #[error("Rejected envelope {envelope_id}: misaddressed (not addressed to us)")]
    Misaddressed { envelope_id: uuid::Uuid },
    #[error("Rejected envelope {envelope_id}: durable peer input was rejected")]
    DurableAdmissionRejected { envelope_id: uuid::Uuid },
}

impl IoTaskError {
    /// Whether this error represents a *rejected admission* (auth/address/policy
    /// fault) rather than a transport/IO failure. Lets the listener distinguish
    /// "we refused this peer" from "the connection broke" for metrics.
    pub fn is_admission_rejection(&self) -> bool {
        matches!(
            self,
            Self::InvalidSignature { .. }
                | Self::Misaddressed { .. }
                | Self::IngressDropped(_)
                | Self::DurableAdmissionRejected { .. }
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    #[cfg(feature = "workspace-tests")]
    mod kept_close_rows;
    #[cfg(feature = "workspace-tests")]
    mod marks_rows;
    #[cfg(feature = "workspace-tests")]
    mod order_rows;

    use super::*;
    use crate::classify::test_support;
    use crate::identity::PubKey;
    use crate::inbox::Inbox;
    use crate::transport::codec::TransportCodec;
    use crate::trust::{TrustEntry, TrustStore};
    use futures::StreamExt;
    use parking_lot::RwLock;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_util::codec::FramedRead;
    use uuid::Uuid;

    fn make_keypair() -> Keypair {
        Keypair::generate()
    }

    fn test_trust_entry(name: &str, pubkey: &PubKey, addr: &str) -> TrustEntry {
        TrustEntry {
            peer_id: pubkey.to_peer_id(),
            name: meerkat_core::comms::PeerName::new(name).expect("valid peer name"),
            pubkey: *pubkey,
            address: meerkat_core::comms::PeerAddress::parse(addr).expect("valid peer address"),
            meta: crate::PeerMeta::default(),
        }
    }

    fn make_trusted_peers(pubkey: &PubKey) -> Arc<RwLock<TrustStore>> {
        let mut store = TrustStore::new();
        store
            .insert(test_trust_entry(
                "test-peer",
                pubkey,
                "tcp://127.0.0.1:4200",
            ))
            .expect("trusted test peer should insert");
        Arc::new(RwLock::new(store))
    }

    #[cfg(feature = "workspace-tests")]
    fn classified_inbox_for_trust(
        trusted: &Arc<RwLock<TrustStore>>,
        require_peer_auth: bool,
    ) -> (Inbox, InboxSender) {
        Inbox::new_classified(test_support::classification_context_shared(
            trusted.clone(),
            require_peer_auth,
        ))
    }

    #[cfg(feature = "workspace-tests")]
    fn classified_inbox_for_trust_with_runtime(
        trusted: &Arc<RwLock<TrustStore>>,
        require_peer_auth: bool,
    ) -> (
        Inbox,
        InboxSender,
        meerkat_runtime::TestPeerIngressRuntimeFinalizer,
    ) {
        let (peer_comms_handle, finalizer) =
            meerkat_runtime::test_peer_comms_handle_and_runtime_finalizer();
        let context = Arc::new(crate::classify::IngressClassificationContext {
            require_peer_auth,
            trusted_peers: trusted.clone(),
            peer_comms_handle: Arc::new(RwLock::new(Some(peer_comms_handle))),
            inproc_namespace: None,
            durable_runtime_consumer: true,
        });
        let (inbox, sender) = Inbox::new_classified(context);
        (inbox, sender, finalizer)
    }

    #[cfg(feature = "workspace-tests")]
    fn spawn_finalize_next_runtime(
        inbox: Arc<Inbox>,
        finalizer: meerkat_runtime::TestPeerIngressRuntimeFinalizer,
    ) -> tokio::task::JoinHandle<meerkat_core::interaction::PeerInputCandidate> {
        tokio::spawn(async move {
            let claimed = loop {
                if let Some(claimed) = inbox.try_claim_one_classified() {
                    break claimed;
                }
                tokio::task::yield_now().await;
            };
            let claim = crate::runtime::comms_runtime::test_peer_ingress_queue_claim(claimed);
            finalizer
                .finalize(claim)
                .await
                .expect("real test MeerkatMachine must durably finalize the exact claim")
        })
    }

    async fn handoff_next_volatile(inbox: &Inbox) -> crate::inbox::ClassifiedInboxEntry {
        let claimed = loop {
            if let Some(claimed) = inbox.try_claim_one_classified() {
                break claimed;
            }
            tokio::task::yield_now().await;
        };
        let entry = claimed.entry.clone();
        let claim = meerkat_core::interaction::PeerIngressQueueClaim::from_comms_queue(
            claimed.claim_id,
            claimed.entry.raw_item_id,
            claimed.entry.class,
            claimed.entry.delivery_contract,
            None,
            claimed.lease,
        );
        claim
            .__handoff_volatile()
            .expect("volatile test handoff must remove the exact claimed head");
        entry
    }

    fn spawn_handoff_next_volatile(
        inbox: Arc<Inbox>,
    ) -> tokio::task::JoinHandle<crate::inbox::ClassifiedInboxEntry> {
        tokio::spawn(async move { handoff_next_volatile(&inbox).await })
    }

    fn make_signed_envelope(from_keypair: &Keypair, to: PubKey, kind: MessageKind) -> Envelope {
        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: from_keypair.public_key(),
            to,
            kind,
            sig: Signature::new([0u8; 64]),
        };
        envelope.sign(from_keypair);
        envelope
    }

    async fn envelope_to_bytes(envelope: &Envelope) -> Vec<u8> {
        let mut payload = Vec::new();
        ciborium::into_writer(envelope, &mut payload).unwrap();
        let len = payload.len() as u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&len.to_be_bytes());
        bytes.extend_from_slice(&payload);
        bytes
    }

    async fn read_one_envelope<R>(reader: &mut R) -> Result<Envelope, std::io::Error>
    where
        R: tokio::io::AsyncRead + Unpin,
    {
        let mut framed = FramedRead::new(
            reader,
            TransportCodec::new(crate::transport::MAX_PAYLOAD_SIZE),
        );
        match framed.next().await {
            Some(Ok(frame)) => Ok(frame.envelope),
            Some(Err(err)) => Err(err),
            None => Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "connection closed",
            )),
        }
    }

    #[test]
    fn test_handle_connection_compiles() {
        // This test just verifies the function signature compiles
        fn _check_signature<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
            _stream: S,
            _keypair: &Keypair,
            _trusted: &Arc<RwLock<TrustStore>>,
            _inbox_sender: &InboxSender,
        ) {
            // The handle_connection function exists with correct signature
        }
    }

    #[tokio::test]
    async fn test_io_task_reads_envelope() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let _trusted = make_trusted_peers(&sender_keypair.public_key());
        let (_inbox, _inbox_sender) = Inbox::new_transport_only();

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let envelope_id = envelope.id;
        let _bytes = envelope_to_bytes(&envelope).await;

        // We need to handle that Cursor doesn't really support async write back
        // For this test, we'll use a duplex stream instead
        let (client, server) = tokio::io::duplex(4096);
        let (mut server_read, _server_write) = tokio::io::split(server);
        let (_client_read, mut client_write) = tokio::io::split(client);

        // Write envelope from client
        let bytes = envelope_to_bytes(&envelope).await;
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        // Read just the envelope (not the full handle_connection)
        let received = read_one_envelope(&mut server_read).await.unwrap();
        assert_eq!(received.id, envelope_id);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_verifies_signature() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (mut inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

        // Create envelope with invalid signature
        let envelope = Envelope {
            id: Uuid::new_v4(),
            from: sender_keypair.public_key(),
            to: receiver_keypair.public_key(),
            kind: MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
            sig: Signature::new([0u8; 64]), // Invalid signature
        };
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (_client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let result = handle_connection(server, true, &receiver_keypair, &inbox_sender).await;
        // ROW #300: an invalid signature is a rejected admission, surfaced as a
        // typed auth fault — not a silent `Ok(())` that the listener would treat
        // as successful handling.
        assert!(matches!(result, Err(IoTaskError::InvalidSignature { .. })));
        assert!(
            result
                .as_ref()
                .err()
                .is_some_and(IoTaskError::is_admission_rejection),
            "invalid signature must classify as an admission rejection"
        );

        // No item in inbox
        let items = inbox.try_drain_classified();
        assert!(items.is_empty());
    }

    /// ROW #300 gate: an envelope addressed to a different recipient is rejected
    /// with a typed `Misaddressed` fault, not silently swallowed as `Ok(())`.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_misaddressed_returns_typed_fault() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let other_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (mut inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

        // Signed correctly, but addressed to `other_keypair`, not the receiver.
        let envelope = make_signed_envelope(
            &sender_keypair,
            other_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (_client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let result = handle_connection(server, true, &receiver_keypair, &inbox_sender).await;
        assert!(matches!(result, Err(IoTaskError::Misaddressed { .. })));
        assert!(
            result
                .as_ref()
                .err()
                .is_some_and(IoTaskError::is_admission_rejection)
        );

        let items = inbox.try_drain_classified();
        assert!(items.is_empty());
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_checks_trust() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let untrusted_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key()); // Only trust sender_keypair
        let (mut inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

        // Create envelope from untrusted peer
        let envelope = make_signed_envelope(
            &untrusted_keypair, // Not in trusted list
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (_client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let result = handle_connection(server, true, &receiver_keypair, &inbox_sender).await;
        assert!(matches!(
            result,
            Err(IoTaskError::IngressDropped(DropReason::UntrustedSender))
        ));

        // No item in inbox
        let items = inbox.try_drain_classified();
        assert!(items.is_empty());
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_admits_a_signed_field_this_build_does_not_know() {
        use crate::transport::codec::test_frames::{frame_bytes, message_kind, signed_map, text};

        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);
        let kind = message_kind(vec![(text("future_field"), text("kept"))]);
        let (expected_id, entries) = signed_map(
            &sender_keypair,
            &receiver_keypair.public_key(),
            kind.clone(),
            kind,
        );
        let bytes = frame_bytes(entries);

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        handle_connection(server, true, &receiver_keypair, &inbox_sender)
            .await
            .expect("a newer sender's optional signed field is admitted");
        let ack = read_one_envelope(&mut client_read).await.unwrap();
        assert!(matches!(ack.kind, MessageKind::Ack { in_reply_to } if in_reply_to == expected_id));
        let candidate = finalize.await.unwrap();
        assert_eq!(candidate.interaction.id.0, expected_id);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_refuses_a_signed_field_altered_after_signing() {
        use crate::transport::codec::test_frames::{frame_bytes, message_kind, signed_map, text};

        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
        let (_, entries) = signed_map(
            &sender_keypair,
            &receiver_keypair.public_key(),
            message_kind(vec![(text("future_field"), text("kept"))]),
            message_kind(vec![(text("future_field"), text("altered"))]),
        );
        let bytes = frame_bytes(entries);

        let (client, server) = tokio::io::duplex(4096);
        let (_client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let result = handle_connection(server, true, &receiver_keypair, &inbox_sender).await;
        assert!(matches!(result, Err(IoTaskError::InvalidSignature { .. })));
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_accepts_invalid_signature_when_auth_disabled() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&make_keypair().public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, false);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);

        let envelope = Envelope {
            id: Uuid::new_v4(),
            from: sender_keypair.public_key(),
            to: receiver_keypair.public_key(),
            kind: MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
            sig: Signature::new([0u8; 64]), // Invalid signature
        };
        let bytes = envelope_to_bytes(&envelope).await;
        let expected_id = envelope.id;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        handle_connection(server, false, &receiver_keypair, &inbox_sender)
            .await
            .unwrap();

        let ack = read_one_envelope(&mut client_read).await.unwrap();
        match ack.kind {
            MessageKind::Ack { in_reply_to } => assert_eq!(in_reply_to, expected_id),
            _ => panic!("expected Ack"),
        }

        let candidate = finalize.await.unwrap();
        assert_eq!(candidate.interaction.id.0, expected_id);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_accepts_untrusted_sender_when_auth_disabled() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let untrusted_keypair = make_keypair();
        let trusted = make_trusted_peers(&untrusted_keypair.public_key()); // not relevant in no-auth mode
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, false);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);

        let envelope = make_signed_envelope(
            &sender_keypair, // not in trusted list
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;
        let expected_id = envelope.id;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        handle_connection(server, false, &receiver_keypair, &inbox_sender)
            .await
            .unwrap();

        let ack = read_one_envelope(&mut client_read).await.unwrap();
        match ack.kind {
            MessageKind::Ack { in_reply_to } => assert_eq!(in_reply_to, expected_id),
            _ => panic!("expected Ack"),
        }

        let candidate = finalize.await.unwrap();
        assert_eq!(candidate.interaction.id.0, expected_id);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_sends_ack() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let original_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        // Send envelope
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        // Handle connection
        let handle = tokio::spawn(async move {
            handle_connection(server, true, &receiver_keypair, &inbox_sender).await
        });

        // Read ack from client side
        let ack = read_one_envelope(&mut client_read).await.unwrap();
        handle.await.unwrap().unwrap();
        finalize.await.unwrap();

        // Verify ack
        match ack.kind {
            MessageKind::Ack { in_reply_to } => {
                assert_eq!(in_reply_to, original_id);
            }
            _ => panic!("expected Ack"),
        }
        assert!(ack.verify());
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_enqueues_to_inbox() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let envelope_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
            // Read the ack to prevent blocking
            let mut buf = vec![0u8; 1024];
            let _ = client_read.read(&mut buf).await;
        });

        handle_connection(server, true, &receiver_keypair, &inbox_sender)
            .await
            .unwrap();

        let candidate = finalize.await.unwrap();
        assert_eq!(candidate.interaction.id.0, envelope_id);
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_ack_for_message() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let original_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let handle = tokio::spawn(async move {
            handle_connection(server, true, &receiver_keypair, &inbox_sender).await
        });

        // Should receive an ack
        let ack = read_one_envelope(&mut client_read).await.unwrap();
        handle.await.unwrap().unwrap();
        finalize.await.unwrap();

        match ack.kind {
            MessageKind::Ack { in_reply_to } => assert_eq!(in_reply_to, original_id),
            _ => panic!("expected Ack for Message"),
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_ack_for_multimodal_message() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: Some(vec![meerkat_core::ContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "abc".into(),
                }]),
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let original_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let handle = tokio::spawn(async move {
            handle_connection(server, true, &receiver_keypair, &inbox_sender).await
        });

        let ack = read_one_envelope(&mut client_read).await.unwrap();
        handle.await.unwrap().unwrap();
        finalize.await.unwrap();

        match ack.kind {
            MessageKind::Ack { in_reply_to } => assert_eq!(in_reply_to, original_id),
            _ => panic!("expected Ack for multimodal Message"),
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_ack_for_request() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Request {
                objective_id: None,
                content_taint: None,
                intent: "test".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: None,
                handling_mode: None,
            },
        );
        let original_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let handle = tokio::spawn(async move {
            handle_connection(server, true, &receiver_keypair, &inbox_sender).await
        });

        // Should receive an ack
        let ack = read_one_envelope(&mut client_read).await.unwrap();
        handle.await.unwrap().unwrap();
        finalize.await.unwrap();

        match ack.kind {
            MessageKind::Ack { in_reply_to } => assert_eq!(in_reply_to, original_id),
            _ => panic!("expected Ack for Request"),
        }
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn incarnation_fenced_durable_rejection_closes_without_success_ack() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::IncarnationFencedMessage {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "fenced work".to_string(),
                handling_mode: None,
                expected_recipient: meerkat_core::comms::PeerRecipientIncarnation {
                    mob_id: "mob".to_string(),
                    agent_identity: "worker".to_string(),
                    host_id: "host".to_string(),
                    binding_generation: 1,
                    member_session_id: "different-session".to_string(),
                    generation: 1,
                    fence_token: 7,
                },
            },
        );
        let original_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;
        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let handle = tokio::spawn(async move {
            handle_connection(server, true, &receiver_keypair, &inbox_sender).await
        });
        let ack = read_one_envelope(&mut client_read).await;
        let error = handle
            .await
            .unwrap()
            .expect_err("durable rejection must close without an ACK");
        let candidate = finalize.await.unwrap();

        assert_eq!(candidate.interaction.id.0, original_id);
        assert!(matches!(
            candidate.interaction.content,
            meerkat_core::InteractionContent::IncarnationFencedMessage { .. }
        ));
        assert!(
            ack.is_err(),
            "durable rejection must not produce a success ACK"
        );
        assert!(matches!(
            error,
            IoTaskError::DurableAdmissionRejected { envelope_id }
                if envelope_id == original_id
        ));
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn tcp_handler_threads_observed_source_into_reply_endpoint_classification() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);
        let declared = meerkat_core::comms::PeerAddress::parse("tcp://203.0.113.88:4311").unwrap();
        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Request {
                content_taint: None,
                intent: "probe".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: Some(declared),
                handling_mode: None,
                objective_id: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let source = "192.0.2.77:51900".parse().unwrap();
        let handle = tokio::spawn(async move {
            handle_tcp_connection(server, source, true, &receiver_keypair, &inbox_sender).await
        });
        let _ack = read_one_envelope(&mut client_read).await.unwrap();
        handle.await.unwrap().unwrap();

        let candidate = finalize.await.unwrap();
        assert_eq!(
            candidate.ingress.declared_reply_endpoint,
            Some(meerkat_core::comms::PeerAddress::parse("tcp://192.0.2.77:4311").unwrap())
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_no_ack_for_ack() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (_inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Ack {
                in_reply_to: Uuid::new_v4(),
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        handle_connection(server, true, &receiver_keypair, &inbox_sender)
            .await
            .unwrap();

        // Should NOT receive an ack - connection closes without data
        let result = read_one_envelope(&mut client_read).await;
        assert!(result.is_err(), "Should not receive ack for Ack message");
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_response_preserves_legacy_queued_no_ack_semantics() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let in_reply_to = Uuid::new_v4();
        let (mut inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Response {
                objective_id: None,
                content_taint: None,
                in_reply_to,
                status: crate::types::Status::Completed,
                result: serde_json::json!({}),
                blocks: None,
                handling_mode: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        handle_connection(server, true, &receiver_keypair, &inbox_sender)
            .await
            .unwrap();

        assert!(
            read_one_envelope(&mut client_read).await.is_err(),
            "Response must not receive an ACK"
        );
        let entries = inbox.try_drain_classified();
        assert_eq!(
            entries.len(),
            1,
            "Response must remain queued for its consumer"
        );
        assert_eq!(
            entries[0].class,
            meerkat_core::PeerInputClass::ResponseTerminal
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn supervisor_bridge_request_acknowledges_exact_volatile_handoff() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&make_keypair().public_key());
        let (inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
        let handoff = spawn_handoff_next_volatile(Arc::new(inbox));

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Request {
                objective_id: None,
                content_taint: None,
                intent: meerkat_core::SUPERVISOR_BRIDGE_INTENT.to_string(),
                params: serde_json::json!({
                    "command": "bind_member",
                    "supervisor": {
                        "name": "mob/__mob_supervisor__",
                        "peer_id": sender_keypair.public_key().to_peer_id(),
                        "address": "inproc://mob/__mob_supervisor__"
                    },
                    "epoch": 1,
                    "protocol_version": 1,
                    "expected_peer_id": "peer-id",
                    "expected_address": "inproc://peer"
                }),
                blocks: None,
                reply_endpoint: None,
                handling_mode: None,
            },
        );
        let original_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;
        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        handle_connection(server, true, &receiver_keypair, &inbox_sender)
            .await
            .expect("supervisor bridge request must complete after volatile handoff");

        let ack = read_one_envelope(&mut client_read)
            .await
            .expect("supervisor bridge request must receive a signed weak ACK");
        assert!(matches!(
            ack.kind,
            MessageKind::Ack {
                in_reply_to,
            } if in_reply_to == original_id
        ));
        assert!(ack.verify(), "supervisor bridge ACK must be signed");

        let entry = handoff.await.expect("volatile handoff task");
        assert_eq!(
            entry.auth,
            meerkat_core::PeerIngressAuthDecision::Exempt(
                meerkat_core::PeerIngressAuthExemption::SupervisorBridge
            )
        );
        assert_eq!(
            entry.delivery_contract,
            meerkat_core::PeerIngressDeliveryContract::VolatileControl
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_drop_invalid_signature() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (mut inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

        // Create envelope with invalid signature
        let envelope = Envelope {
            id: Uuid::new_v4(),
            from: sender_keypair.public_key(),
            to: receiver_keypair.public_key(),
            kind: MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
            sig: Signature::new([0u8; 64]), // Invalid
        };
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        // ROW #300: an invalid signature is a rejected admission surfaced as a
        // typed auth fault, not a silent `Ok(())` the listener would treat as a
        // clean connection.
        let outcome = handle_connection(server, true, &receiver_keypair, &inbox_sender).await;
        assert!(
            matches!(outcome, Err(IoTaskError::InvalidSignature { .. })),
            "invalid signature must classify as a typed admission rejection, got {outcome:?}"
        );

        // No ack sent - the connection is dropped on the rejection rather than
        // acknowledged.
        let result = read_one_envelope(&mut client_read).await;
        assert!(result.is_err(), "Should not send ack for invalid signature");

        // No inbox item
        let items = inbox.try_drain_classified();
        assert!(items.is_empty());
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_drop_untrusted_sender() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let other_keypair = make_keypair();
        let trusted = make_trusted_peers(&other_keypair.public_key()); // sender NOT trusted
        let (mut inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);

        let envelope = make_signed_envelope(
            &sender_keypair, // Not trusted
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let result = handle_connection(server, true, &receiver_keypair, &inbox_sender).await;
        assert!(matches!(
            result,
            Err(IoTaskError::IngressDropped(DropReason::UntrustedSender))
        ));

        // No ack sent - connection closes without data
        let result = read_one_envelope(&mut client_read).await;
        assert!(result.is_err(), "Should not send ack for untrusted sender");

        // No inbox item
        let items = inbox.try_drain_classified();
        assert!(items.is_empty());
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_ack_waits_for_final_admission_outcome() {
        // DOGMA-12 defensive scan: if admission rejects the ingress item,
        // the transport must not send an Ack first.
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
        drop(inbox);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let result = handle_connection(server, true, &receiver_keypair, &inbox_sender).await;
        assert!(matches!(result, Err(IoTaskError::InboxClosed)));

        let read_result = read_one_envelope(&mut client_read).await;
        assert!(
            read_result.is_err(),
            "admission rejection must not leak an Ack before the final outcome"
        );
    }

    /// Regression: the IO task must read trust through the shared
    /// `Arc<RwLock<TrustStore>>` handle — not a snapshot — so that a
    /// peer added to the router *after* the connection is accepted is
    /// still admitted. This locks in the Wave 3 D Row 20 invariant: one
    /// trust authority, one read path, no snapshot divergence.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_io_task_reads_live_trust_after_listener_spawn() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();

        // Start with an EMPTY trust set. If the IO task snapshotted at
        // spawn time, the subsequent add below would not be visible and
        // the envelope would be silently dropped.
        let trusted = Arc::new(RwLock::new(TrustStore::new()));
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Message {
                objective_id: None,
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                in_reply_to: None,
            },
        );
        let envelope_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);

        // Mutate the trust set AFTER the IO task would normally have
        // snapshotted, but BEFORE the envelope is delivered. The live
        // read must observe this mutation.
        trusted
            .write()
            .insert(test_trust_entry(
                "sender",
                &sender_keypair.public_key(),
                "tcp://127.0.0.1:0",
            ))
            .expect("live trust insert should succeed");

        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
            // Read the ack to avoid blocking.
            let mut buf = vec![0u8; 1024];
            let _ = client_read.read(&mut buf).await;
        });

        handle_connection(server, true, &receiver_keypair, &inbox_sender)
            .await
            .unwrap();

        let candidate = finalize.await.unwrap();
        assert_eq!(candidate.interaction.id.0, envelope_id);
    }

    // ---- host acceptor demux path (D1) ----

    use crate::host_acceptor::HostAcceptorIdentityRegistry;

    fn demux_registry(
        identities: &[(&Keypair, &InboxSender)],
    ) -> (
        HostAcceptorIdentityRegistry,
        Arc<dyn std::any::Any + Send + Sync>,
    ) {
        let registry = HostAcceptorIdentityRegistry::new();
        let owner: Arc<dyn std::any::Any + Send + Sync> = Arc::new(());
        registry.install_owner(owner.clone()).unwrap();
        for (keypair, inbox_sender) in identities {
            registry
                .register_identity(
                    &owner,
                    keypair.public_key(),
                    Arc::new((*keypair).clone()),
                    (*inbox_sender).clone(),
                )
                .unwrap();
        }
        (registry, owner)
    }

    /// Inside the rows-owed span, an envelope the addressed identity admits
    /// without the sender's trust row (a supervisor bridge request, exempt
    /// from the trust check) is admitted and acknowledged at once: only a
    /// refusal is held back, never an admission.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn inside_the_span_an_envelope_admitted_without_a_trust_row_is_answered_at_once() {
        let sender_keypair = make_keypair();
        let receiver_keypair = make_keypair();
        let trusted = make_trusted_peers(&make_keypair().public_key());
        let (inbox, inbox_sender) = classified_inbox_for_trust(&trusted, true);
        let handoff = spawn_handoff_next_volatile(Arc::new(inbox));
        let (registry, owner) = demux_registry(&[]);
        registry
            .register_identity_owing_rows(
                &owner,
                receiver_keypair.public_key(),
                Arc::new(receiver_keypair.clone()),
                inbox_sender.clone(),
            )
            .unwrap();
        assert!(registry.rows_owed(), "the registration opened the span");
        assert!(
            !inbox_sender.trusts_sender(&sender_keypair.public_key()),
            "the sender holds no trust row on the addressed identity"
        );
        let mut kept = registry.parked_connections();
        kept.borrow_and_update();

        let envelope = make_signed_envelope(
            &sender_keypair,
            receiver_keypair.public_key(),
            MessageKind::Request {
                objective_id: None,
                content_taint: None,
                intent: meerkat_core::SUPERVISOR_BRIDGE_INTENT.to_string(),
                params: serde_json::json!({
                    "command": "bind_member",
                    "supervisor": {
                        "name": "mob/__mob_supervisor__",
                        "peer_id": sender_keypair.public_key().to_peer_id(),
                        "address": "inproc://mob/__mob_supervisor__"
                    },
                    "epoch": 1,
                    "protocol_version": 1,
                    "expected_peer_id": "peer-id",
                    "expected_address": "inproc://peer"
                }),
                blocks: None,
                reply_endpoint: None,
                handling_mode: None,
            },
        );
        let original_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;
        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        handle_connection_demux(server, &registry)
            .await
            .expect("the exempt request is admitted inside the span");
        let ack = read_one_envelope(&mut client_read)
            .await
            .expect("the exempt request is acknowledged");
        assert!(matches!(
            ack.kind,
            MessageKind::Ack {
                in_reply_to,
            } if in_reply_to == original_id
        ));
        handoff.await.expect("volatile handoff task");
        assert!(
            !kept.has_changed().unwrap(),
            "an admitted envelope's connection is never kept"
        );
    }

    /// §11 demux row: an envelope addressed to member B lands in B's inbox
    /// and the ack is signed by B's keypair — the ADDRESSED identity, not
    /// any other registered identity.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_demux_routes_by_to_and_acks_with_addressed_keypair() {
        let sender_keypair = make_keypair();
        let member_a = make_keypair();
        let member_b = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (mut inbox_a, inbox_sender_a) = classified_inbox_for_trust(&trusted, true);
        let (inbox_b, inbox_sender_b, finalizer_b) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize_b = spawn_finalize_next_runtime(Arc::new(inbox_b), finalizer_b);
        let (registry, _owner) =
            demux_registry(&[(&member_a, &inbox_sender_a), (&member_b, &inbox_sender_b)]);

        let envelope = make_signed_envelope(
            &sender_keypair,
            member_b.public_key(),
            MessageKind::Message {
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                objective_id: None,
                in_reply_to: None,
            },
        );
        let original_id = envelope.id;
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let handle = tokio::spawn(async move { handle_connection_demux(server, &registry).await });

        let ack = read_one_envelope(&mut client_read).await.unwrap();
        handle.await.unwrap().unwrap();
        let candidate_b = finalize_b.await.unwrap();

        match ack.kind {
            MessageKind::Ack { in_reply_to } => assert_eq!(in_reply_to, original_id),
            _ => panic!("expected Ack"),
        }
        assert_eq!(
            ack.from,
            member_b.public_key(),
            "ack must be signed by the ADDRESSED member's keypair"
        );
        assert!(ack.verify(), "ack must carry a valid member-B signature");

        assert_eq!(candidate_b.interaction.id.0, original_id);
        assert!(
            inbox_a.try_drain_classified().is_empty(),
            "member A must not receive an envelope addressed to B"
        );
    }

    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn tcp_demux_threads_observed_source_to_addressed_member_classifier() {
        let sender_keypair = make_keypair();
        let member = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox, inbox_sender, finalizer) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize = spawn_finalize_next_runtime(Arc::new(inbox), finalizer);
        let (registry, _owner) = demux_registry(&[(&member, &inbox_sender)]);
        let envelope = make_signed_envelope(
            &sender_keypair,
            member.public_key(),
            MessageKind::Request {
                content_taint: None,
                intent: "probe".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                reply_endpoint: Some(
                    meerkat_core::comms::PeerAddress::parse("tcp://198.51.100.90:4311").unwrap(),
                ),
                handling_mode: None,
                objective_id: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;
        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let handle = tokio::spawn(async move {
            handle_tcp_connection_demux(server, "192.0.2.91:52000".parse().unwrap(), &registry)
                .await
        });
        let _ack = read_one_envelope(&mut client_read).await.unwrap();
        handle.await.unwrap().unwrap();

        let candidate = finalize.await.unwrap();
        assert_eq!(
            candidate.ingress.declared_reply_endpoint,
            Some(meerkat_core::comms::PeerAddress::parse("tcp://192.0.2.91:4311").unwrap())
        );
    }

    /// §11 misaddressed row: an envelope addressed to a never-registered key
    /// is rejected with the typed `Misaddressed` fault, no ack sent.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_demux_misaddressed_unregistered_identity_rejected() {
        let sender_keypair = make_keypair();
        let member_a = make_keypair();
        let stranger = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (mut inbox_a, inbox_sender_a) = classified_inbox_for_trust(&trusted, true);
        let (registry, _owner) = demux_registry(&[(&member_a, &inbox_sender_a)]);

        let envelope = make_signed_envelope(
            &sender_keypair,
            stranger.public_key(),
            MessageKind::Message {
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                objective_id: None,
                in_reply_to: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let result = handle_connection_demux(server, &registry).await;
        assert!(matches!(result, Err(IoTaskError::Misaddressed { .. })));

        let read_result = read_one_envelope(&mut client_read).await;
        assert!(read_result.is_err(), "no ack for a misaddressed envelope");
        assert!(inbox_a.try_drain_classified().is_empty());
    }

    /// §11 unregistered-identity row: register → remove → send is the same
    /// typed reject as never-registered; removal requires the installed
    /// owner (a wrong owner gets a typed error and the registry is never
    /// mutated).
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_demux_registered_then_removed_identity_rejected() {
        let sender_keypair = make_keypair();
        let member_a = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (mut inbox_a, inbox_sender_a) = classified_inbox_for_trust(&trusted, true);
        let registry = HostAcceptorIdentityRegistry::new();
        let owner: Arc<dyn std::any::Any + Send + Sync> = Arc::new(());
        registry.install_owner(owner.clone()).unwrap();
        registry
            .register_identity(
                &owner,
                member_a.public_key(),
                Arc::new(member_a.clone()),
                inbox_sender_a.clone(),
            )
            .unwrap();

        // Wrong owner: typed error, registry never mutated.
        let intruder: Arc<dyn std::any::Any + Send + Sync> = Arc::new(());
        let wrong = registry.remove_identity(&intruder, &member_a.public_key());
        assert!(matches!(
            wrong,
            Err(crate::host_acceptor::HostAcceptorError::OwnerMismatch)
        ));
        assert!(
            registry.resolve(&member_a.public_key()).is_some(),
            "wrong-owner removal must not mutate the registry"
        );

        // Installed owner: removal succeeds, and the identity now rejects.
        assert!(
            registry
                .remove_identity(&owner, &member_a.public_key())
                .unwrap()
        );

        let envelope = make_signed_envelope(
            &sender_keypair,
            member_a.public_key(),
            MessageKind::Message {
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                objective_id: None,
                in_reply_to: None,
            },
        );
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (_client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let result = handle_connection_demux(server, &registry).await;
        assert!(matches!(result, Err(IoTaskError::Misaddressed { .. })));
        assert!(inbox_a.try_drain_classified().is_empty());
    }

    /// §11 mandatory-auth row: the demux entry point has no peer-auth
    /// parameter (type-level absence — compare `handle_connection`'s
    /// `require_peer_auth`), so an unsigned envelope is rejected even when
    /// the registered identity's own inbox context was built from a
    /// `require_peer_auth = false` configuration.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_demux_rejects_unsigned_envelope_despite_no_auth_context() {
        let sender_keypair = make_keypair();
        let member_a = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        // The context a `require_peer_auth = false` CoreCommsConfig would
        // produce — the acceptor never reads it.
        let (mut inbox_a, inbox_sender_a) = classified_inbox_for_trust(&trusted, false);
        let (registry, _owner) = demux_registry(&[(&member_a, &inbox_sender_a)]);

        let envelope = Envelope {
            id: Uuid::new_v4(),
            from: sender_keypair.public_key(),
            to: member_a.public_key(),
            kind: MessageKind::Message {
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                objective_id: None,
                in_reply_to: None,
            },
            sig: Signature::new([0u8; 64]), // unsigned
        };
        let bytes = envelope_to_bytes(&envelope).await;

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let result = handle_connection_demux(server, &registry).await;
        assert!(matches!(result, Err(IoTaskError::InvalidSignature { .. })));

        let read_result = read_one_envelope(&mut client_read).await;
        assert!(read_result.is_err(), "no ack for an unsigned envelope");
        assert!(inbox_a.try_drain_classified().is_empty());
    }

    /// §11 byte-compat row: the demux path accepts the SAME hand-written
    /// wire bytes (u32-BE length prefix + ciborium CBOR envelope — the
    /// `envelope_to_bytes` recipe) as the single-identity path, and the
    /// signature verifies — no signed-region or codec drift across the
    /// refactor. The exact-byte signable-region fixtures in types.rs stand
    /// untouched as the primary pin.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn test_demux_accepts_hand_encoded_envelope_bytes() {
        let sender_keypair = make_keypair();
        let member_a = make_keypair();
        let trusted = make_trusted_peers(&sender_keypair.public_key());
        let (inbox_a, inbox_sender_a, finalizer_a) =
            classified_inbox_for_trust_with_runtime(&trusted, true);
        let finalize_a = spawn_finalize_next_runtime(Arc::new(inbox_a), finalizer_a);
        let (registry, _owner) = demux_registry(&[(&member_a, &inbox_sender_a)]);

        let envelope = make_signed_envelope(
            &sender_keypair,
            member_a.public_key(),
            MessageKind::Message {
                content_taint: None,
                blocks: None,
                body: "hello".to_string(),
                handling_mode: None,
                objective_id: None,
                in_reply_to: None,
            },
        );
        let original_id = envelope.id;

        // Hand-encode the frame: 4-byte big-endian length prefix followed by
        // the ciborium CBOR envelope, no codec involved on the write side.
        let mut payload = Vec::new();
        ciborium::into_writer(&envelope, &mut payload).unwrap();
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        bytes.extend_from_slice(&payload);

        let (client, server) = tokio::io::duplex(4096);
        let (mut client_read, mut client_write) = tokio::io::split(client);
        tokio::spawn(async move {
            client_write.write_all(&bytes).await.unwrap();
        });

        let handle = tokio::spawn(async move { handle_connection_demux(server, &registry).await });

        let ack = read_one_envelope(&mut client_read).await.unwrap();
        handle.await.unwrap().unwrap();
        let candidate = finalize_a.await.unwrap();
        match ack.kind {
            MessageKind::Ack { in_reply_to } => assert_eq!(in_reply_to, original_id),
            _ => panic!("expected Ack"),
        }
        assert_eq!(ack.from, member_a.public_key());

        assert_eq!(candidate.interaction.id.0, original_id);
    }
}
