//! Router for Meerkat comms - high-level send API.

#[cfg(not(target_arch = "wasm32"))]
use futures::{SinkExt, StreamExt};
use parking_lot::RwLock;
#[cfg(all(not(unix), not(target_arch = "wasm32")))]
use std::io::ErrorKind;
use std::sync::Arc;
// The in-process lane is compiled for wasm32 too, and it carries the park
// bound in its typed outcome, so `Duration` is no longer stream-transport-only.
use std::time::Duration;
use thiserror::Error;
#[cfg(not(target_arch = "wasm32"))]
use tokio::io::{AsyncRead, AsyncWrite};
#[cfg(not(target_arch = "wasm32"))]
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;
#[cfg(not(target_arch = "wasm32"))]
use tokio_util::codec::Framed;
use uuid::Uuid;

use crate::identity::Keypair;
use crate::inbox::InboxSender;
use crate::inproc::{InprocRegistry, InprocSendError};
use crate::signed_extras::{BesideEnvelope, SignedKindExtras};
#[cfg(target_arch = "wasm32")]
use crate::tokio;
#[cfg(not(target_arch = "wasm32"))]
use crate::transport::codec::{EnvelopeFrame, RawFrameCodec, ReceivedFrame, decode_envelope_frame};
use crate::transport::{PeerAddr, TransportError};
use crate::trust::{TrustEntry, TrustError, TrustStore, TrustedPeersView};
use crate::types::{Envelope, MessageKind};
use meerkat_core::comms::{
    GeneratedCommsTrustAuthoritySourceKind, PeerId, PeerMessageMember, SendTaintOverride,
    SenderContentTaint, TrustedPeerDescriptor,
};
// The wake ask is made over a socket, which wasm32 has none of.
#[cfg(not(target_arch = "wasm32"))]
use meerkat_core::comms::{PeerWakeAsk, SUPERVISOR_BRIDGE_INTENT};

type TrustSourceSet = std::collections::BTreeSet<GeneratedCommsTrustAuthoritySourceKind>;
type PeerIdSet = std::collections::BTreeSet<PeerId>;
type TrustSourceMap = std::collections::BTreeMap<PeerId, TrustSourceSet>;
type TrustDescriptorMap = std::collections::BTreeMap<
    PeerId,
    std::collections::BTreeMap<GeneratedCommsTrustAuthoritySourceKind, TrustEntry>,
>;

/// Test-only checkpoint of one removal: it is told whether the removal found
/// another source's descriptor for the peer.
#[cfg(all(test, not(target_arch = "wasm32")))]
type TrustRemovalCheckpoint = Box<dyn FnMut(bool)>;

#[cfg(all(test, not(target_arch = "wasm32")))]
thread_local! {
    /// The calling thread's checkpoint for its next
    /// [`Router::remove_trusted_peer_for_source`]. The removal runs it once,
    /// after it has read the peer's remaining source descriptors and
    /// immediately before it writes the union trust row, while it holds its
    /// source guards. A thread that armed nothing is unaffected, and nothing
    /// outside test builds has the slot.
    static TRUST_REMOVAL_CHECKPOINT: std::cell::RefCell<Option<TrustRemovalCheckpoint>> =
        const { std::cell::RefCell::new(None) };
}

/// Run and disarm the calling thread's removal checkpoint, if it armed one.
#[cfg(all(test, not(target_arch = "wasm32")))]
fn run_trust_removal_checkpoint(remaining_source: bool) {
    let checkpoint = TRUST_REMOVAL_CHECKPOINT.with(|slot| slot.borrow_mut().take());
    if let Some(mut checkpoint) = checkpoint {
        checkpoint(remaining_source);
    }
}

/// Derive the canonical [`PeerId`] for a signing [`crate::identity::PubKey`].
///
/// Thin wrapper over [`crate::identity::PubKey::to_peer_id`] — kept for
/// callers that prefer the free-function form. The UUIDv5 namespace lives
/// with [`crate::identity::PubKey`] so it travels with the type being
/// hashed.
pub fn peer_id_from_pubkey(pubkey: &crate::identity::PubKey) -> PeerId {
    pubkey.to_peer_id()
}

pub const DEFAULT_ACK_TIMEOUT_SECS: u64 = 30;
pub const DEFAULT_MAX_MESSAGE_BYTES: u32 = crate::transport::MAX_PAYLOAD_SIZE;
#[cfg(not(target_arch = "wasm32"))]
const DECLARED_REPLY_OPERATION_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CommsConfig {
    pub ack_timeout_secs: u64,
    pub max_message_bytes: u32,
}

impl Default for CommsConfig {
    fn default() -> Self {
        Self {
            ack_timeout_secs: DEFAULT_ACK_TIMEOUT_SECS,
            max_message_bytes: DEFAULT_MAX_MESSAGE_BYTES,
        }
    }
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SendError {
    #[error(transparent)]
    PeerFile(#[from] meerkat_core::comms::PeerFileRefusal),
    /// The destination [`PeerId`] does not resolve to any trusted-peer
    /// entry. Carries the typed [`PeerId`] so callers can distinguish it
    /// from a display-name mismatch.
    #[error("Peer not found: {0}")]
    PeerNotFound(PeerId),
    #[error("Peer offline (no ack received)")]
    PeerOffline,
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    /// The peer admitted the transport layer but rejected our envelope at
    /// its ingress admission gate. Semantically distinct from `PeerOffline`
    /// — transport worked, policy refused. Carries the typed `DropReason`
    /// so callers can render e.g. `untrusted_sender` rather than masquerade
    /// as "peer unreachable".
    #[error("Peer dropped envelope at admission: {reason:?}")]
    AdmissionDropped { reason: crate::inbox::DropReason },
    /// Transport completed and the receiver durably resolved the exact
    /// envelope as rejected. This is terminal, not an ambiguous/offline send.
    #[error("Peer durably rejected envelope {envelope_id}")]
    DurableAdmissionRejected { envelope_id: Uuid },
    /// The in-process receiver ADMITTED the envelope to its ingress queue, but
    /// no drain committed the claim within `ack_timeout_secs`. The envelope was
    /// neither dropped nor confirmed: a later drain may still commit it.
    ///
    /// Deliberately distinct from [`Self::PeerOffline`] (the peer is present
    /// and took the item) and from [`Self::AdmissionDropped`] (admission
    /// refused it). Callers must treat it as ambiguous and reconcile against
    /// durable work truth rather than assume either outcome.
    #[error(
        "In-process delivery of envelope {envelope_id} unconfirmed after {}s (admitted, not drained)",
        park_bound.as_secs_f64()
    )]
    InprocDeliveryUnconfirmed {
        envelope_id: Uuid,
        park_bound: Duration,
    },
    /// The destination is a seated member that had no live route, and the
    /// wake the send needed was refused or did not finish within
    /// `ack_timeout_secs`. Not delivered: the envelope never left the
    /// sender's send future, so a retry cannot duplicate it. Distinct from
    /// [`Self::PeerNotFound`] (not a member) and from
    /// [`Self::InprocDeliveryUnconfirmed`] (handed off, unconfirmed).
    #[error("Peer wake refused for envelope {envelope_id}: {refusal}")]
    PeerWakeRefused {
        envelope_id: Uuid,
        refusal: meerkat_core::comms::PeerWakeRefusal,
    },
    /// The envelope is larger than one frame of the stream transport to the
    /// peer. It is judged before any connection: nothing was sent, and the
    /// same envelope is refused again. Not [`Self::Io`] or
    /// [`Self::Transport`], which a caller reads as a delivery that may have
    /// happened or as a peer that cannot be reached.
    #[error("Message too large: {actual_bytes} bytes (max {limit_bytes})")]
    MessageTooLarge {
        limit_bytes: u64,
        actual_bytes: u64,
        largest_attachment: Option<meerkat_core::comms::InlineAttachmentSize>,
    },
}

/// The bytes `envelope` takes as one frame of the stream transport: its CBOR
/// encoding, which the codec writes whole behind its length prefix. `None`
/// when the envelope does not encode; the codec then reports that.
#[cfg(not(target_arch = "wasm32"))]
fn stream_frame_bytes(envelope: &Envelope) -> Option<u64> {
    struct Count(u64);
    impl std::io::Write for Count {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .saturating_add(u64::try_from(buf.len()).unwrap_or(u64::MAX));
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    ciborium::into_writer(envelope, &mut count).ok()?;
    Some(count.0)
}

/// The bytes the frame of a send takes as it is written behind its length
/// prefix: the marked frame's own bytes when there is one (the codec writes
/// them as they are), else the envelope's encoding.
#[cfg(not(target_arch = "wasm32"))]
fn written_frame_bytes(envelope: &Envelope, marked_frame: Option<&EnvelopeFrame>) -> Option<u64> {
    match marked_frame {
        Some(frame) => Some(u64::try_from(frame.raw.len()).unwrap_or(u64::MAX)),
        None => stream_frame_bytes(envelope),
    }
}

/// The largest attachment `kind` carries inline: the media type its sender
/// named and the bytes of its encoded form.
#[cfg(not(target_arch = "wasm32"))]
fn largest_inline_attachment(
    kind: &MessageKind,
) -> Option<meerkat_core::comms::InlineAttachmentSize> {
    use meerkat_core::types::{ContentBlock, ImageData, VideoData};
    let blocks = match kind {
        MessageKind::Message { blocks, .. }
        | MessageKind::IncarnationFencedMessage { blocks, .. }
        | MessageKind::Request { blocks, .. }
        | MessageKind::Response { blocks, .. } => blocks.as_deref()?,
        MessageKind::Lifecycle { .. } | MessageKind::Ack { .. } => return None,
    };
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Image {
                media_type,
                data: ImageData::Inline { data },
            }
            | ContentBlock::Video {
                media_type,
                data: VideoData::Inline { data },
                ..
            } => Some((media_type, data.len())),
            _ => None,
        })
        .max_by_key(|(_, bytes)| *bytes)
        .map(|(media_type, bytes)| {
            meerkat_core::comms::InlineAttachmentSize::new(
                media_type.clone(),
                u64::try_from(bytes).unwrap_or(u64::MAX),
            )
        })
}

/// Outcome of a successful router send.
///
/// Carries the strongest delivery fact the transport can truthfully prove:
/// the receiver's signed durable terminal resolution on stream transports,
/// the same terminal resolution on the wait-based inproc lane, or only a
/// queued transport write for Ack itself.
#[derive(Debug, Clone, Copy)]
pub struct SendOutcome {
    pub envelope_id: Uuid,
    pub delivery: meerkat_core::comms::PeerDeliveryOutcome,
}

/// A one-shot callback endpoint for responses to peers outside the trust
/// store.
///
/// A supervisor-bridge responder may need to deliver a typed `Rejected` reply
/// to an authenticated sender it has never trusted. When that request carries
/// an admissible callback capability, the responder stages it bound to the
/// AUTHENTICATED ingress signer key:
///
/// * `pubkey` MUST be the verified envelope signer from the ingress fact,
///   never a payload-claimed identity — the reply is addressed to the key
///   that proved itself, so a spoofed payload identity cannot redirect the
///   response to a third party's key.
/// * On the correlated signed-request path, `address` is reconstructed from
///   the kernel-observed TCP source IP plus the signed declared port. The
///   sender-selected host is never retained. Legacy uncorrelated callers may
///   use only machine-authorized stored endpoint truth, never the current
///   untrusted request payload.
///
/// Entries are consumed on first use and ONLY for [`MessageKind::Response`]
/// envelopes — this is a reply channel, not a general send capability. The
/// legacy uncorrelated path is consulted only when trust resolution misses;
/// an exact correlated route may override a stale trusted address for its one
/// matching response.
#[derive(Debug, Clone)]
pub struct DeclaredReplyEndpoint {
    /// Authenticated signer key of the request being answered.
    pub pubkey: crate::identity::PubKey,
    /// Callback-only reply address, e.g. `tcp://observed-source:port`.
    pub address: String,
}

/// A declared reply endpoint is staged only under `dest`'s own signing key.
/// The router addresses a Response sent through the endpoint to that key, so
/// a key that derives another peer id would carry a response meant for `dest`
/// to that other peer.
///
/// # Errors
/// [`meerkat_core::comms::SendError::Validation`] when `signer` does not
/// derive `dest`.
pub(crate) fn validate_declared_reply_signer(
    dest: PeerId,
    signer: &crate::identity::PubKey,
) -> Result<(), meerkat_core::comms::SendError> {
    let signer_peer_id = signer.to_peer_id();
    if signer_peer_id != dest {
        return Err(meerkat_core::comms::SendError::Validation(format!(
            "declared reply signer derives peer id {signer_peer_id}, not destination {dest}"
        )));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn declared_reply_timeout_error(address: &str) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        format!(
            "declared reply endpoint operation timed out after {}s: {address}",
            DECLARED_REPLY_OPERATION_TIMEOUT.as_secs()
        ),
    )
}

#[cfg(not(target_arch = "wasm32"))]
async fn run_declared_reply_with_timeout<T, F>(address: &str, operation: F) -> Result<T, SendError>
where
    F: std::future::Future<Output = Result<T, SendError>>,
{
    tokio::time::timeout(DECLARED_REPLY_OPERATION_TIMEOUT, operation)
        .await
        .map_err(|_| SendError::Io(declared_reply_timeout_error(address)))?
}

/// Run one socket send to its end, inside the bound of its route.
///
/// A send has one wait, whatever it is waiting for: its dial, its frame
/// write and its wait for the acknowledgement run under it together.
///
/// * A sender-declared callback gets the short callback-only deadline: an
///   untrusted address can never impose a long connect, write or
///   acknowledgement wait on the responder. It ends as a timed-out I/O
///   error.
/// * A durable trusted route gets the send budget, `send_budget`: the
///   router's `ack_timeout_secs`, the budget the in-process lane gives a
///   send. A send still in flight when it ends has no acknowledgement and
///   ends as such a send always did, [`SendError::PeerOffline`]. For a dial
///   that never completed nothing was sent; a frame that was being written,
///   or was written and not yet acknowledged, the receiver may hold. Before
///   this bound the dial and the frame write of a trusted route had none of
///   their own and waited as long as the operating system lets a connect or
///   a write wait, which for a host that does not answer is minutes.
///
/// A dial that is refused ends the operation at once, having used none of
/// the budget: whatever a send does after a refusal starts with a whole
/// wait of its own.
///
/// A budget of zero is not a wait of no length. A router configured with
/// `ack_timeout_secs` 0 waits for no acknowledgement, and its sends are
/// dialled and written as they were before the budget, with no bound: a
/// wait of no length would end every such send at its dial, before
/// anything was sent.
#[cfg(not(target_arch = "wasm32"))]
async fn run_socket_route_operation<T, F>(
    address: &str,
    is_declared_reply: bool,
    send_budget: Duration,
    operation: F,
) -> Result<T, SendError>
where
    F: std::future::Future<Output = Result<T, SendError>>,
{
    if is_declared_reply {
        run_declared_reply_with_timeout(address, operation).await
    } else if send_budget.is_zero() {
        operation.await
    } else {
        match tokio::time::timeout(send_budget, operation).await {
            Ok(result) => result,
            Err(_) => Err(SendError::PeerOffline),
        }
    }
}

#[inline]
fn map_inproc_send_error(err: InprocSendError, dest: PeerId, envelope_id: Uuid) -> SendError {
    match err {
        // Only a key with neither a live nor a wake route: not a member.
        InprocSendError::PeerNotFound(_) => SendError::PeerNotFound(dest),
        InprocSendError::InboxClosed | InprocSendError::InboxFull => SendError::PeerOffline,
        // Preserve the typed ingress-drop reason all the way through to
        // REST/RPC/MCP payloads. Do NOT collapse into `PeerOffline` — the
        // transport worked, the receiver's admission policy rejected us.
        InprocSendError::IngressDropped(reason) => SendError::AdmissionDropped { reason },
        // A seated member whose wake was refused: typed, never "not found".
        InprocSendError::WakeRefused(refusal) => SendError::PeerWakeRefused {
            envelope_id,
            refusal,
        },
    }
}

/// What came back for an envelope handed over on a socket.
#[cfg(not(target_arch = "wasm32"))]
enum HandOver {
    /// The peer's acknowledgement of it; for a kind that takes none, the
    /// write itself.
    Acknowledged(SendOutcome),
    /// A frame that is not its acknowledgement.
    AnsweredOtherwise,
    /// Nothing: the stream ended, failed or stayed silent for the wait.
    Unanswered,
}

/// Whether one send ever held a connection to its peer.
///
/// A send over a socket dials the peer's address, writes its frame and waits
/// for the acknowledgement. The frame is written only to a connection a dial
/// of that address returned. So while no dial has returned one, no byte of
/// the envelope can have left this process, whatever ended the send: an
/// address that is never dialled, a dial that failed, or the send's wait
/// ending while the dial was still waiting. Once a connection was made the
/// frame may have been written, and a send that ends without its
/// acknowledgement may have been delivered.
///
/// A send handed over in process is marked as connected before the
/// hand-over, so that nothing is concluded from this about it.
#[derive(Debug, Default)]
pub(crate) struct ConnectionOfASend {
    made: std::sync::atomic::AtomicBool,
}

impl ConnectionOfASend {
    /// A dial of the peer's address returned a connection, or the send is
    /// about to be handed over in process.
    fn made(&self) {
        self.made.store(true, std::sync::atomic::Ordering::Release);
    }

    /// Whether this send ever held a connection to its peer.
    pub(crate) fn was_made(&self) -> bool {
        self.made.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub struct Router {
    keypair: Arc<Keypair>,
    /// Single source of truth for trusted peers, keyed by canonical
    /// [`PeerId`]. Shared internally by the Router, CommsRuntime, and
    /// IngressClassificationContext. Uses `parking_lot::RwLock` so ingress
    /// classification can read synchronously, but the mutable lock is not
    /// exposed outside this crate.
    trusted_peers: Arc<RwLock<TrustStore>>,
    /// Mechanical projection of which generated source currently owns each
    /// trust row. Admission uses the union; generated removals are scoped to
    /// the source that authorized them.
    trusted_peer_sources: Arc<RwLock<TrustSourceMap>>,
    /// Source-owned descriptors for generated trust rows. The public
    /// `trusted_peers` set remains the send/admission union, but source-scoped
    /// snapshots read this map so one generated owner cannot rewrite another
    /// owner's descriptor projection.
    trusted_peer_descriptors_by_source: Arc<RwLock<TrustDescriptorMap>>,
    /// Source-attributed directory visibility for private (control-plane)
    /// trust edges. A peer is private iff some generated source authorized it
    /// privately. This is the single visibility authority: `is_private`,
    /// `is_private_peer_id`, and directory resolution derive from it, so
    /// rebuilding the Router from the generated trust-authority snapshot
    /// reproduces identical `comms.peers` visibility with no separate flat
    /// side-map to repopulate. Private peers are still admitted AND
    /// send-resolvable, but `resolve_peer_directory()` filters them out of the
    /// `comms.peers` REST/RPC/MCP surface (e.g. the supervisor bridge in
    /// session-backed mob members).
    private_peer_sources: Arc<RwLock<TrustSourceMap>>,
    /// Host-owned outbound content-taint declaration. Stamped onto every
    /// content-bearing envelope at the single outbound choke point
    /// ([`Router::send_with_id`]) unless a per-send override says otherwise.
    /// Host-set config, not machine state: installed via
    /// [`Router::set_outbound_content_taint`].
    outbound_content_taint: RwLock<Option<SenderContentTaint>>,
    /// The blob store of the runtime that sends through this router, where
    /// a send tool reads what a message attaches. Host-set, not machine
    /// state: installed with the runtime's own blob store
    /// (`Router::set_attachment_blob_store`).
    attachment_blob_store: RwLock<Option<Arc<dyn meerkat_core::BlobStore>>>,
    /// Legacy uncorrelated one-shot reply endpoints for responses to peers the
    /// trust store does not know (see [`DeclaredReplyEndpoint`]). Only
    /// machine-authorized stored endpoint truth may enter this map. It grants
    /// no admission or general sendability and is consumed by the first
    /// [`MessageKind::Response`] send to that peer id.
    staged_reply_endpoints: RwLock<std::collections::BTreeMap<PeerId, DeclaredReplyEndpoint>>,
    /// Authenticated one-shot reply endpoints keyed by the exact destination
    /// identity and request correlation id. Unlike the legacy uncorrelated
    /// staging map above, an exact correlated endpoint overrides a durable
    /// trusted route for that one Response only. This lets a peer rotate its
    /// socket endpoint without granting a general routing capability or
    /// misrouting concurrent responses for the same identity.
    staged_correlated_reply_endpoints:
        RwLock<std::collections::BTreeMap<(PeerId, Uuid), DeclaredReplyEndpoint>>,
    /// The wake contact of a trusted peer, by the peer's id: where the one
    /// ask goes when nothing listens at that peer's own address (see
    /// [`Router::set_peer_wake_contact`]). Host-set routing data for that
    /// ask alone: a contact is no trusted peer of this router, so it gains
    /// no admission, and nothing else is sent to it.
    peer_wake_contacts: RwLock<std::collections::BTreeMap<PeerId, TrustedPeerDescriptor>>,
    config: CommsConfig,
    require_peer_auth: bool,
    inbox_sender: InboxSender,
    inproc_namespace: Option<String>,
}

impl Router {
    /// Construct a router with an empty live trust projection.
    ///
    /// Live trust rows are installed only by generated machine/composition
    /// mutation authority.
    pub fn new(
        keypair: Keypair,
        config: CommsConfig,
        inbox_sender: InboxSender,
        require_peer_auth: bool,
    ) -> Self {
        Self::with_shared_peers(
            keypair,
            Arc::new(RwLock::new(TrustStore::new())),
            config,
            inbox_sender,
            require_peer_auth,
        )
    }

    pub(crate) fn with_shared_peers(
        keypair: Keypair,
        trusted_peers: Arc<RwLock<TrustStore>>,
        config: CommsConfig,
        inbox_sender: InboxSender,
        require_peer_auth: bool,
    ) -> Self {
        *trusted_peers.write() = TrustStore::new();
        Self {
            keypair: Arc::new(keypair),
            trusted_peers,
            trusted_peer_sources: Arc::new(RwLock::new(std::collections::BTreeMap::new())),
            trusted_peer_descriptors_by_source: Arc::new(RwLock::new(
                std::collections::BTreeMap::new(),
            )),
            private_peer_sources: Arc::new(RwLock::new(std::collections::BTreeMap::new())),
            outbound_content_taint: RwLock::new(None),
            attachment_blob_store: RwLock::new(None),
            staged_reply_endpoints: RwLock::new(std::collections::BTreeMap::new()),
            staged_correlated_reply_endpoints: RwLock::new(std::collections::BTreeMap::new()),
            peer_wake_contacts: RwLock::new(std::collections::BTreeMap::new()),
            config,
            require_peer_auth,
            inbox_sender,
            inproc_namespace: None,
        }
    }

    /// Record the wake contact of the trusted peer `peer`, or clear it with
    /// `None`.
    ///
    /// A peer that is a member of a mob in another process listens at its own
    /// address only while it is built. Its mob gives the peers it wired to
    /// that member a wake contact: the mob's own always-served identity. A
    /// send that finds nothing listening at `peer`'s address then asks the
    /// contact once to make the member ready and hands the same envelope,
    /// with the same id, to `peer`'s address again (see
    /// [`PeerWakeAsk`]). The contact is
    /// not a trusted peer of this router and does not become one: the ask
    /// is the one thing this router sends it, signed like any envelope, and
    /// a message the contact signs gains no admission here. Without a
    /// contact a send to an address where nothing listens fails as before.
    ///
    /// The record is this router's alone and lasts as long as it does: its
    /// host sets it again on a router that is built again, and clears it
    /// when the peer's edge ends.
    pub fn set_peer_wake_contact(&self, peer: PeerId, contact: Option<TrustedPeerDescriptor>) {
        let mut contacts = self.peer_wake_contacts.write();
        match contact {
            Some(contact) => {
                contacts.insert(peer, contact);
            }
            None => {
                contacts.remove(&peer);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn peer_wake_contact(&self, peer: &PeerId) -> Option<TrustedPeerDescriptor> {
        self.peer_wake_contacts.read().get(peer).cloned()
    }

    /// Install (or clear) the host-owned outbound content-taint declaration.
    ///
    /// `Some(taint)` stamps every subsequent content-bearing send with the
    /// declaration; `None` sends no declaration. Per-send overrides on the
    /// comms command surface take precedence via [`SendTaintOverride`].
    pub fn set_outbound_content_taint(&self, taint: Option<SenderContentTaint>) {
        *self.outbound_content_taint.write() = taint;
    }

    /// The currently-installed host-owned outbound content-taint declaration.
    pub fn outbound_content_taint(&self) -> Option<SenderContentTaint> {
        *self.outbound_content_taint.read()
    }

    /// Install the blob store of the runtime that sends through this
    /// router: the store a send tool reads what a message attaches from.
    pub(crate) fn set_attachment_blob_store(&self, blob_store: Arc<dyn meerkat_core::BlobStore>) {
        *self.attachment_blob_store.write() = Some(blob_store);
    }

    pub(crate) fn set_peer_file_access(
        &self,
        access: Arc<dyn meerkat_core::comms::PeerFileAccess>,
    ) {
        self.inbox_sender().set_peer_file_access(access);
    }

    /// The blob store a send tool reads what a message attaches from, when
    /// the sending runtime has one.
    pub(crate) fn attachment_blob_store(&self) -> Option<Arc<dyn meerkat_core::BlobStore>> {
        self.attachment_blob_store.read().clone()
    }

    /// The most bytes one frame of this router's stream transport carries:
    /// the limit the codec applies to its sends.
    #[cfg(not(target_arch = "wasm32"))]
    fn frame_limit_bytes(&self) -> u64 {
        u64::from(
            self.config
                .max_message_bytes
                .min(crate::transport::MAX_PAYLOAD_SIZE),
        )
    }

    /// The most bytes one message to `dest` carries: one frame, for a peer
    /// this router reaches over a socket. `None` for a peer of this process,
    /// which is handed its message without a frame, and for a peer this
    /// router holds no trusted route to, where a send answers for itself.
    pub(crate) fn one_message_bound(&self, dest: &PeerId) -> Option<u64> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let peer = self.trusted_peer_by_peer_id(dest)?;
            match PeerAddr::parse(&peer.address.to_string()).ok()? {
                PeerAddr::Inproc(_) => None,
                PeerAddr::Uds(_) | PeerAddr::Tcp(_) => Some(self.frame_limit_bytes()),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = dest;
            None
        }
    }

    /// Returns `true` if the peer is currently marked private.
    pub fn is_private(&self, pubkey: &crate::identity::PubKey) -> bool {
        self.is_private_peer_id(&peer_id_from_pubkey(pubkey))
    }

    /// Snapshot of the peer IDs that are currently directory-private, derived
    /// from the source-attributed `private_peer_sources` authority (a peer is
    /// private iff some generated source authorized it privately).
    pub(crate) fn private_peer_ids(&self) -> PeerIdSet {
        self.private_peer_sources
            .read()
            .iter()
            .filter(|(_, sources)| !sources.is_empty())
            .map(|(peer_id, _)| *peer_id)
            .collect()
    }

    pub(crate) fn has_trust_source(
        &self,
        peer_id: &PeerId,
        source_kind: GeneratedCommsTrustAuthoritySourceKind,
    ) -> bool {
        self.trusted_peer_sources
            .read()
            .get(peer_id)
            .is_some_and(|sources| sources.contains(&source_kind))
    }

    pub(crate) fn trusted_peers_for_source(
        &self,
        source_kind: GeneratedCommsTrustAuthoritySourceKind,
    ) -> Vec<(PeerId, TrustEntry)> {
        self.trusted_peer_descriptors_by_source
            .read()
            .iter()
            .filter_map(|(peer_id, descriptors)| {
                descriptors
                    .get(&source_kind)
                    .cloned()
                    .map(|peer| (*peer_id, peer))
            })
            .collect()
    }

    /// Scope in-process routing to a namespace.
    pub fn with_inproc_namespace(mut self, namespace: Option<String>) -> Self {
        self.inproc_namespace = namespace;
        self
    }

    pub fn keypair_arc(&self) -> Arc<Keypair> {
        self.keypair.clone()
    }

    pub fn trusted_peers_view(&self) -> TrustedPeersView {
        TrustedPeersView::new(self.trusted_peers.clone())
    }

    pub fn trusted_peers_snapshot(&self) -> TrustStore {
        self.trusted_peers.read().clone()
    }
    pub fn inbox_sender(&self) -> &InboxSender {
        &self.inbox_sender
    }

    pub fn has_peers(&self) -> bool {
        self.trusted_peers.read().has_peers()
    }

    /// Apply a generated trust-projection add to the router's mechanical
    /// trust store. Semantic trust authority lives at the machine seam that
    /// called into `CommsRuntime::apply_trust_mutation`.
    pub(crate) fn add_trusted_peer_for_source(
        &self,
        entry: TrustEntry,
        source_kind: GeneratedCommsTrustAuthoritySourceKind,
        private: bool,
    ) -> Result<bool, TrustError> {
        let peer_id = entry.peer_id;
        let mut trusted_peer_sources = self.trusted_peer_sources.write();
        let mut descriptors_by_source = self.trusted_peer_descriptors_by_source.write();
        let mut private_peer_sources = self.private_peer_sources.write();

        if let Some(existing) = descriptors_by_source
            .get(&peer_id)
            .and_then(|descriptors| descriptors.get(&source_kind))
        {
            let source_private = private_peer_sources
                .get(&peer_id)
                .is_some_and(|sources| sources.contains(&source_kind));
            // Trust material is the routing identity (pubkey + address);
            // `name` and discovery `meta` are display-only (a peer-only
            // member's name is derived heuristically per projection source —
            // an inproc address embeds the comms name, a non-inproc address
            // falls back to a synthetic backend-peer label — so it can differ
            // for one peer). Only a divergent pubkey or address is a genuine
            // re-add of different routing material.
            let same_routing_material =
                existing.pubkey == entry.pubkey && existing.address == entry.address;
            if same_routing_material && source_private == private {
                return Ok(false);
            }
            return Err(TrustError::ConflictingGeneratedTrustSource {
                peer_id,
                source_kind,
            });
        }
        if trusted_peer_sources
            .get(&peer_id)
            .is_some_and(|sources| sources.contains(&source_kind))
        {
            return Err(TrustError::ConflictingGeneratedTrustSource {
                peer_id,
                source_kind,
            });
        }

        self.trusted_peers.write().upsert(entry.clone())?;
        descriptors_by_source
            .entry(peer_id)
            .or_default()
            .insert(source_kind, entry);
        let created = trusted_peer_sources
            .entry(peer_id)
            .or_default()
            .insert(source_kind);
        if private {
            private_peer_sources
                .entry(peer_id)
                .or_default()
                .insert(source_kind);
        }
        Ok(created)
    }

    /// Apply a generated trust-projection removal to the router's mechanical
    /// trust store. Semantic trust authority lives at the machine seam that
    /// called into `CommsRuntime::apply_trust_mutation`.
    pub(crate) fn remove_trusted_peer_for_source(
        &self,
        peer_id: &PeerId,
        source_kind: GeneratedCommsTrustAuthoritySourceKind,
    ) -> bool {
        // The same three write guards as `add_trusted_peer_for_source`, in the
        // same order, held to the end. The read of the peer's remaining
        // sources and the write of the union row are one step, so two
        // removals, or a removal and an add, of one peer never interleave.
        let mut sources = self.trusted_peer_sources.write();
        let mut descriptors_by_source = self.trusted_peer_descriptors_by_source.write();
        let mut private_sources = self.private_peer_sources.write();

        let Some(peer_sources) = sources.get_mut(peer_id) else {
            return false;
        };
        if !peer_sources.remove(&source_kind) {
            return false;
        }
        if peer_sources.is_empty() {
            sources.remove(peer_id);
        }
        let Some(descriptors) = descriptors_by_source.get_mut(peer_id) else {
            return false;
        };
        descriptors.remove(&source_kind);
        let remaining_descriptor = descriptors.values().next().cloned();
        if descriptors.is_empty() {
            descriptors_by_source.remove(peer_id);
        }
        if let Some(peer_sources) = private_sources.get_mut(peer_id) {
            peer_sources.remove(&source_kind);
            if peer_sources.is_empty() {
                private_sources.remove(peer_id);
            }
        }
        if let Some(peer) = remaining_descriptor {
            #[cfg(all(test, not(target_arch = "wasm32")))]
            run_trust_removal_checkpoint(true);
            // Another generated source still owns this trust row; the union
            // projection becomes that source's descriptor.
            return self.trusted_peers.write().upsert(peer).is_ok();
        }
        // The guards are held: read the held map, never lock it again.
        if sources.contains_key(peer_id) {
            return true;
        }
        #[cfg(all(test, not(target_arch = "wasm32")))]
        run_trust_removal_checkpoint(false);
        if self.trusted_peers.write().remove(peer_id).is_none() {
            return false;
        }
        private_sources.remove(peer_id);
        true
    }

    /// Directory-private iff some generated source authorized the peer
    /// privately. Derived from the source-attributed `private_peer_sources`
    /// authority — there is no separate flat side-map to consult.
    pub(crate) fn is_private_peer_id(&self, peer_id: &PeerId) -> bool {
        self.private_peer_sources
            .read()
            .get(peer_id)
            .is_some_and(|sources| !sources.is_empty())
    }

    fn trusted_peer_by_peer_id(&self, peer_id: &PeerId) -> Option<TrustEntry> {
        self.trusted_peers.read().get(peer_id).cloned()
    }

    /// Stage a one-shot [`DeclaredReplyEndpoint`] for `dest`.
    ///
    /// Restaging the same peer id replaces the prior machine-authorized repair
    /// endpoint. Raw Request metadata and decoded payload/sender addresses
    /// must never call this legacy uncorrelated seam. Trust-store entries
    /// always win at send time; a staged entry for a peer that is (or later
    /// becomes) trusted is simply never consulted.
    ///
    /// # Errors
    /// [`meerkat_core::comms::SendError::Validation`], with nothing staged,
    /// when the endpoint's key does not derive `dest`.
    pub fn stage_reply_endpoint(
        &self,
        dest: PeerId,
        endpoint: DeclaredReplyEndpoint,
    ) -> Result<(), meerkat_core::comms::SendError> {
        validate_declared_reply_signer(dest, &endpoint.pubkey)?;
        self.restage_reply_endpoint(dest, endpoint);
        Ok(())
    }

    /// Put back the endpoint a failed send took from the stage. It passed
    /// [`validate_declared_reply_signer`] when it was staged.
    fn restage_reply_endpoint(&self, dest: PeerId, endpoint: DeclaredReplyEndpoint) {
        self.staged_reply_endpoints.write().insert(dest, endpoint);
    }

    fn take_staged_reply_endpoint(&self, dest: &PeerId) -> Option<DeclaredReplyEndpoint> {
        self.staged_reply_endpoints.write().remove(dest)
    }

    /// Stage a one-shot endpoint for the exact `(dest, in_reply_to)` Response.
    ///
    /// Restaging the same correlation replaces only that entry. Other
    /// correlations for the same peer remain independent, which is required
    /// when requests overlap during a socket rotation.
    pub(crate) fn stage_correlated_reply_endpoint(
        &self,
        dest: PeerId,
        in_reply_to: Uuid,
        endpoint: DeclaredReplyEndpoint,
    ) {
        self.staged_correlated_reply_endpoints
            .write()
            .insert((dest, in_reply_to), endpoint);
    }

    fn take_staged_correlated_reply_endpoint(
        &self,
        dest: &PeerId,
        in_reply_to: Uuid,
    ) -> Option<DeclaredReplyEndpoint> {
        self.staged_correlated_reply_endpoints
            .write()
            .remove(&(*dest, in_reply_to))
    }

    /// Idempotently remove one exact correlated endpoint without sending.
    /// Returns whether an entry existed so focused callers/tests can observe
    /// cleanup while the cross-crate capability keeps idempotent `Ok(())`
    /// semantics.
    pub(crate) fn unstage_correlated_reply_endpoint(
        &self,
        dest: PeerId,
        in_reply_to: Uuid,
    ) -> bool {
        self.staged_correlated_reply_endpoints
            .write()
            .remove(&(dest, in_reply_to))
            .is_some()
    }

    /// Remove every staged callback for a terminal interaction correlation.
    ///
    /// The machine cleanup effect carries the correlation but not the remote
    /// destination, so cleanup must match the second key component across
    /// peers. The map is bounded by active inbound requests and this path runs
    /// only at interaction termination.
    pub(crate) fn unstage_correlated_reply_endpoints_for_interaction(
        &self,
        in_reply_to: Uuid,
    ) -> usize {
        let mut endpoints = self.staged_correlated_reply_endpoints.write();
        let before = endpoints.len();
        endpoints.retain(|(_, correlation), _| *correlation != in_reply_to);
        before - endpoints.len()
    }

    /// Refuses a send whose frame is larger than one frame of the stream
    /// transport, by the limit the codec applies to this router's sends. A
    /// socket send asks this before it connects, so the refusal is the
    /// send's own answer and nothing was sent; the in-process lane has no
    /// frame and does not ask.
    ///
    /// The frame is judged as it is written: `marked_frame`, when the
    /// envelope carries signed entries beside its typed kind (the delivery
    /// marks of a peer message), else the envelope's own encoding. A marked
    /// message is judged with its marks. The refusal's `largest_attachment`
    /// is the largest inline image or video of the kind; the attachments a
    /// mark names are descriptions and are never reported there.
    #[cfg(not(target_arch = "wasm32"))]
    fn fits_one_frame(
        &self,
        envelope: &Envelope,
        marked_frame: Option<&EnvelopeFrame>,
    ) -> Result<(), SendError> {
        let limit_bytes = self.frame_limit_bytes();
        match written_frame_bytes(envelope, marked_frame) {
            Some(actual_bytes) if actual_bytes > limit_bytes => Err(SendError::MessageTooLarge {
                limit_bytes,
                actual_bytes,
                largest_attachment: largest_inline_attachment(&envelope.kind),
            }),
            _ => Ok(()),
        }
    }

    /// Send one frame and, for a kind that is acknowledged, wait for its
    /// acknowledgement. `took` receives the marks a verified
    /// acknowledgement says its sender took; an acknowledgement that names
    /// none, or one of a peer whose signature is not checked, leaves it
    /// empty.
    #[cfg(not(target_arch = "wasm32"))]
    async fn send_on_stream<S>(
        &self,
        stream: &mut S,
        frame: EnvelopeFrame,
        wait_for_ack: bool,
        took: &mut Option<Vec<PeerMessageMember>>,
    ) -> Result<SendOutcome, SendError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        match self
            .hand_over_on_stream(stream, frame, wait_for_ack, took)
            .await?
        {
            HandOver::Acknowledged(outcome) => Ok(outcome),
            HandOver::Unanswered | HandOver::AnsweredOtherwise => Err(SendError::PeerOffline),
        }
    }

    /// Write `frame` on `stream` and say what came back for it: its
    /// acknowledgement, another frame, or nothing at all (the stream ended,
    /// failed or stayed silent for the acknowledgement wait). `took` is
    /// written as [`Self::send_on_stream`] says, and only by a verified
    /// acknowledgement of this frame.
    #[cfg(not(target_arch = "wasm32"))]
    async fn hand_over_on_stream<S>(
        &self,
        stream: &mut S,
        frame: EnvelopeFrame,
        wait_for_ack: bool,
        took: &mut Option<Vec<PeerMessageMember>>,
    ) -> Result<HandOver, SendError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let sent_id = frame.envelope.id;
        let sent_to = frame.envelope.to;

        let mut framed = Framed::new(stream, RawFrameCodec::new(self.config.max_message_bytes));
        framed.send(frame).await?;
        if wait_for_ack {
            match tokio::time::timeout(
                Duration::from_secs(self.config.ack_timeout_secs),
                framed.next(),
            )
            .await
            {
                Ok(Some(Ok(raw))) => {
                    let frame = if self.require_peer_auth {
                        // The answer is checked before it is decoded: its
                        // signature, that it comes from the peer the frame
                        // was sent to, and that it is addressed to this
                        // identity (prevents misrouted/injected ACKs).
                        let Ok(received) = ReceivedFrame::read(raw) else {
                            return Ok(HandOver::Unanswered);
                        };
                        let Some(header) = received.envelope_header() else {
                            return Ok(HandOver::Unanswered);
                        };
                        let Some(verified) = received.verify_envelope(header) else {
                            return Ok(HandOver::AnsweredOtherwise);
                        };
                        let header = verified.header();
                        if header.from != sent_to || header.to != self.keypair.public_key() {
                            return Ok(HandOver::AnsweredOtherwise);
                        }
                        let Ok(frame) = verified.decode() else {
                            return Ok(HandOver::Unanswered);
                        };
                        frame
                    } else {
                        let Ok(frame) = decode_envelope_frame(raw) else {
                            return Ok(HandOver::Unanswered);
                        };
                        // Verify ACK is addressed to us (prevents misrouted/injected ACKs)
                        if frame.envelope.to != self.keypair.public_key() {
                            return Ok(HandOver::AnsweredOtherwise);
                        }
                        frame
                    };
                    // Validate ACK: kind and in_reply_to
                    if let MessageKind::Ack { in_reply_to } = frame.envelope.kind {
                        if in_reply_to != sent_id {
                            return Ok(HandOver::AnsweredOtherwise);
                        }
                        // Read after the checks above: only a verified
                        // acknowledgement of this send names what was taken.
                        if self.require_peer_auth {
                            *took = SignedKindExtras::of_received(&frame).took;
                        }
                        Ok(HandOver::Acknowledged(SendOutcome {
                            envelope_id: sent_id,
                            delivery: meerkat_core::comms::PeerDeliveryOutcome::Acked,
                        }))
                    } else {
                        Ok(HandOver::AnsweredOtherwise)
                    }
                }
                _ => Ok(HandOver::Unanswered),
            }
        } else {
            // Ack itself is the only non-acknowledged kind, preventing an
            // acknowledgement loop.
            Ok(HandOver::Acknowledged(SendOutcome {
                envelope_id: sent_id,
                delivery: meerkat_core::comms::PeerDeliveryOutcome::Queued,
            }))
        }
    }

    /// Deliver an inproc envelope, honoring namespace isolation when it has
    /// been opted into.
    ///
    /// `CoreCommsConfig.inproc_namespace` is the namespace-isolation OPT-IN.
    /// When it is configured (`Some(ns)`) the namespace is the delivery
    /// authority: the destination is resolved exactly once, *inside* that
    /// namespace, and that resolution is the delivery target — or we fail
    /// closed with [`SendError::PeerNotFound`] rather than crossing namespaces
    /// (#242 — no cross-namespace delivery). Resolution is not re-derived from
    /// the global registry after the namespace check (a second any-namespace
    /// lookup would open a re-registration window where delivery crosses the
    /// boundary the check just enforced). When it is NOT configured (`None`)
    /// no isolation was promised, so none is imposed — the legacy
    /// any-namespace resolution stands, failing closed on ambiguity. Coercing
    /// an absent namespace to a synthetic `""` namespace here would wrongly
    /// partition default-namespace peers that legitimately share a process
    /// (e.g. an in-process mob member and its runtime bridge), so the typed
    /// `None` is respected as "unconstrained", not as a distinct namespace.
    async fn send_inproc_in_namespace(
        &self,
        peer: &TrustEntry,
        envelope: Envelope,
        dest: PeerId,
        beside: BesideEnvelope,
    ) -> Result<SendOutcome, SendError> {
        let registry = InprocRegistry::global();
        let envelope_id = envelope.id;
        // ONE bound, one meaning, both transports: the stream lane already caps
        // how long a sender waits on the receiver at `ack_timeout_secs`
        // (`send_on_stream`). The in-process lane waits on the receiver's drain
        // instead of on an ack frame, but it is the same question - how long
        // may our liveness depend on the peer - so it reuses the same knob
        // rather than inventing a second timeout constant. It is also the
        // bound on a wake the recipient needs first: one budget for the whole
        // send, so the sender sees `wake_timed_out` (nothing handed off) or an
        // unconfirmed delivery (handed off), whichever its budget reaches.
        let park_bound = Duration::from_secs(self.config.ack_timeout_secs);
        let delivery = match self.inproc_namespace.as_deref() {
            Some(namespace) => registry
                .send_to_pubkey_in_namespace_with_id_wait(
                    namespace,
                    &self.keypair,
                    &peer.pubkey,
                    envelope.id,
                    envelope.kind,
                    self.require_peer_auth,
                    park_bound,
                    beside,
                )
                .await
                .map_err(|err| map_inproc_send_error(err, dest, envelope_id))?,
            None => registry
                .send_to_pubkey_any_namespace_with_id_wait(
                    &self.keypair,
                    &peer.pubkey,
                    envelope.id,
                    envelope.kind,
                    self.require_peer_auth,
                    park_bound,
                    beside,
                )
                .await
                .map_err(|err| map_inproc_send_error(err, dest, envelope_id))?,
        };
        let resolved = match delivery.outcome {
            crate::inproc::InprocDeliveryOutcome::FileRefused(reason) => return Err(reason.into()),
            crate::inproc::InprocDeliveryOutcome::Resolved(outcome) => outcome,
            // Admitted, never drained inside the bound. Not a success: the
            // receiver may still commit it, so the caller gets the ambiguous
            // fact and reconciles rather than being told "delivered".
            crate::inproc::InprocDeliveryOutcome::Unconfirmed { park_bound } => {
                return Err(SendError::InprocDeliveryUnconfirmed {
                    envelope_id: delivery.envelope_id,
                    park_bound,
                });
            }
        };
        let outcome = match resolved {
            crate::inbox::IngressDeliveryOutcome::DurablyResolved(
                meerkat_core::interaction::PeerIngressTerminalOutcomeKind::Rejected,
            ) => {
                return Err(SendError::DurableAdmissionRejected {
                    envelope_id: delivery.envelope_id,
                });
            }
            crate::inbox::IngressDeliveryOutcome::DurablyResolved(outcome) => {
                meerkat_core::comms::PeerDeliveryOutcome::DurablyResolved { outcome }
            }
            crate::inbox::IngressDeliveryOutcome::VolatileHandedOff => {
                meerkat_core::comms::PeerDeliveryOutcome::VolatileHandedOff
            }
            crate::inbox::IngressDeliveryOutcome::Queued => {
                meerkat_core::comms::PeerDeliveryOutcome::Queued
            }
            crate::inbox::IngressDeliveryOutcome::Dropped { .. } => {
                unreachable!("inproc delivery maps typed drops to errors")
            }
        };
        Ok(SendOutcome {
            envelope_id: delivery.envelope_id,
            delivery: outcome,
        })
    }

    /// Canonical send: routing identity is a [`PeerId`], never a `PeerName`.
    ///
    /// Wave-B V5: `PeerName` is display metadata; it is not safe as a routing
    /// key (duplicate names are legal). Callers that hold only a name must
    /// resolve it to a `PeerId` via [`crate::trust::TrustStore::resolve_name`]
    /// at the boundary and handle the typed
    /// [`TrustResolveError::Ambiguous`](crate::trust::TrustResolveError::Ambiguous)
    /// case explicitly — the router will not guess.
    ///
    /// This raw transport is outside the runtime's guarantee that a response
    /// goes only to the request's requester: a Response sent here is not
    /// checked against it, as one sent through `CommsRuntime::send` is.
    pub async fn send(&self, dest: PeerId, kind: MessageKind) -> Result<SendOutcome, SendError> {
        self.send_with_id(dest, Uuid::new_v4(), kind, None).await
    }

    /// Canonical send with a caller-supplied envelope id.
    ///
    /// Used by the correlated request/response path, which reserves a
    /// stream key before the envelope goes out so replies can correlate
    /// via `in_reply_to` without an extra local id map.
    ///
    /// `content_taint` is the per-send tri-state taint override: `None`
    /// inherits the runtime-level declaration installed via
    /// [`Router::set_outbound_content_taint`]; `Undeclared` strips the
    /// declaration; `Declare(taint)` stamps exactly `taint`. The resolved
    /// declaration is stamped here — the single outbound choke point — onto
    /// content-bearing kinds, INSIDE the signed region, before signing.
    ///
    /// The returned [`SendOutcome`] carries the strongest typed delivery fact
    /// proved by the selected transport. Meerkat peer transports require a
    /// signed durable-resolution fact for runtime-bound peer input. Response
    /// retains its legacy queued/no-ack semantics.
    ///
    /// Like [`Router::send`], this raw transport is outside the runtime's
    /// guarantee that a response goes only to the request's requester.
    pub async fn send_with_id(
        &self,
        dest: PeerId,
        envelope_id: Uuid,
        kind: MessageKind,
        content_taint: Option<SendTaintOverride>,
    ) -> Result<SendOutcome, SendError> {
        self.send_with_id_and_origin(dest, envelope_id, kind, content_taint, None)
            .await
    }

    /// [`Self::send_with_id`] for governed work: an in-process delivery also
    /// carries `governed_origin`, the process-local origin of the work it was
    /// sent under, to the receiver's queue unchanged. A delivery over a
    /// socket carries none: the origin is never serialized.
    pub(crate) async fn send_with_id_and_origin(
        &self,
        dest: PeerId,
        envelope_id: Uuid,
        kind: MessageKind,
        content_taint: Option<SendTaintOverride>,
        governed_origin: Option<meerkat_core::GovernedSendOrigin>,
    ) -> Result<SendOutcome, SendError> {
        self.send_with_extras(
            dest,
            envelope_id,
            kind,
            content_taint,
            governed_origin,
            SignedKindExtras::default(),
        )
        .await
        .map(|(outcome, _took)| outcome)
    }

    /// [`Self::send_with_id_and_origin`] for an envelope whose kind carries
    /// signed entries beside its typed members: the delivery marks of a peer
    /// message ([`SignedKindExtras`]). Over a socket they are signed and
    /// written with the kind; in process they ride beside the envelope to
    /// the receiver's queue. With the outcome it returns the marks the
    /// receiver took: named by its verified acknowledgement over a socket,
    /// and the marks sent for a delivery made in process. Extras that do not
    /// ride `kind` refuse the send; it is never made without them.
    pub(crate) async fn send_with_extras(
        &self,
        dest: PeerId,
        envelope_id: Uuid,
        kind: MessageKind,
        content_taint: Option<SendTaintOverride>,
        governed_origin: Option<meerkat_core::GovernedSendOrigin>,
        extras: SignedKindExtras,
    ) -> Result<(SendOutcome, Option<Vec<PeerMessageMember>>), SendError> {
        self.send_with_extras_observed(
            dest,
            envelope_id,
            kind,
            content_taint,
            governed_origin,
            extras,
            &ConnectionOfASend::default(),
        )
        .await
    }

    /// [`Self::send_with_extras`], marking on `connection` whether the send
    /// ever held a connection to the peer. A send that failed with it
    /// unmarked sent nothing: no byte of the envelope left this process. The
    /// errors are the ones [`Self::send_with_extras`] answers, unchanged.
    #[allow(
        clippy::too_many_arguments,
        reason = "the send's own arguments, and the one place its caller reads whether a connection was made"
    )]
    pub(crate) async fn send_with_extras_observed(
        &self,
        dest: PeerId,
        envelope_id: Uuid,
        kind: MessageKind,
        content_taint: Option<SendTaintOverride>,
        governed_origin: Option<meerkat_core::GovernedSendOrigin>,
        extras: SignedKindExtras,
        connection: &ConnectionOfASend,
    ) -> Result<(SendOutcome, Option<Vec<PeerMessageMember>>), SendError> {
        if !extras.fits(&kind) {
            return Err(SendError::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "delivery marks are carried by a peer message only",
            )));
        }
        // An exact correlated endpoint is the authority for precisely one
        // Response and therefore takes precedence over a potentially stale
        // durable route. For every other send, durable trust remains the
        // authority; the legacy uncorrelated endpoint is consulted only when
        // trust misses, preserving its existing trust-store-wins contract.
        enum ResolvedDest {
            Trusted(TrustEntry),
            Declared(DeclaredReplyEndpoint),
        }
        let correlated = match &kind {
            MessageKind::Response { in_reply_to, .. } => {
                self.take_staged_correlated_reply_endpoint(&dest, *in_reply_to)
            }
            _ => None,
        };
        let used_correlated_endpoint = correlated.is_some();
        let response_correlation = match &kind {
            MessageKind::Response { in_reply_to, .. } => Some(*in_reply_to),
            _ => None,
        };
        let dest_entry = match correlated {
            Some(endpoint) => ResolvedDest::Declared(endpoint),
            None => match self.trusted_peer_by_peer_id(&dest) {
                Some(peer) => ResolvedDest::Trusted(peer),
                None => {
                    let staged = if matches!(kind, MessageKind::Response { .. }) {
                        self.take_staged_reply_endpoint(&dest)
                    } else {
                        None
                    };
                    match staged {
                        Some(endpoint) => ResolvedDest::Declared(endpoint),
                        None => return Err(SendError::PeerNotFound(dest)),
                    }
                }
            },
        };
        let (addr, to_pubkey) = match &dest_entry {
            ResolvedDest::Trusted(peer) => {
                (PeerAddr::parse(&peer.address.to_string())?, peer.pubkey)
            }
            ResolvedDest::Declared(endpoint) => {
                (PeerAddr::parse(&endpoint.address)?, endpoint.pubkey)
            }
        };
        // All marked sends (including native API calls) cross this point.
        // An older socket receiver can acknowledge text while silently
        // ignoring marks. Require a live local file host and the in-process
        // queue until the wire has an explicit pre-dispatch capability.
        let file_host = if let Some(files) = &extras.marks.files {
            use meerkat_core::comms::{PeerFileRefusal, check_peer_files, resolve_peer_file};
            use meerkat_core::types::HandlingMode;
            check_peer_files(files, extras.marks.attachments.as_ref().map_or(0, Vec::len))?;
            if !matches!(
                kind,
                MessageKind::Message {
                    handling_mode: Some(HandlingMode::Queue),
                    ..
                } | MessageKind::IncarnationFencedMessage {
                    handling_mode: Some(HandlingMode::Queue),
                    ..
                }
            ) {
                return Err(PeerFileRefusal::Invalid.into());
            }
            if !matches!(addr, PeerAddr::Inproc(_)) || to_pubkey.to_peer_id() != dest {
                return Err(PeerFileRefusal::Unsupported.into());
            }
            let host = self
                .inbox_sender()
                .peer_file_access()
                .ok_or(PeerFileRefusal::Unsupported)?;
            let sender = self.keypair.public_key().to_peer_id();
            for file in files {
                resolve_peer_file(host.as_ref(), &sender, &dest, file).await?;
            }
            Some(Arc::downgrade(&host))
        } else {
            None
        };
        let used_declared_endpoint = match &dest_entry {
            ResolvedDest::Declared(endpoint) => Some(endpoint.clone()),
            ResolvedDest::Trusted(_) => None,
        };
        let resolved_taint = match content_taint {
            // Absent override = inherit. A declaration the caller already
            // constructed INTO the kind wins over the runtime-level
            // declaration — the stamping choke point must never silently
            // degrade an explicit Some(..) to the unset runtime default.
            None => kind
                .content_taint()
                .or_else(|| self.outbound_content_taint()),
            Some(SendTaintOverride::Declare(taint)) => Some(taint),
            Some(SendTaintOverride::Undeclared) => None,
        };
        let kind = kind.with_content_taint(resolved_taint);
        let mut envelope = Envelope {
            id: envelope_id,
            from: self.keypair.public_key(),
            to: to_pubkey,
            kind,
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        if self.require_peer_auth {
            envelope.sign(&self.keypair);
        }
        // An envelope with signed entries beside its typed kind is signed
        // and written with them. One without is the released envelope, sent
        // by the released path.
        #[cfg(not(target_arch = "wasm32"))]
        let marked_frame = if extras.is_empty() {
            None
        } else {
            Some(
                extras
                    .frame(
                        envelope.clone(),
                        self.require_peer_auth.then_some(&self.keypair),
                    )
                    .ok_or_else(|| {
                        SendError::Transport(TransportError::Cbor(
                            "the delivery marks of this message could not be written".to_string(),
                        ))
                    })?,
            )
        };
        let sent_in_process = matches!(addr, PeerAddr::Inproc(_));
        // Only a socket send hears an acknowledgement that can name marks.
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut took = None;

        // A trusted peer with a wake contact: keep the signed frame (the
        // envelope with whatever signed entries it is written with), so
        // that it can be handed over again unchanged once the contact was
        // asked (see `ask_wake_contact_and_redial`).
        #[cfg(not(target_arch = "wasm32"))]
        let wake_redial = match &dest_entry {
            ResolvedDest::Trusted(_) if wake_contact_applies(&envelope.kind) => {
                self.peer_wake_contact(&dest).map(|contact| {
                    let frame = match &marked_frame {
                        Some(frame) => frame.clone(),
                        None => EnvelopeFrame::from_envelope(envelope.clone()),
                    };
                    (contact, frame)
                })
            }
            _ => None,
        };

        #[cfg(not(target_arch = "wasm32"))]
        let result = {
            let wait_for_ack = should_wait_for_ack(&envelope.kind);
            let is_declared_reply = matches!(&dest_entry, ResolvedDest::Declared(_));
            // One budget for the whole send on a trusted route: the dial,
            // the frame write and the wait for the acknowledgement.
            let send_budget = Duration::from_secs(self.config.ack_timeout_secs);
            match addr {
                #[cfg(unix)]
                PeerAddr::Uds(path) => {
                    let display = path.display().to_string();
                    run_socket_route_operation(&display, is_declared_reply, send_budget, async {
                        self.fits_one_frame(&envelope, marked_frame.as_ref())?;
                        let mut stream = UnixStream::connect(&path).await?;
                        connection.made();
                        let frame = match marked_frame {
                            Some(frame) => frame,
                            None => EnvelopeFrame::from_envelope(envelope),
                        };
                        self.send_on_stream(&mut stream, frame, wait_for_ack, &mut took)
                            .await
                    })
                    .await
                }
                #[cfg(not(unix))]
                PeerAddr::Uds(_path) => Err(std::io::Error::new(
                    ErrorKind::Unsupported,
                    "unix domain sockets are not supported on this platform",
                )
                .into()),
                PeerAddr::Tcp(addr_str) => {
                    run_socket_route_operation(&addr_str, is_declared_reply, send_budget, async {
                        self.fits_one_frame(&envelope, marked_frame.as_ref())?;
                        let mut stream = TcpStream::connect(&addr_str).await?;
                        connection.made();
                        let frame = match marked_frame {
                            Some(frame) => frame,
                            None => EnvelopeFrame::from_envelope(envelope),
                        };
                        self.send_on_stream(&mut stream, frame, wait_for_ack, &mut took)
                            .await
                    })
                    .await
                }
                PeerAddr::Inproc(_) => match &dest_entry {
                    ResolvedDest::Trusted(peer) => {
                        // Handed over in process: nothing is concluded from
                        // the absence of a connection.
                        connection.made();
                        self.send_inproc_in_namespace(
                            peer,
                            envelope,
                            dest,
                            BesideEnvelope {
                                governed_origin,
                                marks: extras.marks.clone(),
                                file_host,
                            },
                        )
                        .await
                    }
                    ResolvedDest::Declared(_) => {
                        Err(SendError::Transport(TransportError::InvalidAddress(
                            "declared reply endpoints must be socket addresses (tcp:// or uds://)"
                                .to_string(),
                        )))
                    }
                },
            }
        };

        // Nothing listened at the peer's own address (the connect was
        // refused, so nothing was handed over): its wake contact is asked.
        #[cfg(not(target_arch = "wasm32"))]
        let result = match (result, wake_redial) {
            (Err(SendError::Io(refused)), Some((contact, frame)))
                if refused.kind() == std::io::ErrorKind::ConnectionRefused =>
            {
                self.ask_wake_contact_and_redial(
                    dest, contact, frame, refused, &mut took, connection,
                )
                .await
            }
            (result, _) => result,
        };

        #[cfg(target_arch = "wasm32")]
        let result = {
            match addr {
                PeerAddr::Tcp(_) => Err(SendError::Transport(TransportError::InvalidAddress(
                    "TCP transport is not available on wasm32".to_string(),
                ))),
                PeerAddr::Inproc(_) => match &dest_entry {
                    ResolvedDest::Trusted(peer) => {
                        // Handed over in process: nothing is concluded from
                        // the absence of a connection.
                        connection.made();
                        self.send_inproc_in_namespace(
                            peer,
                            envelope,
                            dest,
                            BesideEnvelope {
                                governed_origin,
                                marks: extras.marks.clone(),
                                file_host,
                            },
                        )
                        .await
                    }
                    ResolvedDest::Declared(_) => {
                        Err(SendError::Transport(TransportError::InvalidAddress(
                            "declared reply endpoints must be socket addresses (tcp:// or uds://)"
                                .to_string(),
                        )))
                    }
                },
            }
        };

        // A response that was too large was not sent: its one-shot reply
        // endpoint stays staged, as after a transport failure, so a smaller
        // response can still go out.
        if matches!(
            &result,
            Err(SendError::PeerOffline
                | SendError::Transport(_)
                | SendError::Io(_)
                | SendError::MessageTooLarge { .. })
        ) && let Some(endpoint) = used_declared_endpoint
        {
            if used_correlated_endpoint {
                if let Some(in_reply_to) = response_correlation {
                    self.stage_correlated_reply_endpoint(dest, in_reply_to, endpoint);
                }
            } else {
                self.restage_reply_endpoint(dest, endpoint);
            }
        }

        // A delivery made in process hears no acknowledgement frame: the
        // receiver's queue took the marks with the envelope, so the marks
        // sent are the marks taken.
        let took = match &result {
            Ok(_) if sent_in_process => PeerMessageMember::taken(&extras.marks),
            _ => took,
        };
        result.map(|outcome| (outcome, took))
    }

    /// Ask the trusted peer `dest` what became of the input this router's
    /// identity sent it as `asked_envelope_id` (the id that send returned).
    ///
    /// A read over the route a send to `dest` takes: in process, the peer's
    /// live route answers; over a socket, one question is written (signed
    /// where this router requires peer auth, as an envelope is) and one
    /// signed answer read on the same connection, each a frame of
    /// its own type beside the envelope (it is no message and has no
    /// [`MessageKind`]; a peer that reads only envelopes cannot decode it
    /// and closes the connection). Over a socket the question has the
    /// budget a send has (`ack_timeout_secs`), over its dial, its frame and
    /// its wait for the answer together; in process the peer is waited for
    /// no longer than that. A budget of zero keeps a socket's dial and
    /// frame write without a bound, as it does for a send, and waits no
    /// time for the answer: an answer that is not there at once is not
    /// waited for. Nothing is delivered to the peer's agent and no member
    /// is woken.
    ///
    /// `Ok(Some(status))`: the peer holds the input. `Ok(None)`: it holds no
    /// input of this identity under that id. `Err`: it did not answer;
    /// `PeerNotReachable` when `dest` is not a trusted peer now or has no
    /// live or reachable route (a dial that did not complete within the
    /// budget reached nobody), `PeerCannotAnswer` when it was reached and
    /// serves no such read or did not answer in time.
    pub async fn ask_send_status(
        &self,
        dest: PeerId,
        asked_envelope_id: Uuid,
    ) -> Result<Option<meerkat_core::ReceivedPeerInputStatus>, meerkat_core::PeerSendUnanswered>
    {
        use crate::types::SendStatusAnswer;
        use meerkat_core::PeerSendUnanswered;

        let Some(peer) = self.trusted_peer_by_peer_id(&dest) else {
            return Err(PeerSendUnanswered::PeerNotReachable);
        };
        let Ok(addr) = PeerAddr::parse(&peer.address.to_string()) else {
            return Err(PeerSendUnanswered::PeerNotReachable);
        };
        let answer = match addr {
            // Bounded like a send: an in-process receiver whose runtime does
            // not answer within the ack timeout was reached and did not
            // answer.
            PeerAddr::Inproc(_) => tokio::time::timeout(
                Duration::from_secs(self.config.ack_timeout_secs),
                InprocRegistry::global().ask_send_status(
                    self.inproc_namespace.as_deref(),
                    &self.keypair,
                    &peer.pubkey,
                    asked_envelope_id,
                    self.require_peer_auth,
                ),
            )
            .await
            .map_err(|_| PeerSendUnanswered::PeerCannotAnswer)?
            .ok_or(PeerSendUnanswered::PeerNotReachable)?,
            #[cfg(all(unix, not(target_arch = "wasm32")))]
            PeerAddr::Uds(path) => {
                self.ask_send_status_over_a_dial(
                    UnixStream::connect(&path),
                    peer.pubkey,
                    asked_envelope_id,
                )
                .await?
            }
            #[cfg(not(target_arch = "wasm32"))]
            PeerAddr::Tcp(addr_str) => {
                self.ask_send_status_over_a_dial(
                    TcpStream::connect(&addr_str),
                    peer.pubkey,
                    asked_envelope_id,
                )
                .await?
            }
            // A route this build has no transport for.
            #[allow(unreachable_patterns)]
            _ => return Err(PeerSendUnanswered::PeerNotReachable),
        };
        match answer {
            SendStatusAnswer::Known { status } => Ok(Some(status)),
            SendStatusAnswer::NotKnown => Ok(None),
            SendStatusAnswer::CannotAnswer => Err(PeerSendUnanswered::PeerCannotAnswer),
        }
    }

    /// One status question over a socket, inside the send budget
    /// (`ack_timeout_secs`), the one wait a send on a trusted route has: the
    /// dial, the question's frame and the wait for the answer run under it
    /// together. A dial that did not complete within it reached nobody
    /// (`PeerNotReachable`); a peer that was reached and did not answer in
    /// what is left of it is `PeerCannotAnswer`. A budget of zero keeps the
    /// dial and the frame write without a bound, as it does for a send.
    #[cfg(not(target_arch = "wasm32"))]
    async fn ask_send_status_over_a_dial<S, D>(
        &self,
        dial: D,
        to_pubkey: crate::identity::PubKey,
        asked_envelope_id: Uuid,
    ) -> Result<crate::types::SendStatusAnswer, meerkat_core::PeerSendUnanswered>
    where
        D: std::future::Future<Output = std::io::Result<S>>,
        S: AsyncRead + AsyncWrite + Unpin,
    {
        use meerkat_core::PeerSendUnanswered;

        let budget = Duration::from_secs(self.config.ack_timeout_secs);
        if budget.is_zero() {
            let stream = dial
                .await
                .map_err(|_| PeerSendUnanswered::PeerNotReachable)?;
            return self
                .ask_send_status_on_stream(stream, to_pubkey, asked_envelope_id)
                .await;
        }
        let deadline = tokio::time::Instant::now() + budget;
        let stream = match tokio::time::timeout_at(deadline, dial).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(_)) | Err(_) => return Err(PeerSendUnanswered::PeerNotReachable),
        };
        match tokio::time::timeout_at(
            deadline,
            self.ask_send_status_on_stream(stream, to_pubkey, asked_envelope_id),
        )
        .await
        {
            Ok(answer) => answer,
            Err(_) => Err(PeerSendUnanswered::PeerCannotAnswer),
        }
    }

    /// Write one signed send status question to `stream` and read its
    /// answer, each as a frame of the read's own type.
    ///
    /// The answer is taken only when it names this question, comes from the
    /// peer the question was sent to and is addressed to this identity (and
    /// is signed, under peer auth): the checks an ack gets. A connection
    /// that closes without such a frame is a peer that was reached and did
    /// not answer: a release that reads only envelopes fails the question's
    /// frame there, and so does a peer that does not answer this identity.
    #[cfg(not(target_arch = "wasm32"))]
    async fn ask_send_status_on_stream<S>(
        &self,
        mut stream: S,
        to_pubkey: crate::identity::PubKey,
        asked_envelope_id: Uuid,
    ) -> Result<crate::types::SendStatusAnswer, meerkat_core::PeerSendUnanswered>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        use crate::transport::send_status_frame::{
            SendStatusBody, SendStatusFrame, UncheckedFrame, VerifiedSendStatus,
            decode_unchecked_frame,
        };
        use meerkat_core::PeerSendUnanswered;

        let body = SendStatusBody::Query {
            envelope_id: asked_envelope_id,
        };
        let question = if self.require_peer_auth {
            SendStatusFrame::signed(&self.keypair, to_pubkey, body)
        } else {
            SendStatusFrame::unsigned(self.keypair.public_key(), to_pubkey, body)
        };
        let question_id = question.id;
        let mut framed = Framed::new(
            &mut stream,
            RawFrameCodec::new(self.config.max_message_bytes),
        );
        framed
            .send(question)
            .await
            .map_err(|_| PeerSendUnanswered::PeerNotReachable)?;
        let raw = match tokio::time::timeout(
            Duration::from_secs(self.config.ack_timeout_secs),
            framed.next(),
        )
        .await
        {
            Ok(Some(Ok(raw))) => raw,
            _ => return Err(PeerSendUnanswered::PeerCannotAnswer),
        };
        let this_identity = self.keypair.public_key();
        let received = if self.require_peer_auth {
            // The answer is checked before it is decoded: it is a status
            // frame, its signature holds, it comes from the peer the
            // question was sent to and it is addressed to this identity.
            let checked = ReceivedFrame::read(raw).ok().and_then(|received| {
                let header = received.send_status_header()?;
                let verified = received.verify_send_status(header)?;
                let header = verified.header();
                (header.from == to_pubkey && header.to == this_identity).then_some(verified)
            });
            match checked.map(VerifiedSendStatus::decode) {
                Some(Ok(frame)) => frame,
                _ => return Err(PeerSendUnanswered::PeerCannotAnswer),
            }
        } else {
            match decode_unchecked_frame(raw) {
                Ok(UncheckedFrame::SendStatus(frame)) if frame.to == this_identity => frame,
                _ => return Err(PeerSendUnanswered::PeerCannotAnswer),
            }
        };
        let SendStatusBody::Answer {
            in_reply_to,
            answer,
        } = received.send_status
        else {
            return Err(PeerSendUnanswered::PeerCannotAnswer);
        };
        if in_reply_to != question_id {
            return Err(PeerSendUnanswered::PeerCannotAnswer);
        }
        Ok(answer)
    }

    /// Nothing listened at the trusted peer `dest`'s own address. Ask its
    /// wake contact once to make it ready, then hand the same signed
    /// frame, with the same envelope id, to `dest`'s address again until
    /// something listens there or the send's wait is used up. `took` is
    /// written by the acknowledgement of a hand-over, as a first send's is.
    ///
    /// The ask is one signed request sent to the contact's own TCP address,
    /// and carries only the peer's id and the envelope's id: the contact's
    /// owner decides from its own state whether this sender may wake that
    /// peer, and answers nothing. The contact is no trusted peer of this
    /// router. A contact that cannot be reached, or does not admit the ask,
    /// leaves the first refusal as the send's answer; so does a peer at
    /// whose address nothing listens within the wait. One ask is made per
    /// send, however often the address is tried afterwards. The ask and
    /// every hand-over run under one deadline, taken at the refusal: the
    /// send's acknowledgement wait.
    ///
    /// A hand-over the peer takes and closes without any answer is made
    /// again, with the same envelope under the same id, until the wait is
    /// used up: a peer that was just made ready can listen a moment before
    /// it holds this sender's trust row again. A frame that is not the
    /// envelope's acknowledgement is an answer, and final. A send whose
    /// hand-overs all stayed unanswered ends as a send without an
    /// acknowledgement does. The receiver admits one input per sender and
    /// envelope id, so handing the envelope over again cannot deliver it
    /// twice.
    ///
    /// `connection` is marked when a dial of the peer's own address returns
    /// a connection, as the first send marks it. The ask goes to the
    /// contact, not to the peer, and marks nothing.
    #[cfg(not(target_arch = "wasm32"))]
    async fn ask_wake_contact_and_redial(
        &self,
        dest: PeerId,
        contact: TrustedPeerDescriptor,
        frame: EnvelopeFrame,
        refused: std::io::Error,
        took: &mut Option<Vec<PeerMessageMember>>,
        connection: &ConnectionOfASend,
    ) -> Result<SendOutcome, SendError> {
        let Ok(params) = serde_json::to_value(PeerWakeAsk::PeerWake {
            recipient: dest,
            envelope_id: frame.envelope.id,
        }) else {
            return Err(SendError::Io(refused));
        };
        let mut ask = Envelope {
            id: Uuid::new_v4(),
            from: self.keypair.public_key(),
            to: crate::identity::PubKey::new(contact.pubkey),
            kind: MessageKind::Request {
                intent: SUPERVISOR_BRIDGE_INTENT.to_string(),
                params,
                blocks: None,
                reply_endpoint: None,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
            },
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        if self.require_peer_auth {
            ask.sign(&self.keypair);
        }
        // A contact is a TCP address; any other form asks nobody.
        let Ok(PeerAddr::Tcp(contact_address)) = PeerAddr::parse(&contact.address.to_string())
        else {
            return Err(SendError::Io(refused));
        };
        // The send's one wait begins here, at the refusal: the ask and
        // every hand-over after it run under this deadline. The contact's
        // address is whatever its recorder gave, so its connect is bounded
        // too.
        let deadline =
            tokio::time::Instant::now() + Duration::from_secs(self.config.ack_timeout_secs);
        let wait_for_ask_ack = should_wait_for_ack(&ask.kind);
        // The ask carries no delivery marks; what its acknowledgement
        // names is not the send's.
        let mut ask_took = None;
        let asked = tokio::time::timeout_at(deadline, async {
            match TcpStream::connect(&contact_address).await {
                Ok(mut stream) => {
                    self.send_on_stream(
                        &mut stream,
                        EnvelopeFrame::from_envelope(ask),
                        wait_for_ask_ack,
                        &mut ask_took,
                    )
                    .await
                }
                Err(error) => Err(SendError::Io(error)),
            }
        })
        .await;
        if !matches!(asked, Ok(Ok(_))) {
            return Err(SendError::Io(refused));
        }

        let wait_for_ack = should_wait_for_ack(&frame.envelope.kind);
        let mut pause = PEER_WAKE_REDIAL_FIRST_PAUSE;
        // Whether a hand-over was taken and closed without an answer. A peer
        // that was just made ready can listen a moment before it holds this
        // sender's trust row again, and closes such a hand-over unanswered.
        let mut unanswered = false;
        while tokio::time::Instant::now() + pause <= deadline {
            tokio::time::sleep(pause).await;
            pause = (pause * 2).min(PEER_WAKE_REDIAL_LONGEST_PAUSE);
            // The address is read again: the peer's trust row is the
            // authority for where it listens now.
            let Some(peer) = self.trusted_peer_by_peer_id(&dest) else {
                break;
            };
            let peer_address = PeerAddr::parse(&peer.address.to_string())?;
            let hand_over = async {
                match peer_address {
                    #[cfg(unix)]
                    PeerAddr::Uds(path) => match UnixStream::connect(&path).await {
                        Ok(mut stream) => {
                            connection.made();
                            self.hand_over_on_stream(
                                &mut stream,
                                frame.clone(),
                                wait_for_ack,
                                &mut *took,
                            )
                            .await
                            .map(Some)
                        }
                        Err(error) => Err(SendError::Io(error)),
                    },
                    #[cfg(not(unix))]
                    PeerAddr::Uds(_path) => Ok(None),
                    PeerAddr::Tcp(address) => match TcpStream::connect(&address).await {
                        Ok(mut stream) => {
                            connection.made();
                            self.hand_over_on_stream(
                                &mut stream,
                                frame.clone(),
                                wait_for_ack,
                                &mut *took,
                            )
                            .await
                            .map(Some)
                        }
                        Err(error) => Err(SendError::Io(error)),
                    },
                    PeerAddr::Inproc(_) => Ok(None),
                }
            };
            // A hand-over still in flight when the wait is used up got no
            // answer within it; its outcome is not known.
            let attempt: Result<Option<HandOver>, SendError> =
                match tokio::time::timeout_at(deadline, hand_over).await {
                    Ok(attempt) => attempt,
                    Err(_) => {
                        unanswered = true;
                        break;
                    }
                };
            match attempt {
                // An address that is no socket address is not redialled.
                Ok(None) => break,
                Ok(Some(HandOver::Acknowledged(outcome))) => return Ok(outcome),
                // An answer that is no acknowledgement is final.
                Ok(Some(HandOver::AnsweredOtherwise)) => return Err(SendError::PeerOffline),
                // The same envelope, under the same id, is handed over
                // again: the receiver admits one input per sender and
                // envelope id.
                Ok(Some(HandOver::Unanswered)) => unanswered = true,
                Err(SendError::Io(error))
                    if error.kind() == std::io::ErrorKind::ConnectionRefused => {}
                Err(other) => return Err(other),
            }
        }
        if unanswered {
            // Handed over and never answered within the wait: the outcome
            // is not known.
            return Err(SendError::PeerOffline);
        }
        Err(SendError::Io(refused))
    }
}

/// The first pause before a send that asked a wake contact tries the peer's
/// own address again, and the longest one; each pause doubles the one before.
#[cfg(not(target_arch = "wasm32"))]
const PEER_WAKE_REDIAL_FIRST_PAUSE: Duration = Duration::from_millis(25);
#[cfg(not(target_arch = "wasm32"))]
const PEER_WAKE_REDIAL_LONGEST_PAUSE: Duration = Duration::from_millis(400);

/// Whether a send of `kind` asks the destination's wake contact when nothing
/// listens there. Only content does: a message, or a request other than a
/// supervisor bridge request (control traffic, and the intent the ask itself
/// is sent under). A lifecycle notice, a response and an ack wake nobody.
#[cfg(not(target_arch = "wasm32"))]
fn wake_contact_applies(kind: &MessageKind) -> bool {
    match kind {
        MessageKind::Message { .. } | MessageKind::IncarnationFencedMessage { .. } => true,
        MessageKind::Request { intent, .. } => intent != SUPERVISOR_BRIDGE_INTENT,
        _ => false,
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn should_wait_for_ack(kind: &MessageKind) -> bool {
    !matches!(kind, MessageKind::Ack { .. } | MessageKind::Response { .. })
}

// Visible in the crate for the one staging the runtime's rows share: an
// address that takes no dial.
#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
pub(crate) mod tests {
    mod answer_order_rows;

    use super::*;
    use crate::identity::PubKey;
    use crate::inbox::Inbox;
    use crate::peer_meta::PeerMeta;
    use crate::transport::codec::TransportCodec;

    fn test_router() -> Router {
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        Router::new(
            Keypair::generate(),
            CommsConfig::default(),
            inbox_sender,
            true,
        )
    }

    /// An acknowledgement that names the marks its sender took is read only
    /// by a router that authenticates its peers: one that does not has an
    /// acknowledged send and no named mark.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn an_acknowledgement_naming_marks_is_read_only_by_a_sender_that_authenticates() {
        for require_peer_auth in [true, false] {
            let router_kp = Keypair::generate();
            let router_pubkey = router_kp.public_key();
            let (_inbox, inbox_sender) = Inbox::new_transport_only();
            let router = Router::new(
                router_kp,
                CommsConfig::default(),
                inbox_sender,
                require_peer_auth,
            );
            let peer_kp = Keypair::generate();
            let peer_pubkey = peer_kp.public_key();
            let mut envelope = Envelope {
                id: Uuid::new_v4(),
                from: router_pubkey,
                to: peer_pubkey,
                kind: MessageKind::Message {
                    objective_id: None,
                    body: "status: all done".to_string(),
                    blocks: None,
                    content_taint: None,
                    handling_mode: None,
                    in_reply_to: None,
                },
                sig: crate::identity::Signature::new([0u8; 64]),
            };
            envelope.sign(&router.keypair);
            let named = Some(vec![PeerMessageMember::Brief]);
            let naming = named.clone();

            let (mut client, server) = tokio::io::duplex(4096);
            let peer_task = tokio::spawn(async move {
                let mut framed =
                    Framed::new(server, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
                let incoming = framed
                    .next()
                    .await
                    .expect("peer receives a frame")
                    .expect("frame decodes");
                let ack = Envelope {
                    id: Uuid::new_v4(),
                    from: peer_pubkey,
                    to: router_pubkey,
                    kind: MessageKind::Ack {
                        in_reply_to: incoming.envelope.id,
                    },
                    sig: crate::identity::Signature::new([0u8; 64]),
                };
                let frame = SignedKindExtras::took(naming)
                    .frame(ack, Some(&peer_kp))
                    .expect("the taken marks ride an acknowledgement");
                framed.send(frame).await.expect("peer sends ack");
            });

            let mut took = None;
            let outcome = router
                .send_on_stream(
                    &mut client,
                    EnvelopeFrame::from_envelope(envelope),
                    true,
                    &mut took,
                )
                .await
                .expect("the send is acknowledged");
            peer_task.await.expect("peer task completes");

            assert_eq!(
                outcome.delivery,
                meerkat_core::comms::PeerDeliveryOutcome::Acked
            );
            assert_eq!(
                took,
                if require_peer_auth { named } else { None },
                "authenticating: {require_peer_auth}"
            );
        }
    }

    /// A send that asked the peer's wake contact hands the same signed frame
    /// over again, with the delivery marks it was written with, and what
    /// the acknowledgement of that hand-over names as taken reaches the
    /// caller as a first send's does. The ask carries no marks, and what
    /// the contact's acknowledgement names is not the send's: the contact
    /// here names a mark on its acknowledgement, and the caller reads the
    /// peer's.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_redial_after_a_wake_ask_hands_the_marked_frame_over_and_reports_what_the_peer_took()
    {
        use meerkat_core::comms::{PeerBrief, PeerBriefTopic, PeerMessageMarks};

        let router_kp = Keypair::generate();
        let router_pubkey = router_kp.public_key();
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let router = Router::new(router_kp, CommsConfig::default(), inbox_sender, true);

        let peer_kp = Keypair::generate();
        let peer_pubkey = peer_kp.public_key();
        let dest = peer_pubkey.to_peer_id();
        let peer_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the peer's listener");
        let peer_address = format!(
            "tcp://{}",
            peer_listener.local_addr().expect("the peer's address")
        );
        router
            .add_trusted_peer_for_source(
                peer("woken", peer_pubkey.0, &peer_address),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");

        let contact_kp = Keypair::generate();
        let contact_pubkey = contact_kp.public_key();
        let contact_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the contact's listener");
        let contact = TrustedPeerDescriptor {
            peer_id: contact_pubkey.to_peer_id(),
            name: meerkat_core::comms::PeerName::new("contact").expect("valid peer name"),
            address: meerkat_core::comms::PeerAddress::parse(format!(
                "tcp://{}",
                contact_listener
                    .local_addr()
                    .expect("the contact's address")
            ))
            .expect("valid peer address"),
            pubkey: contact_pubkey.0,
        };

        let marks = PeerMessageMarks::default().with_brief(PeerBrief::new(
            PeerBriefTopic::parse("status").expect("a topic"),
        ));
        let frame = SignedKindExtras::marks(marks.clone())
            .frame(
                Envelope {
                    id: Uuid::new_v4(),
                    from: router_pubkey,
                    to: peer_pubkey,
                    kind: MessageKind::Message {
                        objective_id: None,
                        body: "to a member that was asleep".to_string(),
                        blocks: None,
                        content_taint: None,
                        handling_mode: None,
                        in_reply_to: None,
                    },
                    sig: crate::identity::Signature::new([0u8; 64]),
                },
                Some(&router.keypair),
            )
            .expect("the marks ride a peer message");
        let sent_id = frame.envelope.id;

        // The contact takes the ask and acknowledges it, naming a mark.
        let contact_task = tokio::spawn(async move {
            let (stream, _) = contact_listener
                .accept()
                .await
                .expect("the ask's connection");
            let mut framed = Framed::new(stream, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            let ask = framed
                .next()
                .await
                .expect("the contact receives a frame")
                .expect("the ask decodes");
            let ack = Envelope {
                id: Uuid::new_v4(),
                from: contact_pubkey,
                to: router_pubkey,
                kind: MessageKind::Ack {
                    in_reply_to: ask.envelope.id,
                },
                sig: crate::identity::Signature::new([0u8; 64]),
            };
            let named = SignedKindExtras::took(Some(vec![PeerMessageMember::Attachments]))
                .frame(ack, Some(&contact_kp))
                .expect("the taken marks ride an acknowledgement");
            framed.send(named).await.expect("the contact acknowledges");
            SignedKindExtras::of_received(&ask).marks
        });
        // The peer takes the hand-over and acknowledges it, naming the brief.
        let peer_task = tokio::spawn(async move {
            let (stream, _) = peer_listener
                .accept()
                .await
                .expect("the hand-over's connection");
            let mut framed = Framed::new(stream, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            let incoming = framed
                .next()
                .await
                .expect("the peer receives a frame")
                .expect("the hand-over decodes");
            let ack = Envelope {
                id: Uuid::new_v4(),
                from: peer_pubkey,
                to: router_pubkey,
                kind: MessageKind::Ack {
                    in_reply_to: incoming.envelope.id,
                },
                sig: crate::identity::Signature::new([0u8; 64]),
            };
            let named = SignedKindExtras::took(Some(vec![PeerMessageMember::Brief]))
                .frame(ack, Some(&peer_kp))
                .expect("the taken marks ride an acknowledgement");
            framed.send(named).await.expect("the peer acknowledges");
            (
                incoming.envelope.id,
                incoming.verify_signature(),
                SignedKindExtras::of_received(&incoming).marks,
            )
        });

        let mut took = None;
        let connection = ConnectionOfASend::default();
        let outcome = tokio::time::timeout(
            Duration::from_secs(20),
            router.ask_wake_contact_and_redial(
                dest,
                contact,
                frame,
                std::io::Error::from(std::io::ErrorKind::ConnectionRefused),
                &mut took,
                &connection,
            ),
        )
        .await
        .expect("the ask and the hand-over end within the row's own wait")
        .expect("the hand-over is acknowledged");
        assert!(
            connection.was_made(),
            "the hand-over that was acknowledged held a connection to the peer"
        );
        let ask_marks = contact_task.await.expect("the contact's task");
        let (handed_id, handed_signed, handed_marks) = peer_task.await.expect("the peer's task");

        assert_eq!(outcome.envelope_id, sent_id);
        assert_eq!(
            outcome.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Acked
        );
        assert_eq!(handed_id, sent_id, "the same envelope id is handed over");
        assert!(
            handed_signed,
            "the frame handed over verifies as its sender signed it"
        );
        assert_eq!(
            handed_marks, marks,
            "the frame handed over carries the marks it was written with"
        );
        assert_eq!(
            ask_marks,
            PeerMessageMarks::default(),
            "the ask carries no marks"
        );
        assert_eq!(
            took,
            Some(vec![PeerMessageMember::Brief]),
            "the caller reads what the peer's acknowledgement names, not the contact's"
        );
    }

    /// The frame a send keeps for the redial is the frame it writes. A
    /// message with delivery marks goes to a trusted peer at whose address
    /// nothing listens and which has a wake contact. The contact takes the
    /// ask; a listener comes up for the peer at a new address and the peer's
    /// trust row is moved to it before the ask is acknowledged. The redial
    /// reads the row and hands the message over there: the peer receives
    /// the same envelope id, a frame that verifies as the sender signed it
    /// and the marks, and the caller of the send reads what the peer's
    /// acknowledgement names as taken.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_marked_send_that_asks_the_wake_contact_redials_with_its_marks() {
        use meerkat_core::comms::{PeerBrief, PeerBriefTopic, PeerMessageMarks};

        let router_kp = Keypair::generate();
        let router_pubkey = router_kp.public_key();
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let router = Arc::new(Router::new(
            router_kp,
            CommsConfig::default(),
            inbox_sender,
            true,
        ));

        let peer_kp = Keypair::generate();
        let peer_pubkey = peer_kp.public_key();
        let dest = peer_pubkey.to_peer_id();
        // An address at which nothing listens: a listener is bound there and
        // dropped before the send.
        let refusing = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("a loopback listener");
            format!("tcp://{}", listener.local_addr().expect("its address"))
        };
        let source = GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection;
        router
            .add_trusted_peer_for_source(peer("asleep", peer_pubkey.0, &refusing), source, false)
            .expect("trust add");

        let contact_kp = Keypair::generate();
        let contact_pubkey = contact_kp.public_key();
        let contact_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("the contact's listener");
        router.set_peer_wake_contact(
            dest,
            Some(TrustedPeerDescriptor {
                peer_id: contact_pubkey.to_peer_id(),
                name: meerkat_core::comms::PeerName::new("contact").expect("valid peer name"),
                address: meerkat_core::comms::PeerAddress::parse(format!(
                    "tcp://{}",
                    contact_listener
                        .local_addr()
                        .expect("the contact's address")
                ))
                .expect("valid peer address"),
                pubkey: contact_pubkey.0,
            }),
        );

        let marks = PeerMessageMarks::default().with_brief(PeerBrief::new(
            PeerBriefTopic::parse("status").expect("a topic"),
        ));
        let envelope_id = Uuid::new_v4();

        let waker = Arc::clone(&router);
        let woken = tokio::spawn(async move {
            let (stream, _) = contact_listener
                .accept()
                .await
                .expect("the ask's connection");
            let mut framed = Framed::new(stream, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            let ask = framed
                .next()
                .await
                .expect("the contact receives a frame")
                .expect("the ask decodes");
            // The peer is made ready before the ask is acknowledged: a
            // listener at a new address, and its trust row moved there.
            let peer_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("the peer's listener");
            let peer_address = format!(
                "tcp://{}",
                peer_listener.local_addr().expect("the peer's address")
            );
            assert!(
                waker.remove_trusted_peer_for_source(&dest, source),
                "the row at the old address goes"
            );
            waker
                .add_trusted_peer_for_source(
                    peer("asleep", peer_pubkey.0, &peer_address),
                    source,
                    false,
                )
                .expect("the row at the new address");
            let mut ack = Envelope {
                id: Uuid::new_v4(),
                from: contact_pubkey,
                to: router_pubkey,
                kind: MessageKind::Ack {
                    in_reply_to: ask.envelope.id,
                },
                sig: crate::identity::Signature::new([0u8; 64]),
            };
            ack.sign(&contact_kp);
            framed
                .send(EnvelopeFrame::from_envelope(ack))
                .await
                .expect("the contact acknowledges");

            // The hand-over at the peer's new address.
            let (stream, _) = peer_listener
                .accept()
                .await
                .expect("the hand-over's connection");
            let mut framed = Framed::new(stream, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            let incoming = framed
                .next()
                .await
                .expect("the peer receives a frame")
                .expect("the hand-over decodes");
            let ack = Envelope {
                id: Uuid::new_v4(),
                from: peer_pubkey,
                to: router_pubkey,
                kind: MessageKind::Ack {
                    in_reply_to: incoming.envelope.id,
                },
                sig: crate::identity::Signature::new([0u8; 64]),
            };
            let named = SignedKindExtras::took(Some(vec![PeerMessageMember::Brief]))
                .frame(ack, Some(&peer_kp))
                .expect("the taken marks ride an acknowledgement");
            framed.send(named).await.expect("the peer acknowledges");
            (
                incoming.envelope.id,
                incoming.verify_signature(),
                SignedKindExtras::of_received(&incoming).marks,
            )
        });

        let (outcome, took) = tokio::time::timeout(
            Duration::from_secs(20),
            router.send_with_extras(
                dest,
                envelope_id,
                MessageKind::Message {
                    objective_id: None,
                    body: "to a member that was asleep".to_string(),
                    blocks: None,
                    content_taint: None,
                    handling_mode: None,
                    in_reply_to: None,
                },
                None,
                None,
                SignedKindExtras::marks(marks.clone()),
            ),
        )
        .await
        .expect("the send ends within the row's own wait")
        .expect("the send is acknowledged after the redial");
        let (handed_id, handed_signed, handed_marks) = woken.await.expect("the woken side's task");

        assert_eq!(outcome.envelope_id, envelope_id);
        assert_eq!(
            outcome.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Acked
        );
        assert_eq!(
            handed_id, envelope_id,
            "the same envelope id is handed over"
        );
        assert!(
            handed_signed,
            "the frame handed over verifies as its sender signed it"
        );
        assert_eq!(
            handed_marks, marks,
            "the redial hands the message over with its marks"
        );
        assert_eq!(
            took,
            Some(vec![PeerMessageMember::Brief]),
            "the caller of the send reads what the peer took"
        );
    }

    #[cfg(feature = "workspace-tests")]
    fn classified_inbox_with_runtime() -> (
        Inbox,
        crate::InboxSender,
        Arc<meerkat_runtime::TestPeerIngressRuntimeFinalizer>,
    ) {
        let (peer_comms_handle, finalizer) =
            meerkat_runtime::test_peer_comms_handle_and_runtime_finalizer();
        let context = Arc::new(crate::classify::IngressClassificationContext {
            require_peer_auth: false,
            trusted_peers: Arc::new(RwLock::new(TrustStore::new())),
            peer_comms_handle: Arc::new(RwLock::new(Some(peer_comms_handle))),
            inproc_namespace: None,
            durable_runtime_consumer: true,
        });
        let (inbox, sender) = Inbox::new_classified(context);
        (inbox, sender, Arc::new(finalizer))
    }

    #[cfg(feature = "workspace-tests")]
    fn spawn_runtime_finalization(
        inbox: Arc<Inbox>,
        finalizer: Arc<meerkat_runtime::TestPeerIngressRuntimeFinalizer>,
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
                .expect("real test MeerkatMachine must durably finalize the router claim")
        })
    }

    fn peer(name: &str, pubkey: [u8; 32], addr: &str) -> TrustEntry {
        let pubkey = PubKey::new(pubkey);
        TrustEntry {
            peer_id: pubkey.to_peer_id(),
            name: meerkat_core::comms::PeerName::new(name).expect("valid peer name"),
            pubkey,
            address: meerkat_core::comms::PeerAddress::parse(addr).expect("valid peer address"),
            meta: PeerMeta::default(),
        }
    }

    /// ROW #268 gate: a socket send reports only the evidence present in the
    /// byte-compatible signed ACK. The receiver delays that ACK until its
    /// message-kind delivery contract completes, but the legacy wire shape
    /// cannot encode an exact durable outcome. Only Ack and Response skip a
    /// receiver acknowledgement and report `Queued`.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn socket_send_reports_verified_legacy_ack_without_exact_outcome() {
        use crate::transport::codec::{EnvelopeFrame, TransportCodec};
        use crate::types::MessageKind;
        use futures::{SinkExt, StreamExt};
        use tokio_util::codec::Framed;

        let router_kp = Keypair::generate();
        let router_pubkey = router_kp.public_key();
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let router = Router::new(router_kp, CommsConfig::default(), inbox_sender, true);

        let peer_kp = Keypair::generate();
        let peer_pubkey = peer_kp.public_key();

        // Outgoing Message envelope addressed to the peer, signed by the router.
        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: router_pubkey,
            to: peer_pubkey,
            kind: MessageKind::Message {
                objective_id: None,
                body: "needs ack".to_string(),
                blocks: None,
                content_taint: None,
                handling_mode: None,
                in_reply_to: None,
            },
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        envelope.sign(&router.keypair);
        let sent_id = envelope.id;

        let (mut client, server) = tokio::io::duplex(4096);

        // Peer side: read the framed message, then reply with a verified ACK.
        let peer_task = tokio::spawn(async move {
            let mut framed = Framed::new(server, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            let incoming = framed
                .next()
                .await
                .expect("peer receives a frame")
                .expect("frame decodes");
            let mut ack = Envelope {
                id: Uuid::new_v4(),
                from: peer_pubkey,
                to: router_pubkey,
                kind: MessageKind::Ack {
                    in_reply_to: incoming.envelope.id,
                },
                sig: crate::identity::Signature::new([0u8; 64]),
            };
            ack.sign(&peer_kp);
            framed
                .send(EnvelopeFrame::from_envelope(ack))
                .await
                .expect("peer sends ack");
        });

        let outcome = router
            .send_on_stream(
                &mut client,
                EnvelopeFrame::from_envelope(envelope),
                true,
                &mut None,
            )
            .await
            .expect("send_on_stream succeeds with a verified ack");
        peer_task.await.expect("peer task completes");

        assert_eq!(outcome.envelope_id, sent_id);
        assert_eq!(
            outcome.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Acked
        );

        let weak_peer_pubkey = Keypair::generate().public_key();
        let mut response = Envelope {
            id: Uuid::new_v4(),
            from: router_pubkey,
            to: weak_peer_pubkey,
            kind: MessageKind::Response {
                objective_id: None,
                content_taint: None,
                in_reply_to: Uuid::new_v4(),
                status: crate::types::Status::Completed,
                result: serde_json::json!({}),
                blocks: None,
                handling_mode: None,
            },
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        response.sign(&router.keypair);
        let (mut weak_client, weak_server) = tokio::io::duplex(4096);
        let weak_peer_task = tokio::spawn(async move {
            let mut framed =
                Framed::new(weak_server, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            framed
                .next()
                .await
                .expect("peer receives Response")
                .expect("Response frame decodes");
        });
        let weak_outcome = router
            .send_on_stream(
                &mut weak_client,
                EnvelopeFrame::from_envelope(response),
                false,
                &mut None,
            )
            .await
            .expect("Response preserves queued/no-ack semantics");
        weak_peer_task.await.expect("weak peer task completes");
        assert_eq!(
            weak_outcome.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Queued
        );

        let (mut client2, _server2) = tokio::io::duplex(4096);
        let mut ack_env = Envelope {
            id: Uuid::new_v4(),
            from: router_pubkey,
            to: peer_pubkey,
            kind: MessageKind::Ack {
                in_reply_to: Uuid::new_v4(),
            },
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        ack_env.sign(&router.keypair);
        let no_ack = router
            .send_on_stream(
                &mut client2,
                EnvelopeFrame::from_envelope(ack_env),
                false,
                &mut None,
            )
            .await
            .expect("Ack send succeeds without an acknowledgement loop");
        assert_eq!(
            no_ack.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Queued
        );
    }

    /// ROW #242 gate: a trusted inproc send from a runtime in namespace A to a
    /// peer registered ONLY in namespace B must NOT be delivered — the
    /// configured `inproc_namespace` is the delivery authority, not a
    /// cross-namespace pubkey lookup.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn inproc_send_does_not_cross_namespace() {
        use crate::classify::test_support;

        // Use the process-global registry, but isolate by unique namespaces and
        // a fresh keypair rather than `clear()` so we never disturb peers other
        // tests registered concurrently (the registry is process-global).
        let registry = InprocRegistry::global();
        let suffix = Uuid::new_v4().simple().to_string();
        let namespace_a = format!("realm-a-{suffix}");
        let namespace_b = format!("realm-b-{suffix}");

        // Receiver lives only in namespace B.
        let receiver_kp = Keypair::generate();
        let receiver_pubkey = receiver_kp.public_key();
        let receiver_pubkey_bytes = *receiver_pubkey.as_bytes();
        let (mut receiver_inbox, receiver_sender) = Inbox::new_classified(
            test_support::classification_context(TrustStore::new(), false),
        );
        registry.register_with_meta_in_namespace(
            &namespace_b,
            "receiver",
            receiver_pubkey,
            receiver_sender,
            PeerMeta::default(),
        );

        // Router is scoped to namespace "realm-a" and trusts the receiver.
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let router = Router::new(
            Keypair::generate(),
            CommsConfig::default(),
            inbox_sender,
            false,
        )
        .with_inproc_namespace(Some(namespace_a.clone()));

        let peer_id = PeerId::from_ed25519_pubkey(&receiver_pubkey_bytes);
        router
            .add_trusted_peer_for_source(
                peer("receiver", receiver_pubkey_bytes, "inproc://receiver"),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");

        // Trusted send resolves the peer (trust is namespace-agnostic) but the
        // delivery authority is the router's namespace ("realm-a"), where the
        // receiver is NOT registered. Must fail closed, not deliver.
        let result = router
            .send(
                peer_id,
                MessageKind::Message {
                    objective_id: None,
                    body: "cross-namespace must not deliver".to_string(),
                    blocks: None,
                    content_taint: None,
                    handling_mode: None,
                    in_reply_to: None,
                },
            )
            .await;
        assert!(
            matches!(result, Err(SendError::PeerNotFound(_))),
            "send to a peer registered only in another namespace must fail closed, got {result:?}"
        );
        assert!(
            receiver_inbox.try_drain_classified().is_empty(),
            "envelope must not be delivered across namespaces"
        );

        // Clean up only our own registration; never `clear()` the shared
        // process-global registry.
        registry.unregister_in_namespace(&namespace_b, &receiver_pubkey);
    }

    /// WIRING, not mechanism: proves the router actually hands
    /// `CommsConfig.ack_timeout_secs` to the in-process lane as its park bound.
    /// The inbox-level tests can pass with any bound plumbed from anywhere;
    /// this one fails if the knob is not the one that governs.
    ///
    /// One bound, one meaning across both transports: the stream lane already
    /// caps its wait on the receiver at `ack_timeout_secs`.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn inproc_send_bounds_the_park_with_ack_timeout_and_reports_unconfirmed() {
        use crate::classify::test_support;

        let registry = InprocRegistry::global();
        let suffix = Uuid::new_v4().simple().to_string();
        let namespace = format!("realm-unconfirmed-{suffix}");

        // Receiver with a classified inbox and NO drain at all.
        let receiver_kp = Keypair::generate();
        let receiver_pubkey = receiver_kp.public_key();
        let receiver_pubkey_bytes = *receiver_pubkey.as_bytes();
        let (receiver_inbox, receiver_sender) = Inbox::new_classified(
            test_support::classification_context(TrustStore::new(), false),
        );
        registry.register_with_meta_in_namespace(
            &namespace,
            "receiver",
            receiver_pubkey,
            receiver_sender,
            PeerMeta::default(),
        );

        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let router = Router::new(
            Keypair::generate(),
            CommsConfig {
                ack_timeout_secs: 1,
                ..CommsConfig::default()
            },
            inbox_sender,
            false,
        )
        .with_inproc_namespace(Some(namespace.clone()));

        let peer_id = PeerId::from_ed25519_pubkey(&receiver_pubkey_bytes);
        router
            .add_trusted_peer_for_source(
                peer("receiver", receiver_pubkey_bytes, "inproc://receiver"),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");

        let started = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(20),
            router.send(
                peer_id,
                MessageKind::Message {
                    objective_id: None,
                    body: "nobody drains this inbox".to_string(),
                    blocks: None,
                    content_taint: None,
                    handling_mode: None,
                    in_reply_to: None,
                },
            ),
        )
        .await
        .expect("an undrained in-process receiver must not park the sender forever");
        let elapsed = started.elapsed();

        match result {
            Err(SendError::InprocDeliveryUnconfirmed {
                envelope_id: _,
                park_bound,
            }) => assert_eq!(
                park_bound,
                Duration::from_secs(1),
                "the park bound must be the router's configured ack timeout"
            ),
            other => panic!("expected a typed unconfirmed in-process delivery, got {other:?}"),
        }
        assert!(
            elapsed < Duration::from_secs(10),
            "the send must return at the configured 1s bound, not at some other timeout: {elapsed:?}"
        );

        registry.unregister_in_namespace(&namespace, &receiver_pubkey);
        drop(receiver_inbox);
    }

    /// Single-resolution invariant: when the router is namespace-scoped, the
    /// destination is resolved exactly once *inside* that namespace and that
    /// resolution is the delivery target. A peer whose pubkey is live in OUR
    /// namespace AND in a foreign namespace must receive the envelope on the
    /// in-namespace inbox (and never on the foreign one). The former
    /// precheck-then-re-resolve shape failed closed on this ambiguity and
    /// opened a re-registration window between check and delivery.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn inproc_send_delivers_to_own_namespace_when_pubkey_live_elsewhere_too() {
        use crate::classify::test_support;

        let registry = InprocRegistry::global();
        let suffix = Uuid::new_v4().simple().to_string();
        let namespace_a = format!("realm-a-{suffix}");
        let namespace_b = format!("realm-b-{suffix}");

        // ONE keypair registered in BOTH namespaces with distinct inboxes.
        let receiver_kp = Keypair::generate();
        let receiver_pubkey = receiver_kp.public_key();
        let receiver_pubkey_bytes = *receiver_pubkey.as_bytes();
        let (inbox_a, sender_a, finalizer_a) = classified_inbox_with_runtime();
        let (mut inbox_b, sender_b) = Inbox::new_classified(test_support::classification_context(
            TrustStore::new(),
            false,
        ));
        registry.register_with_meta_in_namespace(
            &namespace_a,
            "receiver-a",
            receiver_pubkey,
            sender_a,
            PeerMeta::default(),
        );
        registry.register_with_meta_in_namespace(
            &namespace_b,
            "receiver-b",
            receiver_pubkey,
            sender_b,
            PeerMeta::default(),
        );
        let finalize_a = spawn_runtime_finalization(Arc::new(inbox_a), finalizer_a);

        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let router = Router::new(
            Keypair::generate(),
            CommsConfig::default(),
            inbox_sender,
            false,
        )
        .with_inproc_namespace(Some(namespace_a.clone()));

        let peer_id = PeerId::from_ed25519_pubkey(&receiver_pubkey_bytes);
        router
            .add_trusted_peer_for_source(
                peer("receiver", receiver_pubkey_bytes, "inproc://receiver"),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");

        let result = router
            .send(
                peer_id,
                MessageKind::Message {
                    objective_id: None,
                    body: "deliver in-namespace".to_string(),
                    blocks: None,
                    content_taint: None,
                    handling_mode: None,
                    in_reply_to: None,
                },
            )
            .await;
        let result = result.expect(
            "namespace-scoped send must deliver via the in-namespace resolution even when the pubkey is also live elsewhere",
        );
        assert!(matches!(
            result.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::DurablyResolved {
                outcome: meerkat_core::PeerIngressTerminalOutcomeKind::Accepted
            }
        ));
        let candidate = finalize_a.await.expect("runtime finalizer completes");
        assert_eq!(candidate.interaction.id.0, result.envelope_id);
        assert!(
            inbox_b.try_drain_classified().is_empty(),
            "envelope must never arrive on the foreign-namespace inbox"
        );

        registry.unregister_in_namespace(&namespace_a, &receiver_pubkey);
        registry.unregister_in_namespace(&namespace_b, &receiver_pubkey);
    }

    #[test]
    fn trust_re_add_ignores_display_name_but_rejects_divergent_address() {
        // TRUST-1: generated trust identity is the routing material (pubkey +
        // addr); `name` is display-only and legitimately differs across
        // projection sources for one peer (an inproc address embeds the comms
        // name; a non-inproc address falls back to a synthetic backend label).
        // A re-add under the SAME source with the same pubkey+addr but a
        // different name must be an idempotent no-op (Ok(false)); only a
        // divergent pubkey/addr is a genuine conflicting re-add.
        let router = test_router();
        let pubkey = [7u8; 32];
        let source = GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection;

        assert!(
            router
                .add_trusted_peer_for_source(
                    peer("member-inproc-name", pubkey, "tcp://10.0.0.1:7001"),
                    source,
                    false,
                )
                .expect("initial add"),
            "first add of a new peer creates the trust row"
        );

        // Same identity, DIFFERENT display name -> idempotent no-op.
        assert!(
            !router
                .add_trusted_peer_for_source(
                    peer("synthetic-backend-label", pubkey, "tcp://10.0.0.1:7001"),
                    source,
                    false,
                )
                .expect("re-add under a different name must be accepted, not rejected"),
            "a name-only divergence is not a new trust row"
        );

        // Same pubkey, DIVERGENT addr -> genuine conflict.
        let conflict = router.add_trusted_peer_for_source(
            peer("member-inproc-name", pubkey, "tcp://10.9.9.9:7001"),
            source,
            false,
        );
        assert!(
            matches!(
                conflict,
                Err(TrustError::ConflictingGeneratedTrustSource { .. })
            ),
            "a divergent routing address must conflict, got {conflict:?}"
        );
    }

    /// ROW #82 gate: directory visibility is a property of the
    /// source-attributed trust authority, not a separate flat side-map.
    /// Rebuilding a fresh Router by replaying the same generated trust-authority
    /// adds reproduces identical `comms.peers` visibility (private peers stay
    /// filtered) with no separate `private_peer_ids` population step.
    #[test]
    fn private_visibility_derives_from_source_authority_and_survives_rebuild() {
        let public_pubkey = [11u8; 32];
        let private_pubkey = [22u8; 32];
        let public_id = PeerId::from_ed25519_pubkey(&public_pubkey);
        let private_id = PeerId::from_ed25519_pubkey(&private_pubkey);
        let source = GeneratedCommsTrustAuthoritySourceKind::MeerkatMachineSupervisorPublish;

        // Replay the generated trust authority into a fresh router: one public
        // edge, one private (control-plane) edge.
        let install = |router: &Router| {
            router
                .add_trusted_peer_for_source(
                    peer("public-peer", public_pubkey, "tcp://10.0.0.1:7001"),
                    source,
                    false,
                )
                .expect("public add");
            router
                .add_trusted_peer_for_source(
                    peer("private-bridge", private_pubkey, "tcp://10.0.0.2:7001"),
                    source,
                    true,
                )
                .expect("private add");
        };

        let original = test_router();
        install(&original);
        assert!(
            !original.is_private_peer_id(&public_id),
            "a public trust edge is not directory-private"
        );
        assert!(
            original.is_private_peer_id(&private_id),
            "a privately-authorized trust edge is directory-private"
        );
        assert!(original.is_private(&PubKey::new(private_pubkey)));
        assert_eq!(
            original.private_peer_ids(),
            std::collections::BTreeSet::from([private_id]),
            "the private snapshot is derived from the source-attributed authority"
        );

        // A fresh router replaying the SAME authority reproduces identical
        // visibility — there is no separate side-map that has to be repopulated.
        let rebuilt = test_router();
        install(&rebuilt);
        assert_eq!(rebuilt.private_peer_ids(), original.private_peer_ids());
        assert!(rebuilt.is_private_peer_id(&private_id));
        assert!(!rebuilt.is_private_peer_id(&public_id));
    }

    /// ROW #82 gate: privacy is multi-source. A peer authorized privately by
    /// two sources stays directory-private until the LAST private source is
    /// removed; removing one private source does not prematurely expose it.
    #[test]
    fn private_visibility_clears_only_when_last_private_source_removed() {
        let pubkey = [33u8; 32];
        let peer_id = PeerId::from_ed25519_pubkey(&pubkey);
        let source_a = GeneratedCommsTrustAuthoritySourceKind::MeerkatMachineSupervisorPublish;
        let source_b = GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring;

        let router = test_router();
        router
            .add_trusted_peer_for_source(
                peer("dual-private", pubkey, "tcp://10.0.0.3:7001"),
                source_a,
                true,
            )
            .expect("private add A");
        router
            .add_trusted_peer_for_source(
                peer("dual-private", pubkey, "tcp://10.0.0.3:7001"),
                source_b,
                true,
            )
            .expect("private add B");
        assert!(router.is_private_peer_id(&peer_id));

        // Removing one private source must NOT expose the peer.
        assert!(router.remove_trusted_peer_for_source(&peer_id, source_a));
        assert!(
            router.is_private_peer_id(&peer_id),
            "peer stays private while another private source owns it"
        );

        // Removing the last private source clears visibility.
        assert!(router.remove_trusted_peer_for_source(&peer_id, source_b));
        assert!(
            !router.is_private_peer_id(&peer_id),
            "the last private source removal clears directory privacy"
        );
        assert!(router.private_peer_ids().is_empty());
    }

    /// Bound for every wait of the removal-ordering rows. Reaching it is a
    /// failure of a row's harness, never its verdict.
    #[cfg(not(target_arch = "wasm32"))]
    const REMOVAL_ROW_BOUND: Duration = Duration::from_secs(20);

    /// Arm the calling thread's checkpoint for its next source removal.
    #[cfg(not(target_arch = "wasm32"))]
    fn arm_trust_removal_checkpoint(checkpoint: impl FnMut(bool) + 'static) {
        TRUST_REMOVAL_CHECKPOINT.with(|slot| *slot.borrow_mut() = Some(Box::new(checkpoint)));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wait_finished<T>(handle: &std::thread::JoinHandle<T>, what: &str) {
        let deadline = std::time::Instant::now() + REMOVAL_ROW_BOUND;
        while !handle.is_finished() {
            assert!(
                std::time::Instant::now() < deadline,
                "{what} did not finish within the bound: a failure of the row's harness"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn finish_within_bound<T>(handle: std::thread::JoinHandle<T>, what: &str) -> T {
        wait_finished(&handle, what);
        handle.join().expect("the worker thread did not panic")
    }

    /// Control: a lone removal of a peer's only source clears the union row,
    /// and a repeated removal of that source reports nothing removed.
    #[test]
    fn lone_removal_of_the_last_trust_source_clears_the_peer_row() {
        let pubkey = [46u8; 32];
        let peer_id = PeerId::from_ed25519_pubkey(&pubkey);
        let source = GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring;

        let router = test_router();
        router
            .add_trusted_peer_for_source(
                peer("only-source", pubkey, "inproc://only-source"),
                source,
                true,
            )
            .expect("add the only source");
        assert!(router.trusted_peers_snapshot().contains(&peer_id));

        assert!(router.remove_trusted_peer_for_source(&peer_id, source));
        assert!(!router.has_trust_source(&peer_id, source));
        assert!(router.trusted_peers_for_source(source).is_empty());
        assert!(!router.is_private_peer_id(&peer_id));
        assert!(
            !router.trusted_peers_snapshot().contains(&peer_id),
            "the last source is gone: the union row goes with it"
        );
        assert!(!router.has_peers());
        assert!(
            !router.remove_trusted_peer_for_source(&peer_id, source),
            "a source that is not there is not removed twice"
        );
    }

    /// Control: a removal while another source stands keeps the union row,
    /// which becomes the standing source's descriptor.
    #[test]
    fn removal_with_another_trust_source_standing_keeps_the_peer_row() {
        let pubkey = [47u8; 32];
        let peer_id = PeerId::from_ed25519_pubkey(&pubkey);
        let leaving = GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring;
        let standing = GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring;

        let router = test_router();
        router
            .add_trusted_peer_for_source(
                peer("leaving-name", pubkey, "inproc://two-sources"),
                leaving,
                false,
            )
            .expect("add the leaving source");
        router
            .add_trusted_peer_for_source(
                peer("standing-name", pubkey, "inproc://two-sources"),
                standing,
                true,
            )
            .expect("add the standing source");

        assert!(router.remove_trusted_peer_for_source(&peer_id, leaving));
        assert!(!router.has_trust_source(&peer_id, leaving));
        assert!(router.has_trust_source(&peer_id, standing));
        assert!(router.trusted_peers_for_source(leaving).is_empty());
        assert_eq!(router.trusted_peers_for_source(standing).len(), 1);
        assert!(router.is_private_peer_id(&peer_id));
        let row = router.trusted_peers_snapshot();
        let row = row
            .get(&peer_id)
            .expect("a source stands: the union row stands");
        assert_eq!(row.name.as_str(), "standing-name");
    }

    /// Two removals of a peer's last two sources at the same time. The first
    /// is parked at its checkpoint, after it has read the other source's
    /// descriptor and before it writes the union row. The read and the row
    /// write of one removal are one step: the second removal reaches its own
    /// row write only after the first one's, and once both have returned the
    /// peer has no source and no row.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn concurrent_last_trust_source_removals_leave_no_peer_row() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;
        use std::thread;

        let pubkey = [48u8; 32];
        let peer_id = PeerId::from_ed25519_pubkey(&pubkey);
        let first_source = GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring;
        let second_source =
            GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring;
        let entry = || peer("two-removals", pubkey, "inproc://two-removals");

        let router = Arc::new(test_router());
        router
            .add_trusted_peer_for_source(entry(), first_source, true)
            .expect("add the first source");
        router
            .add_trusted_peer_for_source(entry(), second_source, true)
            .expect("add the second source");
        assert!(router.trusted_peers_snapshot().contains(&peer_id));

        // The first removal: parked at its checkpoint until the row lets go.
        let (reached_tx, reached_rx) = mpsc::channel::<bool>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let first = {
            let router = Arc::clone(&router);
            thread::spawn(move || {
                arm_trust_removal_checkpoint(move |remaining_source| {
                    let _ = reached_tx.send(remaining_source);
                    // A dropped sender (the row failed) also lets go.
                    let _ = release_rx.recv_timeout(REMOVAL_ROW_BOUND);
                });
                router.remove_trusted_peer_for_source(&peer_id, first_source)
            })
        };
        let first_saw_remaining = reached_rx
            .recv_timeout(REMOVAL_ROW_BOUND)
            .expect("the first removal reaches its checkpoint");
        assert!(
            first_saw_remaining,
            "the first removal read the second source's descriptor"
        );

        // Read before the second removal exists, so nothing else touches the
        // guard: does the parked removal hold the source guard? That decides
        // what the second removal can do meanwhile, not the clock.
        let source_guard_free = router.trusted_peer_sources.try_write().is_some();

        // The second removal: records, at its own checkpoint, whether the
        // first one had already been let go.
        let first_let_go = Arc::new(AtomicBool::new(false));
        let (starting_tx, starting_rx) = mpsc::channel::<()>();
        let (second_seen_tx, second_seen_rx) = mpsc::channel::<(bool, bool)>();
        let second = {
            let router = Arc::clone(&router);
            let first_let_go = Arc::clone(&first_let_go);
            thread::spawn(move || {
                arm_trust_removal_checkpoint(move |remaining_source| {
                    let _ = second_seen_tx
                        .send((remaining_source, first_let_go.load(Ordering::SeqCst)));
                });
                let _ = starting_tx.send(());
                router.remove_trusted_peer_for_source(&peer_id, second_source)
            })
        };
        starting_rx
            .recv_timeout(REMOVAL_ROW_BOUND)
            .expect("the second removal starts");
        if source_guard_free {
            // Nothing holds the second removal back: it runs to its end while
            // the first is still parked.
            wait_finished(&second, "the second removal");
        } else {
            assert!(
                !second.is_finished(),
                "the second removal cannot finish while the first holds the source guard"
            );
        }
        first_let_go.store(true, Ordering::SeqCst);
        release_tx
            .send(())
            .expect("the first removal is parked at its checkpoint");

        assert!(
            finish_within_bound(first, "the first removal"),
            "the first removal removed its source"
        );
        assert!(
            finish_within_bound(second, "the second removal"),
            "the second removal removed its source"
        );
        let (second_saw_remaining, second_after_first) = second_seen_rx
            .recv_timeout(REMOVAL_ROW_BOUND)
            .expect("the second removal reached its checkpoint");
        assert!(
            !second_saw_remaining,
            "the second removal found no other source's descriptor"
        );

        assert!(!router.has_trust_source(&peer_id, first_source));
        assert!(!router.has_trust_source(&peer_id, second_source));
        assert!(!router.trusted_peer_sources.read().contains_key(&peer_id));
        assert!(
            !router
                .trusted_peer_descriptors_by_source
                .read()
                .contains_key(&peer_id)
        );
        assert!(!router.is_private_peer_id(&peer_id));
        assert_eq!(
            (
                router.trusted_peers_snapshot().contains(&peer_id),
                second_after_first
            ),
            (false, true),
            "(union row present, second removal's row write after the first one's): both \
             removals returned, so no row may stand without a source, and the second removal \
             waits for the first"
        );
        assert!(!router.has_peers());
    }

    /// A removal of a peer's last source at the same time as an add of
    /// another source for that peer. The removal is parked at its checkpoint,
    /// after it has found no other source and before it clears the union row.
    /// The add comes wholly before or wholly after the removal: once both
    /// have returned, the added source stands with its row and its
    /// visibility.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn trust_source_removal_racing_an_add_keeps_the_added_source_row() {
        use std::sync::mpsc;
        use std::thread;

        let pubkey = [49u8; 32];
        let peer_id = PeerId::from_ed25519_pubkey(&pubkey);
        let leaving = GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring;
        let arriving = GeneratedCommsTrustAuthoritySourceKind::MobMachineExternalPeerTrustWiring;
        let entry = || peer("removal-and-add", pubkey, "inproc://removal-and-add");

        let router = Arc::new(test_router());
        router
            .add_trusted_peer_for_source(entry(), leaving, false)
            .expect("add the leaving source");

        // The removal: parked at its checkpoint until the row lets go.
        let (reached_tx, reached_rx) = mpsc::channel::<bool>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let removal = {
            let router = Arc::clone(&router);
            thread::spawn(move || {
                arm_trust_removal_checkpoint(move |remaining_source| {
                    let _ = reached_tx.send(remaining_source);
                    // A dropped sender (the row failed) also lets go.
                    let _ = release_rx.recv_timeout(REMOVAL_ROW_BOUND);
                });
                router.remove_trusted_peer_for_source(&peer_id, leaving)
            })
        };
        let removal_saw_remaining = reached_rx
            .recv_timeout(REMOVAL_ROW_BOUND)
            .expect("the removal reaches its checkpoint");
        assert!(
            !removal_saw_remaining,
            "the removal found no other source's descriptor"
        );

        // Read before the add exists, so nothing else touches the guard.
        let source_guard_free = router.trusted_peer_sources.try_write().is_some();

        let (starting_tx, starting_rx) = mpsc::channel::<()>();
        let add = {
            let router = Arc::clone(&router);
            let entry = entry();
            thread::spawn(move || {
                let _ = starting_tx.send(());
                matches!(
                    router.add_trusted_peer_for_source(entry, arriving, true),
                    Ok(true)
                )
            })
        };
        starting_rx
            .recv_timeout(REMOVAL_ROW_BOUND)
            .expect("the add starts");
        if source_guard_free {
            // Nothing holds the add back: it runs to its end while the
            // removal is still parked.
            wait_finished(&add, "the add");
        } else {
            assert!(
                !add.is_finished(),
                "the add cannot finish while the removal holds the source guard"
            );
        }
        release_tx
            .send(())
            .expect("the removal is parked at its checkpoint");

        assert!(
            finish_within_bound(removal, "the removal"),
            "the removal removed its source"
        );
        assert!(
            finish_within_bound(add, "the add"),
            "the add created its source"
        );

        assert!(!router.has_trust_source(&peer_id, leaving));
        assert!(router.has_trust_source(&peer_id, arriving));
        assert_eq!(router.trusted_peers_for_source(arriving).len(), 1);
        assert_eq!(
            (
                router.trusted_peers_snapshot().contains(&peer_id),
                router.is_private_peer_id(&peer_id)
            ),
            (true, true),
            "(union row present, peer private): the added source stands, so its row and its \
             visibility stand with it"
        );
    }

    /// Ask 5 gate: the router is the single outbound taint-stamping choke
    /// point. The runtime-level declaration is inherited when the per-send
    /// override is absent; `Undeclared` strips it; `Declare(taint)` sets it.
    #[cfg(feature = "workspace-tests")]
    #[tokio::test]
    async fn send_with_id_stamps_outbound_content_taint_declaration() {
        use crate::types::MessageKind;
        use meerkat_core::comms::SenderContentTaint;

        let registry = InprocRegistry::global();
        let suffix = Uuid::new_v4().simple().to_string();
        let namespace = format!("taint-{suffix}");

        let receiver_kp = Keypair::generate();
        let receiver_pubkey = receiver_kp.public_key();
        let receiver_pubkey_bytes = *receiver_pubkey.as_bytes();
        let (receiver_inbox, receiver_sender, finalizer) = classified_inbox_with_runtime();
        let receiver_inbox = Arc::new(receiver_inbox);
        registry.register_with_meta_in_namespace(
            &namespace,
            "taint-receiver",
            receiver_pubkey,
            receiver_sender,
            PeerMeta::default(),
        );

        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let router = Router::new(
            Keypair::generate(),
            CommsConfig::default(),
            inbox_sender,
            false,
        )
        .with_inproc_namespace(Some(namespace.clone()));
        let peer_id = PeerId::from_ed25519_pubkey(&receiver_pubkey_bytes);
        router
            .add_trusted_peer_for_source(
                peer(
                    "taint-receiver",
                    receiver_pubkey_bytes,
                    "inproc://taint-receiver",
                ),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");

        let message = |body: &str| MessageKind::Message {
            objective_id: None,
            body: body.to_string(),
            blocks: None,
            content_taint: None,
            handling_mode: None,
            in_reply_to: None,
        };
        let received_taint = |candidate: meerkat_core::interaction::PeerInputCandidate,
                              expected_body: &str| {
            let meerkat_core::InteractionContent::Message { body, .. } =
                &candidate.interaction.content
            else {
                panic!("expected message interaction");
            };
            assert_eq!(body, expected_body);
            candidate.interaction.sender_taint
        };

        // No runtime declaration + absent override => no declaration.
        let finalized =
            spawn_runtime_finalization(Arc::clone(&receiver_inbox), Arc::clone(&finalizer));
        router
            .send_with_id(peer_id, Uuid::new_v4(), message("undeclared"), None)
            .await
            .expect("send");
        assert_eq!(
            received_taint(finalized.await.expect("runtime finalizer"), "undeclared"),
            None
        );

        // Runtime declaration + absent override => inherit.
        router.set_outbound_content_taint(Some(SenderContentTaint::Tainted));
        let finalized =
            spawn_runtime_finalization(Arc::clone(&receiver_inbox), Arc::clone(&finalizer));
        router
            .send_with_id(peer_id, Uuid::new_v4(), message("inherited"), None)
            .await
            .expect("send");
        assert_eq!(
            received_taint(finalized.await.expect("runtime finalizer"), "inherited"),
            Some(SenderContentTaint::Tainted)
        );

        // Runtime declaration + Undeclared override => strip.
        let finalized =
            spawn_runtime_finalization(Arc::clone(&receiver_inbox), Arc::clone(&finalizer));
        router
            .send_with_id(
                peer_id,
                Uuid::new_v4(),
                message("stripped"),
                Some(SendTaintOverride::Undeclared),
            )
            .await
            .expect("send");
        assert_eq!(
            received_taint(finalized.await.expect("runtime finalizer"), "stripped"),
            None
        );

        // Declare override wins over the runtime declaration.
        let finalized = spawn_runtime_finalization(Arc::clone(&receiver_inbox), finalizer);
        router
            .send_with_id(
                peer_id,
                Uuid::new_v4(),
                message("declared"),
                Some(SendTaintOverride::Declare(SenderContentTaint::Clean)),
            )
            .await
            .expect("send");
        assert_eq!(
            received_taint(finalized.await.expect("runtime finalizer"), "declared"),
            Some(SenderContentTaint::Clean)
        );

        registry.unregister_in_namespace(&namespace, &receiver_pubkey);
    }

    /// One connection's framed envelope read off a raw loopback listener —
    /// the receiver side for declared-reply-endpoint delivery tests.
    #[cfg(not(target_arch = "wasm32"))]
    async fn accept_one_envelope(
        listener: tokio::net::TcpListener,
        receiver_keypair: Keypair,
    ) -> tokio::task::JoinHandle<Envelope> {
        use crate::transport::codec::TransportCodec;
        use futures::StreamExt;
        use tokio_util::codec::Framed;
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept reply connection");
            let mut framed = Framed::new(stream, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            let envelope = framed
                .next()
                .await
                .expect("reply frame arrives")
                .expect("reply frame decodes")
                .envelope;
            let _ = receiver_keypair;
            envelope
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn accept_envelopes(
        listener: tokio::net::TcpListener,
        count: usize,
        receiver_keypair: Keypair,
    ) -> tokio::task::JoinHandle<Vec<Envelope>> {
        use crate::transport::codec::TransportCodec;
        use futures::StreamExt;
        tokio::spawn(async move {
            let mut envelopes = Vec::with_capacity(count);
            for _ in 0..count {
                let (stream, _) = listener.accept().await.expect("accept reply connection");
                let mut framed =
                    Framed::new(stream, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
                let envelope = framed
                    .next()
                    .await
                    .expect("reply frame arrives")
                    .expect("reply frame decodes")
                    .envelope;
                envelopes.push(envelope);
            }
            let _ = receiver_keypair;
            envelopes
        })
    }

    fn response_kind(marker: &str) -> MessageKind {
        response_kind_for(Uuid::new_v4(), marker)
    }

    fn response_kind_for(in_reply_to: Uuid, marker: &str) -> MessageKind {
        MessageKind::Response {
            in_reply_to,
            status: crate::types::Status::Failed,
            result: serde_json::json!({ "marker": marker }),
            blocks: None,
            content_taint: None,
            handling_mode: None,
            objective_id: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn declared_reply_operation_is_bounded() {
        let error = run_declared_reply_with_timeout(
            "tcp://192.0.2.1:4311",
            std::future::pending::<Result<(), SendError>>(),
        )
        .await
        .expect_err("pending declared-route operation must time out");
        assert!(matches!(
            error,
            SendError::Io(error) if error.kind() == std::io::ErrorKind::TimedOut
        ));
    }

    /// The production socket-routing wrapper applies the callback deadline
    /// only to a declared callback. Advancing beyond that deadline must not
    /// complete a pending operation selected as durable trusted routing: a
    /// trusted route ends at the send budget, and as a send without an
    /// acknowledgement.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn trusted_socket_route_operation_has_no_declared_reply_deadline() {
        let send_budget = Duration::from_secs(DEFAULT_ACK_TIMEOUT_SECS);
        let mut operation = Box::pin(run_socket_route_operation(
            "tcp://trusted-peer:4311",
            false,
            send_budget,
            std::future::pending::<Result<(), SendError>>(),
        ));
        assert!(
            futures::poll!(operation.as_mut()).is_pending(),
            "trusted operation starts pending"
        );

        tokio::time::advance(DECLARED_REPLY_OPERATION_TIMEOUT + Duration::from_millis(1)).await;
        assert!(
            futures::poll!(operation.as_mut()).is_pending(),
            "trusted routes must not inherit the untrusted callback deadline"
        );

        tokio::time::advance(send_budget).await;
        assert!(
            matches!(
                futures::poll!(operation.as_mut()),
                std::task::Poll::Ready(Err(SendError::PeerOffline))
            ),
            "a trusted route ends at the send budget as a send without an acknowledgement"
        );
    }

    /// The declared-route deadline covers the frame write too, not just the
    /// socket connect. Use a deliberately tiny in-memory stream so the test
    /// does not depend on platform TCP autotuning or kernel buffer sizes.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn declared_socket_reply_frame_write_is_bounded() {
        let router = test_router();
        let recipient = Keypair::generate().public_key();
        let correlation = Uuid::new_v4();
        let (mut sender, _nonreading_receiver) = tokio::io::duplex(1024);
        let marker = "x".repeat(900 * 1024);
        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: router.keypair.public_key(),
            to: recipient,
            kind: response_kind_for(correlation, &marker),
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        envelope.sign(&router.keypair);

        // The send budget handed over here is shorter than the callback
        // deadline, and is not what ends a declared route: the outcome is
        // the callback deadline's own, not a send without an acknowledgement.
        let error = run_socket_route_operation(
            "tcp://declared-callback",
            true,
            Duration::from_secs(1),
            async {
                router
                    .send_on_stream(
                        &mut sender,
                        EnvelopeFrame::from_envelope(envelope),
                        false,
                        &mut None,
                    )
                    .await
            },
        )
        .await
        .expect_err("non-reading declared callback must time out");
        assert!(matches!(
            error,
            SendError::Io(error) if error.kind() == std::io::ErrorKind::TimedOut
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn declared_uds_reply_frame_write_is_bounded() {
        let router = test_router();
        let recipient = Keypair::generate().public_key();
        let dest = recipient.to_peer_id();
        let correlation = Uuid::new_v4();
        // macOS sockaddr_un paths are limited to 103 bytes and its per-user
        // TMPDIR is already long. Keep this fixture path short enough that the
        // test reaches the write-deadline behavior it is meant to exercise.
        let socket_path = std::path::PathBuf::from("/tmp")
            .join(format!("rkat-dr-{}.sock", Uuid::new_v4().simple()));
        let listener = tokio::net::UnixListener::bind(&socket_path).expect("bind UDS callback");
        router.stage_correlated_reply_endpoint(
            dest,
            correlation,
            DeclaredReplyEndpoint {
                pubkey: recipient,
                address: format!("uds://{}", socket_path.display()),
            },
        );
        let trap = tokio::spawn(async move {
            let (_nonreading_receiver, _) = listener.accept().await.expect("accept UDS callback");
            std::future::pending::<()>().await;
        });

        let marker = "x".repeat(900 * 1024);
        let error = router
            .send_with_id(
                dest,
                Uuid::new_v4(),
                response_kind_for(correlation, &marker),
                None,
            )
            .await
            .expect_err("non-reading correlated UDS callback must time out");
        trap.abort();
        let _ = std::fs::remove_file(&socket_path);
        assert!(matches!(
            error,
            SendError::Io(error) if error.kind() == std::io::ErrorKind::TimedOut
        ));
    }

    /// A staged [`DeclaredReplyEndpoint`] delivers a `Response` to a peer the
    /// trust store does not know, addressed to the staged (authenticated)
    /// key — and is consumed by that one send.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn staged_reply_endpoint_delivers_response_once_to_untrusted_peer() {
        let router = test_router();
        let sender_kp = Keypair::generate();
        let sender_pubkey = sender_kp.public_key();
        let dest = sender_pubkey.to_peer_id();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind reply listener");
        let address = format!("tcp://{}", listener.local_addr().expect("listener addr"));
        let received = accept_one_envelope(listener, sender_kp.clone()).await;

        router
            .stage_reply_endpoint(
                dest,
                DeclaredReplyEndpoint {
                    pubkey: sender_pubkey,
                    address,
                },
            )
            .expect("the sender's own key stages a reply endpoint");
        let outcome = router
            .send_with_id(dest, Uuid::new_v4(), response_kind("reject"), None)
            .await
            .expect("staged endpoint must deliver the response");
        assert_eq!(
            outcome.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Queued,
            "Response preserves legacy queued/no-ack delivery semantics"
        );

        let envelope = received.await.expect("receiver task");
        assert_eq!(
            envelope.to, sender_pubkey,
            "the reply is addressed to the staged authenticated key"
        );
        assert!(
            matches!(envelope.kind, MessageKind::Response { .. }),
            "staged delivery carries the response kind"
        );

        // One-shot: the same destination misses the trust store again AND the
        // staged entry is gone.
        let second = router
            .send_with_id(dest, Uuid::new_v4(), response_kind("replay"), None)
            .await;
        assert!(
            matches!(second, Err(SendError::PeerNotFound(_))),
            "a consumed staged endpoint must not serve a second send: {second:?}"
        );
    }

    /// Staged endpoints are a REPLY channel: non-`Response` kinds never
    /// consult them (and must not consume them).
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn staged_reply_endpoint_never_serves_non_response_kinds() {
        let router = test_router();
        let sender_kp = Keypair::generate();
        let sender_pubkey = sender_kp.public_key();
        let dest = sender_pubkey.to_peer_id();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind reply listener");
        let address = format!("tcp://{}", listener.local_addr().expect("listener addr"));
        let received = accept_one_envelope(listener, sender_kp.clone()).await;

        router
            .stage_reply_endpoint(
                dest,
                DeclaredReplyEndpoint {
                    pubkey: sender_pubkey,
                    address,
                },
            )
            .expect("the sender's own key stages a reply endpoint");
        let message = router
            .send_with_id(
                dest,
                Uuid::new_v4(),
                MessageKind::Message {
                    body: "not a reply".to_string(),
                    blocks: None,
                    content_taint: None,
                    handling_mode: None,
                    objective_id: None,
                    in_reply_to: None,
                },
                None,
            )
            .await;
        assert!(
            matches!(message, Err(SendError::PeerNotFound(_))),
            "a staged endpoint must not grant general sendability: {message:?}"
        );

        // The refused Message send did not consume the entry: the Response
        // still delivers.
        router
            .send_with_id(dest, Uuid::new_v4(), response_kind("still-staged"), None)
            .await
            .expect("the staged endpoint survives non-response sends");
        let envelope = received.await.expect("receiver task");
        assert_eq!(envelope.to, sender_pubkey);
    }

    /// A reply endpoint is staged only under the destination's own key: any
    /// other key is refused with nothing staged, so a Response to the
    /// destination still has no route.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn staged_reply_endpoint_refuses_a_key_that_does_not_derive_the_destination() {
        let router = test_router();
        let dest = Keypair::generate().public_key().to_peer_id();
        let other_key = Keypair::generate().public_key();

        let refused = router.stage_reply_endpoint(
            dest,
            DeclaredReplyEndpoint {
                pubkey: other_key,
                address: "tcp://127.0.0.1:9".to_string(),
            },
        );
        assert!(
            matches!(refused, Err(meerkat_core::comms::SendError::Validation(_))),
            "got {refused:?}"
        );
        let response = router
            .send_with_id(dest, Uuid::new_v4(), response_kind("refused"), None)
            .await;
        assert!(
            matches!(response, Err(SendError::PeerNotFound(peer)) if peer == dest),
            "a refused staging leaves no endpoint behind, got {response:?}"
        );
    }

    /// A send that fails to reach a staged endpoint puts it back, so a retry
    /// dials it again instead of finding no route.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn staged_reply_endpoint_is_restaged_after_a_failed_send() {
        let router = test_router();
        let sender_pubkey = Keypair::generate().public_key();
        let dest = sender_pubkey.to_peer_id();
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a port to close");
        let address = format!("tcp://{}", closed.local_addr().expect("listener addr"));
        drop(closed);

        router
            .stage_reply_endpoint(
                dest,
                DeclaredReplyEndpoint {
                    pubkey: sender_pubkey,
                    address,
                },
            )
            .expect("the destination's own key stages a reply endpoint");
        for attempt in ["first", "retry"] {
            let failed = router
                .send_with_id(dest, Uuid::new_v4(), response_kind(attempt), None)
                .await;
            assert!(
                matches!(
                    failed,
                    Err(SendError::PeerOffline | SendError::Transport(_) | SendError::Io(_))
                ),
                "the {attempt} send must dial the staged endpoint and fail to connect, got {failed:?}"
            );
        }
    }

    /// A response larger than one frame is refused as too large before any
    /// connection, with the limit and its own size, and leaves its staged
    /// endpoint in place: a smaller response still reaches the peer.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_response_over_one_frame_is_refused_as_too_large_and_keeps_its_staged_endpoint() {
        let router = test_router();
        let sender_kp = Keypair::generate();
        let sender_pubkey = sender_kp.public_key();
        let dest = sender_pubkey.to_peer_id();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind reply listener");
        let address = format!("tcp://{}", listener.local_addr().expect("listener addr"));
        let received = accept_one_envelope(listener, sender_kp.clone()).await;
        router
            .stage_reply_endpoint(
                dest,
                DeclaredReplyEndpoint {
                    pubkey: sender_pubkey,
                    address,
                },
            )
            .expect("the sender's own key stages a reply endpoint");
        let limit = u64::from(crate::transport::MAX_PAYLOAD_SIZE);
        let over = "a".repeat(crate::transport::MAX_PAYLOAD_SIZE as usize + 1024);

        let refused = router
            .send_with_id(dest, Uuid::new_v4(), response_kind(&over), None)
            .await;

        match refused {
            Err(SendError::MessageTooLarge {
                limit_bytes,
                actual_bytes,
                largest_attachment,
            }) => {
                assert_eq!(limit_bytes, limit);
                assert!(actual_bytes > limit, "{actual_bytes}");
                assert_eq!(largest_attachment, None, "the response has no attachment");
            }
            other => panic!(
                "a response over one frame is refused as too large: {:?}",
                other.map(|outcome| outcome.delivery)
            ),
        }
        router
            .send_with_id(dest, Uuid::new_v4(), response_kind("smaller"), None)
            .await
            .expect("the staged endpoint still serves a smaller response");
        let envelope = received.await.expect("receiver task");
        assert!(matches!(
            envelope.kind,
            MessageKind::Response { result, .. } if result["marker"] == "smaller"
        ));
    }

    /// Trust-store entries are the send authority: when the destination is
    /// trusted, the response dials the TRUSTED address and the staged entry
    /// is never consulted.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn trust_store_wins_over_staged_reply_endpoint() {
        let router = test_router();
        let sender_kp = Keypair::generate();
        let sender_pubkey = sender_kp.public_key();
        let dest = sender_pubkey.to_peer_id();

        let trusted_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind trusted listener");
        let trusted_address = format!("tcp://{}", trusted_listener.local_addr().expect("addr"));
        let received = accept_one_envelope(trusted_listener, sender_kp.clone()).await;

        let staged_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind staged listener");
        let staged_address = format!("tcp://{}", staged_listener.local_addr().expect("addr"));

        router
            .add_trusted_peer_for_source(
                peer("trusted-sender", sender_pubkey.0, &trusted_address),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("install trusted entry");
        router
            .stage_reply_endpoint(
                dest,
                DeclaredReplyEndpoint {
                    pubkey: sender_pubkey,
                    address: staged_address,
                },
            )
            .expect("the sender's own key stages a reply endpoint");

        router
            .send_with_id(dest, Uuid::new_v4(), response_kind("via-trust"), None)
            .await
            .expect("trusted response send");
        let envelope = received.await.expect("trusted receiver task");
        assert_eq!(
            envelope.to, sender_pubkey,
            "the trusted route serves the response; the staged endpoint is not consulted"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn correlated_reply_endpoints_are_exact_concurrent_and_one_shot() {
        let router = test_router();
        let sender_kp = Keypair::generate();
        let sender_pubkey = sender_kp.public_key();
        let dest = sender_pubkey.to_peer_id();
        let correlation_a = Uuid::new_v4();
        let correlation_b = Uuid::new_v4();

        let listener_a = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind reply listener A");
        let address_a = format!(
            "tcp://{}",
            listener_a.local_addr().expect("listener A addr")
        );
        let received_a = accept_one_envelope(listener_a, sender_kp.clone()).await;
        let listener_b = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind reply listener B");
        let address_b = format!(
            "tcp://{}",
            listener_b.local_addr().expect("listener B addr")
        );
        let received_b = accept_one_envelope(listener_b, sender_kp.clone()).await;

        router.stage_correlated_reply_endpoint(
            dest,
            correlation_a,
            DeclaredReplyEndpoint {
                pubkey: sender_pubkey,
                address: address_a,
            },
        );
        router.stage_correlated_reply_endpoint(
            dest,
            correlation_b,
            DeclaredReplyEndpoint {
                pubkey: sender_pubkey,
                address: address_b,
            },
        );

        // A non-Response cannot consume either entry.
        let non_response = router
            .send_with_id(
                dest,
                Uuid::new_v4(),
                MessageKind::Message {
                    body: "not a response".to_string(),
                    blocks: None,
                    content_taint: None,
                    handling_mode: None,
                    objective_id: None,
                    in_reply_to: None,
                },
                None,
            )
            .await;
        assert!(matches!(non_response, Err(SendError::PeerNotFound(_))));

        // An unmatched correlation cannot consume either exact entry.
        let unmatched = router
            .send_with_id(
                dest,
                Uuid::new_v4(),
                response_kind_for(Uuid::new_v4(), "unmatched"),
                None,
            )
            .await;
        assert!(matches!(unmatched, Err(SendError::PeerNotFound(_))));

        let (sent_a, sent_b) = tokio::join!(
            router.send_with_id(
                dest,
                Uuid::new_v4(),
                response_kind_for(correlation_a, "a"),
                None,
            ),
            router.send_with_id(
                dest,
                Uuid::new_v4(),
                response_kind_for(correlation_b, "b"),
                None,
            )
        );
        sent_a.expect("correlation A must route independently");
        sent_b.expect("correlation B must route independently");
        let envelope_a = received_a.await.expect("receiver A task");
        let envelope_b = received_b.await.expect("receiver B task");
        assert!(matches!(
            envelope_a.kind,
            MessageKind::Response { in_reply_to, .. } if in_reply_to == correlation_a
        ));
        assert!(matches!(
            envelope_b.kind,
            MessageKind::Response { in_reply_to, .. } if in_reply_to == correlation_b
        ));

        for correlation in [correlation_a, correlation_b] {
            let replay = router
                .send_with_id(
                    dest,
                    Uuid::new_v4(),
                    response_kind_for(correlation, "replay"),
                    None,
                )
                .await;
            assert!(
                matches!(replay, Err(SendError::PeerNotFound(_))),
                "correlated endpoint must be one-shot: {replay:?}"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn exact_correlated_reply_overrides_trusted_route_only_for_its_response() {
        let router = test_router();
        let sender_kp = Keypair::generate();
        let sender_pubkey = sender_kp.public_key();
        let dest = sender_pubkey.to_peer_id();
        let correlation = Uuid::new_v4();
        let other_correlation = Uuid::new_v4();

        let trusted_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stale trusted listener");
        let trusted_address = format!(
            "tcp://{}",
            trusted_listener
                .local_addr()
                .expect("trusted listener addr")
        );
        let trusted_received = accept_envelopes(trusted_listener, 2, sender_kp.clone()).await;
        router
            .add_trusted_peer_for_source(
                peer("rotating-peer", sender_pubkey.0, &trusted_address),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("install durable route");

        let correlated_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind correlated listener");
        let correlated_address = format!(
            "tcp://{}",
            correlated_listener
                .local_addr()
                .expect("correlated listener addr")
        );
        let correlated_received = accept_one_envelope(correlated_listener, sender_kp.clone()).await;
        router.stage_correlated_reply_endpoint(
            dest,
            correlation,
            DeclaredReplyEndpoint {
                pubkey: sender_pubkey,
                address: correlated_address,
            },
        );

        router
            .send_with_id(
                dest,
                Uuid::new_v4(),
                response_kind_for(correlation, "exact"),
                None,
            )
            .await
            .expect("exact correlation must bypass stale durable route");
        let exact = correlated_received.await.expect("correlated receiver task");
        assert!(matches!(
            exact.kind,
            MessageKind::Response { in_reply_to, .. } if in_reply_to == correlation
        ));

        router
            .send_with_id(
                dest,
                Uuid::new_v4(),
                response_kind_for(other_correlation, "durable"),
                None,
            )
            .await
            .expect("other correlation must retain durable trust routing");
        router
            .send_with_id(
                dest,
                Uuid::new_v4(),
                response_kind_for(correlation, "exact-replay"),
                None,
            )
            .await
            .expect("consumed exact endpoint must fall back to durable trust");
        let durable = trusted_received.await.expect("trusted receiver task");
        assert_eq!(durable.len(), 2);
        assert!(matches!(
            &durable[0].kind,
            MessageKind::Response { in_reply_to, .. } if *in_reply_to == other_correlation
        ));
        assert!(matches!(
            &durable[1].kind,
            MessageKind::Response { in_reply_to, .. } if *in_reply_to == correlation
        ));
    }

    #[test]
    fn correlated_reply_endpoint_cleanup_is_idempotent_and_exact() {
        let router = test_router();
        let sender_pubkey = Keypair::generate().public_key();
        let dest = sender_pubkey.to_peer_id();
        let correlation = Uuid::new_v4();
        router.stage_correlated_reply_endpoint(
            dest,
            correlation,
            DeclaredReplyEndpoint {
                pubkey: sender_pubkey,
                address: "tcp://127.0.0.1:4311".to_string(),
            },
        );
        assert!(!router.unstage_correlated_reply_endpoint(dest, Uuid::new_v4()));
        assert!(router.unstage_correlated_reply_endpoint(dest, correlation));
        assert!(!router.unstage_correlated_reply_endpoint(dest, correlation));
    }

    /// A router whose sends have a budget of one second, so that a row sees
    /// the budget end without waiting the default thirty.
    #[cfg(unix)]
    fn router_with_a_one_second_send_budget() -> Router {
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        Router::new(
            Keypair::generate(),
            CommsConfig {
                ack_timeout_secs: 1,
                ..CommsConfig::default()
            },
            inbox_sender,
            true,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn plain_message(body: String) -> MessageKind {
        MessageKind::Message {
            objective_id: None,
            body,
            blocks: None,
            content_taint: None,
            handling_mode: None,
            in_reply_to: None,
        }
    }

    /// A loopback TCP address at which a dial is left waiting: it neither
    /// completes nor is refused, as a dial to a host that does not answer.
    ///
    /// The listener never accepts and holds a queue of one. Linux completes
    /// the dials that fit its accept queue and drops the first packet of
    /// every later one, so that dial stays in its connect. The dials that
    /// completed are held open for as long as the address is used.
    #[cfg(target_os = "linux")]
    pub(crate) struct AddressThatTakesNoDial {
        pub(crate) address: String,
        _listener: tokio::net::TcpListener,
        _held: Vec<TcpStream>,
    }

    #[cfg(target_os = "linux")]
    pub(crate) async fn an_address_that_takes_no_dial() -> AddressThatTakesNoDial {
        let socket = tokio::net::TcpSocket::new_v4().expect("staging: a TCP socket");
        socket
            .bind("127.0.0.1:0".parse().expect("staging: a loopback address"))
            .expect("staging: bind the listener");
        let listener = socket
            .listen(1)
            .expect("staging: listen with a queue of one");
        let local = listener
            .local_addr()
            .expect("staging: the listener's address");

        // Dials are made until one is left waiting; no count is assumed.
        let mut held = Vec::new();
        let mut left_waiting = false;
        for _ in 0..64 {
            match tokio::time::timeout(Duration::from_millis(500), TcpStream::connect(local)).await
            {
                Ok(Ok(stream)) => held.push(stream),
                Ok(Err(error)) => panic!("staging: a dial to the full listener failed: {error}"),
                Err(_) => {
                    left_waiting = true;
                    break;
                }
            }
        }
        assert!(
            left_waiting,
            "staging: no dial to the listener was left waiting after {} completed",
            held.len()
        );
        // Once more, with a longer wait: the address stays one that takes
        // no dial, and the first wait did not end on a slow scheduler alone.
        assert!(
            tokio::time::timeout(Duration::from_secs(2), TcpStream::connect(local))
                .await
                .is_err(),
            "staging: a second dial to the full listener is left waiting too"
        );
        AddressThatTakesNoDial {
            address: format!("tcp://{local}"),
            _listener: listener,
            _held: held,
        }
    }

    /// A send on a trusted TCP route has one budget, the router's
    /// `ack_timeout_secs`, over its dial, its frame write and its wait for
    /// the acknowledgement together. A dial that is left waiting ends the
    /// send at that budget as a send without an acknowledgement does
    /// ([`SendError::PeerOffline`]); the operating system's own limit for a
    /// connect, minutes on Linux, is not waited for.
    ///
    /// What ends earlier than it did, with nothing sent: a dial that would
    /// have completed only on a late retransmit of its first packet (Linux
    /// sends it again after about 1, 3, 7, 15, 31 and 63 seconds), and a
    /// dial to a `tcp://name:port` address whose name takes longer than the
    /// budget to resolve.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_trusted_tcp_send_whose_dial_is_left_waiting_ends_at_the_send_budget() {
        let router = router_with_a_one_second_send_budget();
        let peer_pubkey = Keypair::generate().public_key();
        let dest = peer_pubkey.to_peer_id();
        let staged = an_address_that_takes_no_dial().await;
        router
            .add_trusted_peer_for_source(
                peer("takes-no-dial", peer_pubkey.0, &staged.address),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");

        let started = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(20),
            router.send(
                dest,
                plain_message("to a host that does not answer".to_string()),
            ),
        )
        .await
        .expect(
            "a send whose dial is left waiting ends at its budget; \
             it was still dialling when the row's own wait of 20s ended",
        );
        let elapsed = started.elapsed();

        assert!(
            matches!(result, Err(SendError::PeerOffline)),
            "a dial left waiting for the whole budget ends as a send without \
             an acknowledgement, got {result:?}"
        );
        assert!(
            elapsed >= Duration::from_secs(1) && elapsed < Duration::from_secs(10),
            "the send ends at the configured budget of 1s, got {elapsed:?}"
        );
        drop(staged);
    }

    /// A response waits for no acknowledgement, so on a trusted route its
    /// dial and its frame write were all there was to it, and neither had a
    /// bound. It now ends at the send budget like every other kind.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_response_on_a_trusted_route_whose_dial_is_left_waiting_ends_at_the_send_budget() {
        let router = router_with_a_one_second_send_budget();
        let peer_pubkey = Keypair::generate().public_key();
        let dest = peer_pubkey.to_peer_id();
        let staged = an_address_that_takes_no_dial().await;
        router
            .add_trusted_peer_for_source(
                peer("takes-no-dial", peer_pubkey.0, &staged.address),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");

        let started = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(20),
            router.send_with_id(dest, Uuid::new_v4(), response_kind("no dial"), None),
        )
        .await
        .expect(
            "a response whose dial is left waiting ends at the send budget; \
             it was still dialling when the row's own wait of 20s ended",
        );
        let elapsed = started.elapsed();

        // A dial that had completed would have ended this send at once as
        // queued: a response is not acknowledged.
        assert!(
            matches!(result, Err(SendError::PeerOffline)),
            "a response whose dial is left waiting for the whole budget ends \
             as a send without an acknowledgement, got {result:?}"
        );
        assert!(
            elapsed >= Duration::from_secs(1) && elapsed < Duration::from_secs(10),
            "the send ends at the configured budget of 1s, got {elapsed:?}"
        );
        drop(staged);
    }

    /// One observed send of a plain message to a peer of a fresh identity
    /// that `router` trusts at `address`: what the send answered, and
    /// whether it ever held a connection to the peer.
    #[cfg(not(target_arch = "wasm32"))]
    async fn observed_send_to(router: &Router, address: &str) -> (Result<(), SendError>, bool) {
        let peer_pubkey = Keypair::generate().public_key();
        router
            .add_trusted_peer_for_source(
                peer("observed", peer_pubkey.0, address),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");
        let connection = ConnectionOfASend::default();
        let result = router
            .send_with_extras_observed(
                peer_pubkey.to_peer_id(),
                Uuid::new_v4(),
                plain_message("observed".to_string()),
                None,
                None,
                SignedKindExtras::default(),
                &connection,
            )
            .await
            .map(|_sent| ());
        (result, connection.was_made())
    }

    /// A dial that is refused made no connection: the error is the one such
    /// a send always answered, and the send is marked as never connected.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_send_whose_dial_is_refused_never_held_a_connection() {
        let router = test_router();
        let closed = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a port to close");
        let address = format!("tcp://{}", closed.local_addr().expect("listener addr"));
        drop(closed);

        let (result, connected) = observed_send_to(&router, &address).await;

        assert!(
            matches!(
                &result,
                Err(SendError::Io(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused
            ),
            "a refused dial answers the refusal, got {result:?}"
        );
        assert!(!connected, "a refused dial made no connection");
    }

    /// An address that names no port is never dialled.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_send_to_an_address_that_names_no_port_never_held_a_connection() {
        let router = test_router();

        let (result, connected) = observed_send_to(&router, "tcp://127.0.0.1").await;

        assert!(
            matches!(
                &result,
                Err(SendError::Transport(TransportError::InvalidAddress(_)))
            ),
            "an address with no port is refused as invalid, got {result:?}"
        );
        assert!(
            !connected,
            "an address that is never dialled made no connection"
        );
    }

    /// A dial left waiting until the send's budget ends made no connection.
    /// The error stays the one of a missing acknowledgement; the mark tells
    /// it apart from a frame that was written.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_send_whose_dial_is_left_waiting_never_held_a_connection() {
        let router = router_with_a_one_second_send_budget();
        let staged = an_address_that_takes_no_dial().await;

        let (result, connected) = tokio::time::timeout(
            Duration::from_secs(20),
            observed_send_to(&router, &staged.address),
        )
        .await
        .expect("a send whose dial is left waiting ends at its budget");

        assert!(
            matches!(result, Err(SendError::PeerOffline)),
            "a dial left waiting for the whole budget ends as a send without \
             an acknowledgement, got {result:?}"
        );
        assert!(!connected, "a dial that never returned made no connection");
        drop(staged);
    }

    /// Once the peer's address took the connection, the frame may have been
    /// written: a send whose frame was taken and not acknowledged held a
    /// connection, and its outcome is not known.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_send_whose_frame_was_taken_and_not_acknowledged_held_a_connection() {
        let router = test_router();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the peer's address");
        let address = format!("tcp://{}", listener.local_addr().expect("listener addr"));
        let taken = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("the send's connection");
            let mut framed = Framed::new(stream, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            let _frame = framed.next().await.expect("the send's frame");
            // The connection is closed here with nothing written to it.
        });

        let (result, connected) = observed_send_to(&router, &address).await;
        taken.await.expect("the peer took the frame");

        assert!(
            matches!(result, Err(SendError::PeerOffline)),
            "a frame that was taken and not acknowledged ends as a send \
             without an acknowledgement, got {result:?}"
        );
        assert!(connected, "the peer's address took the connection");
    }

    /// A send handed over in process is marked as connected before the
    /// hand-over: nothing is concluded from the absence of a socket.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn a_send_handed_over_in_process_concludes_nothing_from_having_no_socket() {
        let router = test_router();

        let (result, connected) = observed_send_to(
            &router,
            &format!("inproc://observed-nobody-{}", Uuid::new_v4().simple()),
        )
        .await;

        assert!(
            result.is_err(),
            "nobody is registered under the peer's key, got {result:?}"
        );
        assert!(
            connected,
            "an in-process hand-over is never read as a send that made no connection"
        );
    }

    /// The send budget covers the frame write on a real socket: a trusted
    /// peer that takes the connection and never reads leaves a frame larger
    /// than the socket's buffers half written. What ends earlier than it
    /// did: a frame that a slow reader, or a slow link, takes longer than
    /// the budget to take. Such a frame may have arrived in part or whole,
    /// so the outcome is the one of a missing acknowledgement.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_trusted_uds_send_whose_frame_is_not_read_ends_at_the_send_budget() {
        let router = router_with_a_one_second_send_budget();
        let peer_pubkey = Keypair::generate().public_key();
        let dest = peer_pubkey.to_peer_id();
        // A short path: macOS limits a socket path to 103 bytes.
        let socket_path = std::path::PathBuf::from("/tmp")
            .join(format!("rkat-tr-{}.sock", Uuid::new_v4().simple()));
        let listener = tokio::net::UnixListener::bind(&socket_path).expect("bind the peer");
        router
            .add_trusted_peer_for_source(
                peer(
                    "never-reads",
                    peer_pubkey.0,
                    &format!("uds://{}", socket_path.display()),
                ),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");
        let never_reads = tokio::spawn(async move {
            let (_never_read, _) = listener.accept().await.expect("accept the send");
            std::future::pending::<()>().await;
        });

        let started = tokio::time::Instant::now();
        let outcome = tokio::time::timeout(
            Duration::from_secs(20),
            router.send(dest, plain_message("x".repeat(900 * 1024))),
        )
        .await;
        let elapsed = started.elapsed();
        never_reads.abort();
        let _ = std::fs::remove_file(&socket_path);

        let result = outcome.expect(
            "a send whose frame is not read ends at its budget; \
             it was still writing when the row's own wait of 20s ended",
        );
        assert!(
            matches!(result, Err(SendError::PeerOffline)),
            "a frame not taken within the budget ends as a send without an \
             acknowledgement, got {result:?}"
        );
        assert!(
            elapsed >= Duration::from_secs(1) && elapsed < Duration::from_secs(10),
            "the send ends at the configured budget of 1s, got {elapsed:?}"
        );
    }

    /// The send budget of a trusted route covers the frame write, on a
    /// stream small enough that the row depends on no kernel buffer size: a
    /// frame the peer never takes ends the send exactly at the budget, as a
    /// send without an acknowledgement. A response is written here, the kind
    /// that waits for no acknowledgement, so the write is all there is.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn a_trusted_route_frame_write_that_is_not_taken_ends_at_the_send_budget() {
        let router = test_router();
        let send_budget = Duration::from_secs(router.config.ack_timeout_secs);
        let recipient = Keypair::generate().public_key();
        let (mut sender, _never_reads) = tokio::io::duplex(1024);
        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: router.keypair.public_key(),
            to: recipient,
            kind: response_kind(&"x".repeat(900 * 1024)),
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        envelope.sign(&router.keypair);

        let started = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            send_budget * 20,
            run_socket_route_operation("tcp://trusted-peer:4311", false, send_budget, async {
                router
                    .send_on_stream(
                        &mut sender,
                        EnvelopeFrame::from_envelope(envelope),
                        false,
                        &mut None,
                    )
                    .await
            }),
        )
        .await
        .expect(
            "a frame the peer never takes ends the send at its budget; \
             it was still being written when the row's own wait ended",
        );

        assert!(
            matches!(result, Err(SendError::PeerOffline)),
            "a frame not taken within the budget ends as a send without an \
             acknowledgement, got {result:?}"
        );
        assert_eq!(
            started.elapsed(),
            send_budget,
            "the write ends at the send budget"
        );
    }

    /// The wait for the acknowledgement is part of the send's one budget
    /// and not a new wait that begins when the frame is written. Here the
    /// peer takes the frame after two thirds of the budget and never
    /// acknowledges it: the send ends at the budget, where it used to end a
    /// whole acknowledgement wait after the write.
    ///
    /// What ends earlier than it did: a send whose dial, frame write and
    /// acknowledgement wait each fit the budget and together pass it.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn a_trusted_route_acknowledgement_wait_ends_at_the_sends_one_budget() {
        let router = test_router();
        let send_budget = Duration::from_secs(router.config.ack_timeout_secs);
        let recipient = Keypair::generate().public_key();
        let (mut sender, receiver) = tokio::io::duplex(1024);
        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: router.keypair.public_key(),
            to: recipient,
            kind: plain_message("x".repeat(900 * 1024)),
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        envelope.sign(&router.keypair);
        let frame_taken_after = send_budget * 2 / 3;
        let slow_reader = tokio::spawn(async move {
            tokio::time::sleep(frame_taken_after).await;
            let mut framed = Framed::new(receiver, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            let _frame = framed.next().await;
            std::future::pending::<()>().await;
        });

        let started = tokio::time::Instant::now();
        let result = tokio::time::timeout(
            send_budget * 20,
            run_socket_route_operation("tcp://trusted-peer:4311", false, send_budget, async {
                router
                    .send_on_stream(
                        &mut sender,
                        EnvelopeFrame::from_envelope(envelope),
                        true,
                        &mut None,
                    )
                    .await
            }),
        )
        .await
        .expect("a send that is never acknowledged ends");
        let elapsed = started.elapsed();
        slow_reader.abort();

        assert!(
            matches!(result, Err(SendError::PeerOffline)),
            "a send that is not acknowledged within the budget ends as a send \
             without an acknowledgement, got {result:?}"
        );
        assert_eq!(
            elapsed, send_budget,
            "the send ends at its one budget, not a whole acknowledgement wait \
             after a frame that was taken {frame_taken_after:?} into it"
        );
    }

    /// A budget of zero is not a wait of no length: a router configured
    /// with `ack_timeout_secs` 0 waits for no acknowledgement, and its dial
    /// and its frame write run with no bound, as they did before the send
    /// budget. The dial here takes a moment, as a dial on a network does; a
    /// wait of no length would end the send in that moment as a send
    /// without an acknowledgement, with nothing written.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test(start_paused = true)]
    async fn a_send_budget_of_zero_leaves_the_dial_and_the_frame_write_unbounded() {
        let router = test_router();
        let recipient = Keypair::generate().public_key();
        let (mut sender, receiver) = tokio::io::duplex(1024);
        let mut envelope = Envelope {
            id: Uuid::new_v4(),
            from: router.keypair.public_key(),
            to: recipient,
            kind: response_kind("zero budget"),
            sig: crate::identity::Signature::new([0u8; 64]),
        };
        envelope.sign(&router.keypair);
        let sent_id = envelope.id;
        let peer_task = tokio::spawn(async move {
            let mut framed = Framed::new(receiver, TransportCodec::new(DEFAULT_MAX_MESSAGE_BYTES));
            framed
                .next()
                .await
                .expect("the peer receives a frame")
                .expect("the frame decodes")
                .envelope
                .id
        });

        let dial_takes = Duration::from_millis(50);
        let result = tokio::time::timeout(
            Duration::from_mins(10),
            run_socket_route_operation("tcp://trusted-peer:4311", false, Duration::ZERO, async {
                tokio::time::sleep(dial_takes).await;
                router
                    .send_on_stream(
                        &mut sender,
                        EnvelopeFrame::from_envelope(envelope),
                        false,
                        &mut None,
                    )
                    .await
            }),
        )
        .await
        .expect("a send under a budget of zero ends");

        let outcome = result.expect(
            "under a budget of zero the send is still dialled and its frame \
             written: zero is no wait for an acknowledgement, not a wait of \
             no length",
        );
        assert_eq!(
            outcome.delivery,
            meerkat_core::comms::PeerDeliveryOutcome::Queued
        );
        assert_eq!(
            peer_task.await.expect("the peer's task"),
            sent_id,
            "the frame reached the peer"
        );
    }

    /// The most one message to a peer carries is the limit this router's own
    /// frame check refuses a send at: the configured limit where that is
    /// lower than the transport's, for a peer reached over a socket. A peer
    /// of this process has none, and a peer this router holds no trusted
    /// route to has none to tell.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn the_bound_of_one_message_is_the_limit_the_frame_check_refuses_a_send_at() {
        let (_inbox, inbox_sender) = Inbox::new_transport_only();
        let router = Router::new(
            Keypair::generate(),
            CommsConfig {
                max_message_bytes: 4096,
                ..CommsConfig::default()
            },
            inbox_sender,
            true,
        );
        let over_a_socket = Keypair::generate().public_key();
        let in_process = Keypair::generate().public_key();
        for (name, pubkey, address) in [
            ("over-a-socket", over_a_socket, "tcp://127.0.0.1:9"),
            ("in-process", in_process, "inproc://in-process"),
        ] {
            router
                .add_trusted_peer_for_source(
                    peer(name, pubkey.0, address),
                    GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                    false,
                )
                .expect("trust add");
        }

        assert_eq!(
            router.one_message_bound(&over_a_socket.to_peer_id()),
            Some(4096)
        );
        assert_eq!(router.one_message_bound(&in_process.to_peer_id()), None);
        assert_eq!(
            router.one_message_bound(&Keypair::generate().public_key().to_peer_id()),
            None
        );

        // The frame check refuses at the same number, before any dial.
        let refused = router
            .send(over_a_socket.to_peer_id(), plain_message("a".repeat(8192)))
            .await;
        match refused {
            Err(SendError::MessageTooLarge { limit_bytes, .. }) => assert_eq!(limit_bytes, 4096),
            other => panic!(
                "a message over the configured limit is refused as too large: {:?}",
                other.map(|outcome| outcome.delivery)
            ),
        }
    }

    /// A status question on a trusted TCP route has the send budget too,
    /// over its dial, its frame and its wait for the answer. A dial left
    /// waiting reached nobody: the asker reads `PeerNotReachable` at the
    /// budget. Before the bound it waited as long as the operating system
    /// lets a connect wait.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_status_question_whose_dial_is_left_waiting_ends_at_the_send_budget() {
        let router = router_with_a_one_second_send_budget();
        let peer_pubkey = Keypair::generate().public_key();
        let dest = peer_pubkey.to_peer_id();
        let staged = an_address_that_takes_no_dial().await;
        router
            .add_trusted_peer_for_source(
                peer("takes-no-dial", peer_pubkey.0, &staged.address),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("trust add");

        let started = tokio::time::Instant::now();
        let answer = tokio::time::timeout(
            Duration::from_secs(20),
            router.ask_send_status(dest, Uuid::new_v4()),
        )
        .await
        .expect(
            "a status question whose dial is left waiting ends at the send budget; \
             it was still dialling when the row's own wait of 20s ended",
        );
        let elapsed = started.elapsed();

        assert!(
            matches!(
                answer,
                Err(meerkat_core::PeerSendUnanswered::PeerNotReachable)
            ),
            "a dial that never completed reached nobody, got {answer:?}"
        );
        assert!(
            elapsed >= Duration::from_secs(1) && elapsed < Duration::from_secs(10),
            "the question ends at the configured budget of 1s, got {elapsed:?}"
        );
        drop(staged);
    }
}
