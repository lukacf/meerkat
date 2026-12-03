//! A sender's read of its own send, at the transport.
//!
//! The asking side is a real [`Router`] with the receiver as a trusted peer
//! at a TCP address. The receiving side is the listener's own connection
//! handler over a real socket, with a classified inbox and a source standing
//! in for the runtime's input rows: it answers by (verified sender, envelope
//! id) and records every lookup made of it.
//!
//! A status question is a read of the sender's own send, not a message to
//! the agent and not an envelope: it travels in a signed frame of its own
//! type. It is answered on the connection that carried it; nothing is
//! delivered to the receiving member and nothing is queued for it, so the
//! receiver's inbox (entries, claims and every counter) is the same after
//! the question as before it. Neither half of a read can be offered to the
//! inbox seam or sent as a message at all: both take envelopes only.

use crate::classify::IngressClassificationContext;
use crate::identity::{Keypair, PubKey, Signature};
use crate::inbox::{DropReason, Inbox, InboxSender};
use crate::io_task::{IoTaskError, handle_tcp_connection};
use crate::router::{CommsConfig, Router};
use crate::transport::codec::{EnvelopeFrame, TransportCodec};
use crate::transport::send_status_frame::{
    PeerFrame, PeerFrameCodec, ReceivedSendStatusFrame, SendStatusBody, SendStatusFrame,
};
use crate::trust::{TrustEntry, TrustStore};
use crate::types::{Envelope, MessageKind, SendStatusAnswer};
use futures::{SinkExt, StreamExt};
use meerkat_core::comms::{GeneratedCommsTrustAuthoritySourceKind, PeerId};
use meerkat_core::interaction::PeerIngressQueueSnapshot;
use meerkat_core::{
    PeerSendState, PeerSendUnanswered, ReceivedPeerInputStatus, ReceivedPeerInputStatusSource,
};
use parking_lot::{Mutex, RwLock};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio_util::codec::{Framed, FramedRead};
use uuid::Uuid;

/// Bound for steps that must happen promptly; it only turns a hang into a
/// failure.
const STEP: Duration = Duration::from_secs(15);

const MAX_FRAME: u32 = 1_048_576;

/// The receiving runtime's input rows as far as a status read sees them:
/// the inputs it admitted, by verified sender and envelope id, and every
/// lookup made.
#[derive(Default)]
struct Rows {
    admitted: Mutex<Vec<(PeerId, Uuid, ReceivedPeerInputStatus)>>,
    lookups: Mutex<Vec<(PeerId, Uuid)>>,
}

impl Rows {
    fn admit(&self, sender: PeerId, envelope_id: Uuid, status: ReceivedPeerInputStatus) {
        let mut admitted = self.admitted.lock();
        admitted.retain(|(s, id, _)| !(*s == sender && *id == envelope_id));
        admitted.push((sender, envelope_id, status));
    }

    fn lookups(&self) -> Vec<(PeerId, Uuid)> {
        self.lookups.lock().clone()
    }

    #[cfg(feature = "workspace-tests")]
    fn forget_all(&self) {
        self.admitted.lock().clear();
    }
}

#[async_trait::async_trait]
impl ReceivedPeerInputStatusSource for Rows {
    async fn received_peer_input_status(
        &self,
        sender: PeerId,
        envelope_id: Uuid,
    ) -> Option<ReceivedPeerInputStatus> {
        self.lookups.lock().push((sender, envelope_id));
        self.admitted
            .lock()
            .iter()
            .find(|(s, id, _)| *s == sender && *id == envelope_id)
            .map(|(_, _, status)| *status)
    }
}

fn queued(for_ms: u64) -> ReceivedPeerInputStatus {
    ReceivedPeerInputStatus::new(PeerSendState::Queued, Some(for_ms))
}

fn trust_entry(name: &str, pubkey: PubKey, address: &str) -> TrustEntry {
    TrustEntry {
        peer_id: pubkey.to_peer_id(),
        name: meerkat_core::comms::PeerName::new(name).expect("valid peer name"),
        pubkey,
        address: meerkat_core::comms::PeerAddress::parse(address).expect("valid peer address"),
        meta: crate::PeerMeta::default(),
    }
}

/// A receiving identity: its key, its classified inbox, the peers it trusts
/// and its listener.
struct Receiver {
    keypair: Keypair,
    inbox: Inbox,
    sender: InboxSender,
    trusted: Arc<RwLock<TrustStore>>,
    listener: TcpListener,
    address: String,
    rows: Arc<Rows>,
    require_peer_auth: bool,
}

impl Receiver {
    /// A receiver whose inbox requires peer auth, with its runtime's source
    /// installed.
    async fn with_source() -> Self {
        let receiver = Self::without_source().await;
        receiver
            .sender
            .install_send_status_source(receiver.rows.clone());
        receiver
    }

    async fn without_source() -> Self {
        Self::new(true).await
    }

    /// A receiver that checks no signature and trusts nobody by name: the
    /// open mode (`require_peer_auth = false`), with its source installed.
    async fn open_with_source() -> Self {
        let receiver = Self::new(false).await;
        receiver
            .sender
            .install_send_status_source(receiver.rows.clone());
        receiver
    }

    async fn new(require_peer_auth: bool) -> Self {
        let trusted = Arc::new(RwLock::new(TrustStore::new()));
        // No machine handle: a status read never reaches classification, and
        // these rows hand the inbox nothing else that would.
        let (inbox, sender) = Inbox::new_classified(Arc::new(IngressClassificationContext {
            require_peer_auth,
            trusted_peers: trusted.clone(),
            peer_comms_handle: Arc::new(RwLock::new(None)),
            inproc_namespace: None,
            durable_runtime_consumer: true,
        }));
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener binds");
        let address = format!(
            "tcp://{}",
            listener.local_addr().expect("the listener has an address")
        );
        Self {
            keypair: Keypair::generate(),
            inbox,
            sender,
            trusted,
            listener,
            address,
            rows: Arc::new(Rows::default()),
            require_peer_auth,
        }
    }

    fn peer_id(&self) -> PeerId {
        self.keypair.public_key().to_peer_id()
    }

    fn trust(&self, name: &str, pubkey: PubKey) {
        self.trusted
            .write()
            .insert(trust_entry(name, pubkey, "tcp://127.0.0.1:4200"))
            .expect("the receiver trusts the peer");
    }

    /// Everything the receiving member's inbox holds and counts.
    fn surface(&self) -> (Option<PeerIngressQueueSnapshot>, Option<u64>) {
        (self.inbox.classified_snapshot(), self.inbox.dropped_count())
    }

    /// Accept one connection and handle it as the listener does.
    async fn serve_one(&self) -> Result<(), IoTaskError> {
        let (stream, source) = tokio::time::timeout(STEP, self.listener.accept())
            .await
            .expect("a connection arrives")
            .expect("the connection is accepted");
        tokio::time::timeout(
            STEP,
            handle_tcp_connection(
                stream,
                source,
                self.require_peer_auth,
                &self.keypair,
                &self.sender,
            ),
        )
        .await
        .expect("the connection is handled")
    }
}

/// The one answer frame in what a receiver wrote back: the id it replies to
/// and the answer's value.
async fn one_answer(bytes: &[u8]) -> (ReceivedSendStatusFrame, Uuid, SendStatusAnswer) {
    let mut framed = FramedRead::new(bytes, PeerFrameCodec::new(MAX_FRAME));
    let frame = framed
        .next()
        .await
        .expect("one answer frame")
        .expect("the answer decodes");
    assert!(framed.next().await.is_none(), "exactly one frame");
    let received = match frame {
        PeerFrame::SendStatus(received) => Some(received),
        PeerFrame::Envelope(_) => None,
    }
    .expect("the answer is a status frame, not an envelope");
    let (in_reply_to, answer) = match received.frame.send_status {
        SendStatusBody::Answer {
            in_reply_to,
            answer,
        } => Some((in_reply_to, answer)),
        SendStatusBody::Query { .. } => None,
    }
    .expect("the frame is an answer");
    (received, in_reply_to, answer)
}

/// A router that trusts `receiver_key` at `address` and signs what it sends.
fn asker_of(receiver_key: PubKey, address: &str) -> Router {
    asker_with_a_budget_of(5, receiver_key, address)
}

/// The same router with `ack_timeout_secs` as its send budget.
fn asker_with_a_budget_of(ack_timeout_secs: u64, receiver_key: PubKey, address: &str) -> Router {
    let (_inbox, inbox_sender) = Inbox::new_transport_only();
    let router = Router::new(
        Keypair::generate(),
        CommsConfig {
            ack_timeout_secs,
            ..CommsConfig::default()
        },
        inbox_sender,
        true,
    );
    router
        .add_trusted_peer_for_source(
            trust_entry("receiver", receiver_key, address),
            GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
            false,
        )
        .expect("the asker trusts the receiver");
    router
}

fn asker_key(router: &Router) -> PubKey {
    router.keypair_arc().public_key()
}

fn signed(from: &Keypair, to: PubKey, kind: MessageKind) -> Envelope {
    let mut envelope = Envelope {
        id: Uuid::new_v4(),
        from: from.public_key(),
        to,
        kind,
        sig: Signature::new([0u8; 64]),
    };
    envelope.sign(from);
    envelope
}

/// The question `from` signs about the input it sent `to` as `envelope_id`.
fn asks(from: &Keypair, to: PubKey, envelope_id: Uuid) -> SendStatusFrame {
    SendStatusFrame::signed(from, to, SendStatusBody::Query { envelope_id })
}

/// Write one status frame to the receiver's listener and read everything it
/// writes back until it closes the connection.
async fn write_frame_and_read_all(address: &str, frame: SendStatusFrame) -> Vec<u8> {
    let socket = address.trim_start_matches("tcp://");
    let stream = TcpStream::connect(socket)
        .await
        .expect("the receiver's listener is reachable");
    let mut framed = Framed::new(stream, PeerFrameCodec::new(MAX_FRAME));
    framed.send(frame).await.expect("the frame is written");
    let mut stream = framed.into_inner();
    let mut bytes = Vec::new();
    tokio::time::timeout(STEP, stream.read_to_end(&mut bytes))
        .await
        .expect("the receiver closes the connection")
        .expect("the connection reads to its end");
    bytes
}

/// ANSWERED ON ITS OWN CONNECTION. A trusted sender asks about the input it
/// sent. The receiver looks the row up under the question's verified signer
/// and answers with one signed frame on the same connection: the state and,
/// while queued, the age. The question was a read: the receiving member's
/// inbox holds and counts exactly what it did before.
#[tokio::test]
async fn a_status_question_over_a_socket_is_answered_on_its_connection_and_queues_nothing() {
    let receiver = Receiver::with_source().await;
    let asker = asker_of(receiver.keypair.public_key(), &receiver.address);
    receiver.trust("asker", asker_key(&asker));
    let asker_id = asker_key(&asker).to_peer_id();
    let envelope_id = Uuid::new_v4();
    receiver.rows.admit(asker_id, envelope_id, queued(1_500));
    let before = receiver.surface();

    let (served, answer) = tokio::join!(
        receiver.serve_one(),
        asker.ask_send_status(receiver.peer_id(), envelope_id)
    );
    served.expect("a status question is handled without a fault");
    assert_eq!(answer, Ok(Some(queued(1_500))));
    assert_eq!(
        receiver.rows.lookups(),
        vec![(asker_id, envelope_id)],
        "one lookup, under the verified signer of the question"
    );
    assert_eq!(
        receiver.surface(),
        before,
        "a status question leaves the receiver's inbox as it was: nothing delivered, queued, \
         claimed or counted"
    );

    // A state that is not queued carries no age over the wire.
    let finished = ReceivedPeerInputStatus::new(PeerSendState::Finished, None);
    receiver.rows.admit(asker_id, envelope_id, finished);
    let (served, answer) = tokio::join!(
        receiver.serve_one(),
        asker.ask_send_status(receiver.peer_id(), envelope_id)
    );
    served.expect("the second question is handled");
    assert_eq!(answer, Ok(Some(finished)));
    assert_eq!(receiver.surface(), before);
}

/// ONLY ITS OWN SENDS. A second trusted peer asks with the id of the first
/// peer's send. The receiver looks rows up under the asker's own verified
/// id, so the answer is "not known": the same typed answer, and the same
/// wire content, as for an id nobody ever sent.
#[tokio::test]
async fn an_input_another_peer_sent_answers_exactly_as_an_id_nobody_sent() {
    let receiver = Receiver::with_source().await;
    let owner = Keypair::generate();
    let other = Keypair::generate();
    receiver.trust("owner", owner.public_key());
    receiver.trust("other", other.public_key());
    let owners_send = Uuid::new_v4();
    receiver
        .rows
        .admit(owner.public_key().to_peer_id(), owners_send, queued(40));
    let before = receiver.surface();

    let mut answers = Vec::new();
    for asked in [owners_send, Uuid::new_v4()] {
        let query = asks(&other, receiver.keypair.public_key(), asked);
        let query_id = query.id;
        let (served, bytes) = tokio::join!(
            receiver.serve_one(),
            write_frame_and_read_all(&receiver.address, query)
        );
        served.expect("the question is handled");
        let (received, in_reply_to, answer) = one_answer(&bytes).await;
        assert!(received.verify_signature(), "the answer is signed");
        assert_eq!(received.frame.from, receiver.keypair.public_key());
        assert_eq!(received.frame.to, other.public_key());
        assert_eq!(in_reply_to, query_id);
        answers.push(serde_json::to_vec(&answer).expect("json"));
    }
    assert_eq!(
        answers[0],
        serde_json::to_vec(&SendStatusAnswer::NotKnown).expect("json"),
        "another peer's send is not known to this asker"
    );
    assert_eq!(
        answers[0], answers[1],
        "another peer's send and no send at all answer byte-equal"
    );
    assert_eq!(receiver.surface(), before);
}

/// AN ASKER THE RECEIVER DOES NOT TRUST IS SENT NOTHING. Two scenes differ
/// only in whether the receiver holds an input under the asked id. In both,
/// the untrusted asker's signed question gets no frame at all, the rows are
/// never looked at, and the asker reads the same typed reason, so the read
/// tells it nothing about what the receiver holds.
#[tokio::test]
async fn an_untrusted_asker_reads_the_same_nothing_whether_or_not_the_input_exists() {
    let mut scenes = Vec::new();
    for input_exists in [true, false] {
        let receiver = Receiver::with_source().await;
        let owner = Keypair::generate();
        receiver.trust("owner", owner.public_key());
        let asked = Uuid::new_v4();
        if input_exists {
            receiver
                .rows
                .admit(owner.public_key().to_peer_id(), asked, queued(40));
        }
        let before = receiver.surface();

        // The stranger even signs as itself and names the owner's id.
        let stranger = Keypair::generate();
        let query = asks(&stranger, receiver.keypair.public_key(), asked);
        let (served, bytes) = tokio::join!(
            receiver.serve_one(),
            write_frame_and_read_all(&receiver.address, query)
        );
        assert!(
            matches!(
                served,
                Err(IoTaskError::IngressDropped(DropReason::UntrustedSender))
            ),
            "the receiver records a refused untrusted sender: {served:?}"
        );

        // The same through a router of a session that trusts the receiver
        // and is not trusted back.
        let untrusted = asker_of(receiver.keypair.public_key(), &receiver.address);
        let (served, answer) = tokio::join!(
            receiver.serve_one(),
            untrusted.ask_send_status(receiver.peer_id(), asked)
        );
        assert!(matches!(
            served,
            Err(IoTaskError::IngressDropped(DropReason::UntrustedSender))
        ));

        // In process the same rule holds at the inbox: an asker the inbox
        // does not trust is not answered, whatever the caller's transport
        // requires.
        for transport_requires_auth in [true, false] {
            assert_eq!(
                receiver
                    .sender
                    .answer_send_status(&stranger.public_key(), asked, transport_requires_auth)
                    .await,
                None
            );
        }

        assert!(
            receiver.rows.lookups().is_empty(),
            "the rows are never looked at for an untrusted asker"
        );
        assert_eq!(receiver.surface(), before);
        scenes.push((bytes, answer));
    }
    assert!(scenes[0].0.is_empty(), "no frame for an untrusted asker");
    assert_eq!(
        scenes[0], scenes[1],
        "with and without the input, the untrusted asker reads byte-equal"
    );
    assert_eq!(scenes[0].1, Err(PeerSendUnanswered::PeerCannotAnswer));
}

/// NO SOURCE. A receiver whose host installed no source answers, signed,
/// that it cannot answer; the asker reads that typed reason and no state.
#[tokio::test]
async fn a_receiver_without_a_source_says_it_cannot_answer() {
    let receiver = Receiver::without_source().await;
    let asker = asker_of(receiver.keypair.public_key(), &receiver.address);
    receiver.trust("asker", asker_key(&asker));
    let before = receiver.surface();

    let (served, answer) = tokio::join!(
        receiver.serve_one(),
        asker.ask_send_status(receiver.peer_id(), Uuid::new_v4())
    );
    served.expect("the question is handled");
    assert_eq!(answer, Err(PeerSendUnanswered::PeerCannotAnswer));
    assert_eq!(receiver.surface(), before);

    // An inbox with no admission authority at all answers the same.
    let (_inbox, transport_only) = Inbox::new_transport_only();
    assert_eq!(
        transport_only
            .answer_send_status(&asker_key(&asker), Uuid::new_v4(), true)
            .await,
        Some(SendStatusAnswer::CannotAnswer)
    );
}

/// NEVER INGRESS. An answer that arrives as a frame of its own answers
/// nothing and reaches no inbox: the receiver refuses the frame, writes
/// nothing back, looks at no row and its inbox is as it was. (A status frame
/// is not an envelope, so neither half of a read can be offered to the inbox
/// seam at all: that seam takes envelopes only.)
#[tokio::test]
async fn a_stray_answer_frame_answers_nothing_and_reaches_no_inbox() {
    let receiver = Receiver::with_source().await;
    let peer = Keypair::generate();
    receiver.trust("peer", peer.public_key());
    let before = receiver.surface();

    let stray_answer = SendStatusFrame::signed(
        &peer,
        receiver.keypair.public_key(),
        SendStatusBody::Answer {
            in_reply_to: Uuid::new_v4(),
            answer: SendStatusAnswer::Known { status: queued(7) },
        },
    );
    let (served, bytes) = tokio::join!(
        receiver.serve_one(),
        write_frame_and_read_all(&receiver.address, stray_answer)
    );
    assert!(
        matches!(
            served,
            Err(IoTaskError::IngressDropped(
                DropReason::ClassificationRejected
            ))
        ),
        "a stray answer is a refused frame: {served:?}"
    );
    assert!(bytes.is_empty(), "nothing is written back, not even an ack");
    assert!(receiver.rows.lookups().is_empty());
    assert_eq!(
        receiver.surface(),
        before,
        "a stray answer never reaches the inbox"
    );
}

/// A FRAME THAT DOES NOT VERIFY, OR IS ADDRESSED ELSEWHERE, IS REFUSED LIKE
/// AN ENVELOPE. Under peer auth a question whose signature does not cover
/// what it carries gets no frame and no lookup, and so does a signed
/// question addressed to a key the listener does not serve.
#[tokio::test]
async fn a_question_that_does_not_verify_or_is_addressed_elsewhere_is_refused() {
    let receiver = Receiver::with_source().await;
    let peer = Keypair::generate();
    receiver.trust("peer", peer.public_key());
    let asked = Uuid::new_v4();
    receiver
        .rows
        .admit(peer.public_key().to_peer_id(), asked, queued(3));
    let before = receiver.surface();

    // Signed for one id, then altered to ask for another.
    let mut altered = asks(&peer, receiver.keypair.public_key(), Uuid::new_v4());
    altered.send_status = SendStatusBody::Query { envelope_id: asked };
    let (served, bytes) = tokio::join!(
        receiver.serve_one(),
        write_frame_and_read_all(&receiver.address, altered)
    );
    assert!(
        matches!(served, Err(IoTaskError::InvalidSignature { .. })),
        "an altered question does not verify: {served:?}"
    );
    assert!(bytes.is_empty());

    let elsewhere = asks(&peer, Keypair::generate().public_key(), asked);
    let (served, bytes) = tokio::join!(
        receiver.serve_one(),
        write_frame_and_read_all(&receiver.address, elsewhere)
    );
    assert!(
        matches!(served, Err(IoTaskError::Misaddressed { .. })),
        "a question for another identity is misaddressed: {served:?}"
    );
    assert!(bytes.is_empty());

    assert!(receiver.rows.lookups().is_empty());
    assert_eq!(receiver.surface(), before);
}

/// What a peer's listener writes back for a question it read.
enum Sent {
    Status(SendStatusFrame),
    Envelope(Envelope),
}

type Reply = Box<dyn Fn(&SendStatusFrame) -> Sent + Send + Sync>;

fn answers(
    from: &Keypair,
    to: PubKey,
    in_reply_to: Uuid,
    answer: SendStatusAnswer,
) -> SendStatusFrame {
    SendStatusFrame::signed(
        from,
        to,
        SendStatusBody::Answer {
            in_reply_to,
            answer,
        },
    )
}

/// The asking router takes one frame as the answer only when it is a status
/// answer to this very question, signed by the peer the question went to and
/// addressed to the asker. Anything else on the connection is no answer.
#[tokio::test]
async fn the_asker_takes_only_the_addressed_peers_signed_answer_to_its_question() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = format!("tcp://{}", listener.local_addr().expect("address"));
    let peer = Keypair::generate();
    let impostor = Keypair::generate();
    let asker = asker_of(peer.public_key(), &address);
    let asker_pubkey = asker_key(&asker);
    let known = SendStatusAnswer::Known { status: queued(9) };

    let cases: Vec<(&str, Reply, bool)> = vec![
        (
            "the peer's signed answer to this question",
            Box::new({
                let peer = peer.clone();
                move |query: &SendStatusFrame| {
                    Sent::Status(answers(&peer, query.from, query.id, known))
                }
            }),
            true,
        ),
        (
            "an answer signed by another key",
            Box::new({
                let impostor = impostor.clone();
                move |query: &SendStatusFrame| {
                    Sent::Status(answers(&impostor, query.from, query.id, known))
                }
            }),
            false,
        ),
        (
            "an answer that names the peer and carries another key's signature",
            Box::new({
                let impostor = impostor.clone();
                let peer_pubkey = peer.public_key();
                move |query: &SendStatusFrame| {
                    let mut forged = answers(&impostor, query.from, query.id, known);
                    forged.from = peer_pubkey;
                    Sent::Status(forged)
                }
            }),
            false,
        ),
        (
            "the peer's answer to another question",
            Box::new({
                let peer = peer.clone();
                move |query: &SendStatusFrame| {
                    Sent::Status(answers(&peer, query.from, Uuid::new_v4(), known))
                }
            }),
            false,
        ),
        (
            "the peer's answer addressed to another identity",
            Box::new({
                let peer = peer.clone();
                let elsewhere = impostor.public_key();
                move |query: &SendStatusFrame| {
                    Sent::Status(answers(&peer, elsewhere, query.id, known))
                }
            }),
            false,
        ),
        (
            "the peer's own question in place of an answer",
            Box::new({
                let peer = peer.clone();
                move |query: &SendStatusFrame| Sent::Status(asks(&peer, query.from, query.id))
            }),
            false,
        ),
        (
            "the peer's ack of the question, an envelope",
            Box::new({
                let peer = peer.clone();
                move |query: &SendStatusFrame| {
                    Sent::Envelope(signed(
                        &peer,
                        query.from,
                        MessageKind::Ack {
                            in_reply_to: query.id,
                        },
                    ))
                }
            }),
            false,
        ),
    ];

    for (case, reply, taken) in cases {
        let asked = Uuid::new_v4();
        let peer_side = async {
            let (stream, _) = tokio::time::timeout(STEP, listener.accept())
                .await
                .expect("the question arrives")
                .expect("accept");
            let mut framed = Framed::new(stream, PeerFrameCodec::new(MAX_FRAME));
            let query = match framed
                .next()
                .await
                .expect("one frame")
                .expect("the question decodes")
            {
                PeerFrame::SendStatus(query) => Some(query),
                PeerFrame::Envelope(_) => None,
            }
            .expect("the question is a status frame, not an envelope");
            assert!(query.verify_signature(), "{case}: the question is signed");
            assert_eq!(query.frame.from, asker_pubkey, "{case}");
            assert_eq!(
                query.frame.send_status,
                SendStatusBody::Query { envelope_id: asked },
                "{case}: the question names the asked id and nothing else"
            );
            match reply(&query.frame) {
                Sent::Status(frame) => framed.send(frame).await,
                Sent::Envelope(envelope) => {
                    framed.send(EnvelopeFrame::from_envelope(envelope)).await
                }
            }
            .expect("the reply is written");
        };
        let ((), answer) = tokio::join!(
            peer_side,
            asker.ask_send_status(peer.public_key().to_peer_id(), asked)
        );
        if taken {
            assert_eq!(answer, Ok(Some(queued(9))), "{case}");
        } else {
            assert_eq!(
                answer,
                Err(PeerSendUnanswered::PeerCannotAnswer),
                "{case} is no answer"
            );
        }
    }
}

/// A RECEIVER THAT READS ONLY ENVELOPES. Every release before this read
/// existed reads one frame through the envelope codec as the first step of
/// its connection handler and ends the connection where that frame does not
/// decode, before anything is verified, resolved or admitted. The status
/// question is not an envelope, so such a receiver fails the frame there and
/// closes; the asker reads the typed "cannot answer", not a state and not a
/// hang.
#[tokio::test]
async fn a_receiver_that_reads_only_envelopes_fails_the_question_and_the_asker_reads_cannot_answer()
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = format!("tcp://{}", listener.local_addr().expect("address"));
    let peer = Keypair::generate();
    let asker = asker_of(peer.public_key(), &address);

    let envelope_only_receiver = async {
        let (stream, _) = tokio::time::timeout(STEP, listener.accept())
            .await
            .expect("the question arrives")
            .expect("accept");
        let mut framed = Framed::new(stream, TransportCodec::new(MAX_FRAME));
        framed
            .next()
            .await
            .expect("one frame")
            .map(|frame| frame.envelope.kind)
        // The connection is dropped here: the handler has ended.
    };
    let (read_as_an_envelope, answer) = tokio::join!(
        envelope_only_receiver,
        asker.ask_send_status(peer.public_key().to_peer_id(), Uuid::new_v4())
    );
    let failed =
        read_as_an_envelope.expect_err("the envelope codec does not decode a status question");
    assert_eq!(failed.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(answer, Err(PeerSendUnanswered::PeerCannotAnswer));
}

/// What a peer that reads only envelopes did with one connection.
#[cfg(feature = "workspace-tests")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnvelopeOnlyPeerSaw {
    /// It decoded an envelope and acknowledged it: the envelope's id.
    Envelope(Uuid),
    /// Its envelope codec did not decode the first frame: it closed the
    /// connection without writing anything.
    ClosedAtDecode,
}

/// One connection at a peer that reads only envelopes, as far as the wire
/// shows such a peer: the first frame goes through the envelope codec; an
/// envelope is acknowledged with the plain signed acknowledgement, and a
/// frame that does not decode ends the connection.
#[cfg(feature = "workspace-tests")]
async fn envelope_only_peer_serves_one(
    listener: &TcpListener,
    peer: &Keypair,
) -> EnvelopeOnlyPeerSaw {
    let (stream, _) = tokio::time::timeout(STEP, listener.accept())
        .await
        .expect("a connection arrives")
        .expect("accept");
    let mut framed = Framed::new(stream, TransportCodec::new(MAX_FRAME));
    match framed.next().await.expect("one frame") {
        Ok(frame) => {
            let envelope = frame.envelope;
            framed
                .send(EnvelopeFrame::from_envelope(signed(
                    peer,
                    envelope.from,
                    MessageKind::Ack {
                        in_reply_to: envelope.id,
                    },
                )))
                .await
                .expect("the acknowledgement is written");
            EnvelopeOnlyPeerSaw::Envelope(envelope.id)
        }
        Err(_) => EnvelopeOnlyPeerSaw::ClosedAtDecode,
    }
}

#[cfg(feature = "workspace-tests")]
fn plain_message(body: &str) -> MessageKind {
    MessageKind::Message {
        body: body.to_string(),
        blocks: None,
        content_taint: None,
        handling_mode: None,
        objective_id: None,
        in_reply_to: None,
    }
}

/// MESSAGES BEFORE AND AFTER THE QUESTION, WITH A PEER THAT READS ONLY
/// ENVELOPES. Hosts are upgraded one at a time, so a session of this build
/// meets such a peer. The question travels on a connection of its own: the
/// peer fails its frame and closes that connection, and the asker reads the
/// typed "cannot answer". No message shares that connection. A message the
/// asker sends before the question and one it sends after are each handed
/// over once on a dial of their own and acknowledged; a message the peer
/// sends before the question and one it sends after are each admitted once
/// by the asker's own listener and acknowledged. The question is not sent
/// again, and nothing reaches the peer a second time.
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn messages_to_and_from_a_peer_that_reads_only_envelopes_arrive_once_before_and_after_the_question()
 {
    // The peer: a key and a listener served one connection at a time.
    let peer = Keypair::generate();
    let peer_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let peer_address = format!("tcp://{}", peer_listener.local_addr().expect("address"));
    let peer_id = peer.public_key().to_peer_id();

    // The asker: one identity with a router for what it sends and asks, and
    // a listener of this build, with a runtime behind its inbox, for what
    // the peer sends it.
    let asker_keypair = Keypair::generate();
    let asker_pubkey = asker_keypair.public_key();
    let (_router_inbox, router_inbox_sender) = Inbox::new_transport_only();
    let asker = Router::new(
        asker_keypair.clone(),
        CommsConfig {
            ack_timeout_secs: 5,
            ..CommsConfig::default()
        },
        router_inbox_sender,
        true,
    );
    asker
        .add_trusted_peer_for_source(
            trust_entry("peer", peer.public_key(), &peer_address),
            GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
            false,
        )
        .expect("the asker trusts the peer");
    let trusted = Arc::new(RwLock::new(TrustStore::new()));
    trusted
        .write()
        .insert(trust_entry("peer", peer.public_key(), &peer_address))
        .expect("the asker's listener trusts the peer");
    let (peer_comms_handle, finalizer) =
        meerkat_runtime::test_peer_comms_handle_and_runtime_finalizer();
    let (asker_inbox, asker_inbox_sender) =
        Inbox::new_classified(Arc::new(IngressClassificationContext {
            require_peer_auth: true,
            trusted_peers: trusted,
            peer_comms_handle: Arc::new(RwLock::new(Some(peer_comms_handle))),
            inproc_namespace: None,
            durable_runtime_consumer: true,
        }));
    let asker_inbox = Arc::new(asker_inbox);
    let asker_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let asker_socket = asker_listener.local_addr().expect("address");

    // The asker's runtime takes what its inbox admits: two messages.
    let admitted = tokio::spawn({
        let inbox = Arc::clone(&asker_inbox);
        async move {
            let mut admitted = 0usize;
            while admitted < 2 {
                if let Some(claimed) = inbox.try_claim_one_classified() {
                    let claim =
                        crate::runtime::comms_runtime::test_peer_ingress_queue_claim(claimed);
                    finalizer
                        .finalize(claim)
                        .await
                        .expect("the runtime admits the exact claim");
                    admitted += 1;
                } else {
                    tokio::task::yield_now().await;
                }
            }
            admitted
        }
    });

    // One message from the peer to the asker's listener: the frame a writer
    // that knows only envelopes sends, and the acknowledgement it reads.
    let peer_sends = |body: &'static str| {
        let peer = peer.clone();
        let asker_keypair = asker_keypair.clone();
        let asker_inbox_sender = asker_inbox_sender.clone();
        let asker_listener = &asker_listener;
        async move {
            let envelope = signed(&peer, asker_pubkey, plain_message(body));
            let sent = envelope.id;
            let writes = async {
                let stream = TcpStream::connect(asker_socket)
                    .await
                    .expect("the asker's listener is reachable");
                let mut framed = Framed::new(stream, TransportCodec::new(MAX_FRAME));
                framed
                    .send(EnvelopeFrame::from_envelope(envelope))
                    .await
                    .expect("the message is written");
                tokio::time::timeout(STEP, framed.next())
                    .await
                    .expect("an acknowledgement arrives in time")
                    .expect("one frame")
                    .expect("the acknowledgement decodes")
            };
            let serves = async {
                let (stream, source) = tokio::time::timeout(STEP, asker_listener.accept())
                    .await
                    .expect("the peer's connection arrives")
                    .expect("accept");
                handle_tcp_connection(stream, source, true, &asker_keypair, &asker_inbox_sender)
                    .await
            };
            let (ack, served) = tokio::join!(writes, serves);
            served.expect("the asker's listener handles the peer's message");
            assert!(
                ack.verify_signature(),
                "{body}: the acknowledgement is signed"
            );
            assert_eq!(ack.envelope.from, asker_pubkey, "{body}");
            assert!(
                matches!(ack.envelope.kind, MessageKind::Ack { in_reply_to } if in_reply_to == sent),
                "{body}: the asker acknowledges this message"
            );
        }
    };

    // Before the question, both ways.
    let (saw_before, sent_before) = tokio::join!(
        envelope_only_peer_serves_one(&peer_listener, &peer),
        asker.send(peer_id, plain_message("before the question"))
    );
    let sent_before = sent_before.expect("the message before the question is handed over");
    assert_eq!(
        sent_before.delivery,
        meerkat_core::comms::PeerDeliveryOutcome::Acked
    );
    assert_eq!(
        saw_before,
        EnvelopeOnlyPeerSaw::Envelope(sent_before.envelope_id)
    );
    peer_sends("from the peer, before the question").await;

    // The question about the message just sent.
    let (saw_question, answer) = tokio::join!(
        envelope_only_peer_serves_one(&peer_listener, &peer),
        asker.ask_send_status(peer_id, sent_before.envelope_id)
    );
    assert_eq!(saw_question, EnvelopeOnlyPeerSaw::ClosedAtDecode);
    assert_eq!(answer, Err(PeerSendUnanswered::PeerCannotAnswer));

    // After the question, both ways: each on a new connection.
    let (saw_after, sent_after) = tokio::join!(
        envelope_only_peer_serves_one(&peer_listener, &peer),
        asker.send(peer_id, plain_message("after the question"))
    );
    let sent_after = sent_after.expect("the message after the question is handed over");
    assert_eq!(
        sent_after.delivery,
        meerkat_core::comms::PeerDeliveryOutcome::Acked
    );
    assert_eq!(
        saw_after,
        EnvelopeOnlyPeerSaw::Envelope(sent_after.envelope_id)
    );
    assert_ne!(sent_before.envelope_id, sent_after.envelope_id);
    peer_sends("from the peer, after the question").await;

    // Nothing more reaches the peer: the question is not asked again and no
    // message is handed over twice. The asker's runtime took exactly the two
    // messages the peer sent, and its inbox holds nothing else.
    assert!(nobody_connects(&peer_listener).await);
    assert_eq!(
        tokio::time::timeout(STEP, admitted)
            .await
            .expect("both messages of the peer are admitted")
            .expect("the admitting task ends"),
        2
    );
    assert!(asker_inbox.try_claim_one_classified().is_none());
}

/// NOT REACHABLE. A peer the session does not trust now is not asked at all,
/// and a trusted peer with no live route or no listener is not reachable:
/// one typed reason, and no state guessed.
#[tokio::test]
async fn a_peer_without_trust_or_a_live_route_is_not_reachable() {
    // Not a trusted peer: nobody is contacted (the listener accepts nothing).
    let receiver = Receiver::with_source().await;
    let asker = asker_of(receiver.keypair.public_key(), &receiver.address);
    let stranger = Keypair::generate().public_key().to_peer_id();
    assert_eq!(
        asker.ask_send_status(stranger, Uuid::new_v4()).await,
        Err(PeerSendUnanswered::PeerNotReachable)
    );
    assert!(receiver.rows.lookups().is_empty());

    // Trusted, at an address nothing listens on.
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        format!("tcp://{}", listener.local_addr().expect("address"))
    };
    let gone = Keypair::generate().public_key();
    let asker = asker_of(gone, &closed);
    assert_eq!(
        asker
            .ask_send_status(gone.to_peer_id(), Uuid::new_v4())
            .await,
        Err(PeerSendUnanswered::PeerNotReachable)
    );

    // Trusted, in process, with no live route published.
    let unpublished = Keypair::generate().public_key();
    let asker = asker_of(unpublished, "inproc://send-status-rows-unpublished");
    assert_eq!(
        asker
            .ask_send_status(unpublished.to_peer_id(), Uuid::new_v4())
            .await,
        Err(PeerSendUnanswered::PeerNotReachable)
    );
}

/// No connection reaches `listener` within a short wait.
#[cfg(feature = "workspace-tests")]
async fn nobody_connects(listener: &TcpListener) -> bool {
    tokio::time::timeout(Duration::from_millis(300), listener.accept())
        .await
        .is_err()
}

/// A source that never answers.
struct NeverAnswers;

#[async_trait::async_trait]
impl ReceivedPeerInputStatusSource for NeverAnswers {
    async fn received_peer_input_status(
        &self,
        _sender: PeerId,
        _envelope_id: Uuid,
    ) -> Option<ReceivedPeerInputStatus> {
        std::future::pending().await
    }
}

/// BOUNDED. An in-process read waits for the receiver no longer than a send
/// waits for it: a receiver whose runtime does not answer within the ack
/// timeout reads as a peer that cannot answer, and the tool call returns.
#[tokio::test]
async fn an_in_process_read_is_bounded_like_a_send() {
    let receiver = Receiver::without_source().await;
    receiver
        .sender
        .install_send_status_source(Arc::new(NeverAnswers));
    let name = format!("send-status-rows-slow-{}", Uuid::new_v4().simple());
    let registered = crate::inproc::InprocRegistry::global().register(
        name.clone(),
        receiver.keypair.public_key(),
        receiver.sender.clone(),
    );
    assert!(
        matches!(registered, crate::inproc::RegistrationOutcome::Registered),
        "the receiver's live route is published"
    );
    let (_inbox, inbox_sender) = Inbox::new_transport_only();
    let router = Router::new(
        Keypair::generate(),
        CommsConfig {
            ack_timeout_secs: 1,
            ..CommsConfig::default()
        },
        inbox_sender,
        true,
    );
    router
        .add_trusted_peer_for_source(
            trust_entry(
                "slow",
                receiver.keypair.public_key(),
                &format!("inproc://{name}"),
            ),
            GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
            false,
        )
        .expect("the asker trusts the receiver");
    receiver.trust("asker", asker_key(&router));

    let answer = tokio::time::timeout(
        Duration::from_secs(8),
        router.ask_send_status(receiver.peer_id(), Uuid::new_v4()),
    )
    .await;
    crate::inproc::InprocRegistry::global().unregister(&receiver.keypair.public_key());
    assert_eq!(
        answer.expect("the read returns within the ack timeout"),
        Err(PeerSendUnanswered::PeerCannotAnswer)
    );
}

/// ZERO BUDGET. A router whose `ack_timeout_secs` is 0 waits no time for the
/// answer over a socket: it writes its question and returns "cannot answer"
/// while the receiver has not served the connection yet. The question was
/// written whole: the receiver serves it afterwards and looks the row up.
///
/// RED: let a zero budget wait for the answer without a bound. Nobody serves
/// the connection while the read is out, and the read does not return.
#[tokio::test]
async fn a_read_with_a_zero_budget_writes_its_question_and_does_not_wait() {
    let receiver = Receiver::with_source().await;
    let asker = asker_with_a_budget_of(0, receiver.keypair.public_key(), &receiver.address);
    let asker_id = asker_key(&asker).to_peer_id();
    receiver.trust("asker", asker_key(&asker));
    let asked = Uuid::new_v4();
    receiver.rows.admit(asker_id, asked, queued(3));

    // The listener is bound and nothing accepts: the dial completes in its
    // queue and the question's frame is written to it.
    let answer = tokio::time::timeout(
        Duration::from_secs(5),
        asker.ask_send_status(receiver.peer_id(), asked),
    )
    .await;
    assert_eq!(
        answer.expect("a read with a zero budget returns without the answer"),
        Err(PeerSendUnanswered::PeerCannotAnswer)
    );
    assert!(
        receiver.rows.lookups().is_empty(),
        "nothing was served while the read was out"
    );

    // The asker has left; what the receiver's write of its answer meets is
    // not this row's fact. That it was asked is.
    let _served = receiver.serve_one().await;
    assert_eq!(
        receiver.rows.lookups(),
        vec![(asker_id, asked)],
        "the question reached the receiver whole"
    );
}

/// OPEN MODE. With `require_peer_auth = false` a receiver checks no
/// signature, as for any ingress in that mode: the asker is the key the
/// question's frame declares. The row is still found only under that
/// key, so a question that declares another key reads "not known".
#[tokio::test]
async fn without_peer_auth_the_asker_is_the_key_the_question_declares() {
    let receiver = Receiver::open_with_source().await;
    let owner = Keypair::generate().public_key();
    let other = Keypair::generate().public_key();
    let asked = Uuid::new_v4();
    receiver.rows.admit(owner.to_peer_id(), asked, queued(5));

    for (declared, expected) in [
        (owner, SendStatusAnswer::Known { status: queued(5) }),
        (other, SendStatusAnswer::NotKnown),
    ] {
        let question = SendStatusFrame::unsigned(
            declared,
            receiver.keypair.public_key(),
            SendStatusBody::Query { envelope_id: asked },
        );
        let (served, bytes) = tokio::join!(
            receiver.serve_one(),
            write_frame_and_read_all(&receiver.address, question)
        );
        served.expect("the question is handled");
        let (_, _, answer) = one_answer(&bytes).await;
        assert_eq!(answer, expected);
    }
    assert_eq!(
        receiver.rows.lookups(),
        vec![(owner.to_peer_id(), asked), (other.to_peer_id(), asked)],
        "each lookup is under the key its question declared"
    );
}

/// THROUGH A SESSION'S COMMS RUNTIME, with its machine's record. An id the
/// session did not send answers "not recorded" and nobody is contacted. A
/// send whose delivery was ambiguous (the peer took the frame and never
/// acknowledged it) is on record: that is the send a session most needs to
/// read, and the read then asks the peer and answers from its row. When the
/// peer then holds the input no more, the read and the tool's answer carry
/// the state it reported before. A request sent with a reserved stream is
/// on record the same way.
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_session_reads_an_ambiguous_send_and_an_id_it_did_not_send_contacts_nobody() {
    use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
    use meerkat_core::{PeerSendAnswer, PeerSendRead};

    let receiver = Receiver::with_source().await;
    let session = SendingSession::wired_to(&receiver).await;
    let sender = Arc::clone(&session.comms);
    let sender_id = session.peer_id();

    let never_sent = CoreCommsRuntime::peer_send_read(sender.as_ref(), Uuid::new_v4())
        .await
        .expect("the read answers");
    assert_eq!(never_sent, PeerSendRead::NotRecorded);
    assert!(
        nobody_connects(&receiver.listener).await,
        "a read of an id the session did not send opens no connection"
    );

    // The send: the peer takes the frame and closes without acknowledging.
    let (taken, sent) = tokio::join!(
        peer_takes_one_frame(&receiver.listener),
        CoreCommsRuntime::send(
            sender.as_ref(),
            meerkat_core::comms::CommsCommand::PeerMessage {
                objective_id: None,
                content_taint: None,
                blocks: None,
                to: meerkat_core::PeerRoute::new(receiver.peer_id()),
                body: "review the draft".to_string(),
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                in_reply_to: None,
            },
        )
    );
    let envelope_id = match sent {
        Err(meerkat_core::comms::SendError::AmbiguousDelivery { envelope_id, .. }) => {
            Some(envelope_id)
        }
        _ => None,
    }
    .expect("a send the peer never acknowledged is an ambiguous delivery");
    assert_eq!(taken, envelope_id, "the peer holds that very envelope");

    receiver.rows.admit(sender_id, envelope_id, queued(25));
    let (served, read) = tokio::join!(
        receiver.serve_one(),
        CoreCommsRuntime::peer_send_read(sender.as_ref(), envelope_id)
    );
    served.expect("the status question is handled");
    let reading = match read.expect("the read answers") {
        PeerSendRead::Recorded(reading) => Some(reading),
        PeerSendRead::NotRecorded => None,
        _ => None,
    }
    .expect("a send with an ambiguous delivery is on record");
    assert_eq!(reading.envelope_id, envelope_id);
    assert_eq!(reading.addressee, receiver.peer_id());
    assert_eq!(reading.answer, PeerSendAnswer::Peer(Some(queued(25))));
    assert_eq!(reading.last_recorded, None, "nothing was on record before");
    assert_eq!(
        receiver.rows.lookups(),
        vec![(sender_id, envelope_id)],
        "one lookup, for the recorded send, under the sending session's key"
    );

    // The peer then holds the input no more. The read says so, and carries
    // what that peer reported before.
    receiver.rows.forget_all();
    let (served, read) = tokio::join!(
        receiver.serve_one(),
        CoreCommsRuntime::peer_send_read(sender.as_ref(), envelope_id)
    );
    served.expect("the second status question is handled");
    let reading = match read.expect("the read answers") {
        PeerSendRead::Recorded(reading) => Some(reading),
        PeerSendRead::NotRecorded => None,
        _ => None,
    }
    .expect("the send stays on record");
    assert_eq!(reading.answer, PeerSendAnswer::Peer(None));
    assert_eq!(reading.last_recorded, Some(PeerSendState::Queued));

    // The tool's answer for that read: the earlier state under a key of its
    // own, and no age and no reason beside it.
    let tool = crate::mcp::tools::ToolContext {
        router: sender.router_arc(),
        trusted_peers: sender.router_arc().trusted_peers_view(),
        runtime: Some(crate::mcp::tools::RuntimeCommsCommandHandle::new(
            Arc::clone(&sender) as Arc<dyn CoreCommsRuntime>,
        )),
    };
    let asked = serde_json::json!({ "envelope_id": envelope_id.to_string() });
    let (served, answered) = tokio::join!(
        receiver.serve_one(),
        crate::mcp::tools::handle_tools_call(&tool, "send_status", &asked)
    );
    served.expect("the tool's status question is handled");
    let answered = answered.expect("the tool answers");
    let sent_at = answered["sent_at"].clone();
    assert!(sent_at.is_string(), "{answered}");
    assert_eq!(
        answered,
        serde_json::json!({
            "envelope_id": envelope_id.to_string(),
            "peer_id": receiver.peer_id(),
            "sent_at": sent_at,
            "state": "not_known_at_peer",
            "last_recorded_state": "queued",
            "answered_by": "peer",
        })
    );

    // A request sent with a reserved stream is on record the same way: the
    // peer takes its frame, never acknowledges it, and reading the id the
    // ambiguous delivery named asks that peer.
    let (taken, sent) = tokio::join!(
        peer_takes_one_frame(&receiver.listener),
        CoreCommsRuntime::send_and_stream(
            sender.as_ref(),
            meerkat_core::comms::CommsCommand::PeerRequest {
                to: meerkat_core::PeerRoute::new(receiver.peer_id()),
                intent: "checksum_token".to_string(),
                params: serde_json::json!({}),
                blocks: None,
                content_taint: None,
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                stream: meerkat_core::comms::InputStreamMode::ReserveInteraction,
                objective_id: None,
            },
        )
    );
    let request_id = match sent {
        Err(meerkat_core::comms::SendAndStreamError::Send(
            meerkat_core::comms::SendError::AmbiguousDelivery { envelope_id, .. },
        )) => Some(envelope_id),
        _ => None,
    }
    .expect("a request the peer never acknowledged is an ambiguous delivery");
    assert_eq!(taken, request_id, "the peer holds that very request");
    let (served, read) = tokio::join!(
        receiver.serve_one(),
        CoreCommsRuntime::peer_send_read(sender.as_ref(), request_id)
    );
    served.expect("the request's status question is handled");
    let reading = match read.expect("the read answers") {
        PeerSendRead::Recorded(reading) => Some(reading),
        PeerSendRead::NotRecorded => None,
        _ => None,
    }
    .expect("a request with an ambiguous delivery is on record");
    assert_eq!(reading.addressee, receiver.peer_id());
    assert_eq!(reading.answer, PeerSendAnswer::Peer(None));
    assert_eq!(reading.last_recorded, None);
}

/// A sending session with a real machine behind its comms runtime, so its
/// sends are on that machine's record: wired to `receiver` at the receiver's
/// socket, and trusted by it.
#[cfg(feature = "workspace-tests")]
struct SendingSession {
    comms: Arc<crate::CommsRuntime>,
    bindings: meerkat_core::SessionRuntimeBindings,
    _machine: Arc<meerkat_runtime::MeerkatMachine>,
}

#[cfg(feature = "workspace-tests")]
impl SendingSession {
    async fn wired_to(receiver: &Receiver) -> Self {
        let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let bindings = machine
            .prepare_bindings(meerkat_core::types::SessionId::new())
            .await
            .expect("the sending session's bindings");
        let comms = Arc::new(
            crate::CommsRuntime::inproc_only(&format!(
                "send-status-rows-{}",
                Uuid::new_v4().simple()
            ))
            .expect("the sending session's comms runtime"),
        );
        comms.install_peer_interaction_handle(Arc::clone(bindings.peer_interaction()));
        comms.install_interaction_stream_handle(Arc::clone(bindings.interaction_stream()));
        comms
            .router
            .add_trusted_peer_for_source(
                trust_entry("receiver", receiver.keypair.public_key(), &receiver.address),
                GeneratedCommsTrustAuthoritySourceKind::MeerkatMachinePeerProjection,
                false,
            )
            .expect("the sender trusts the receiver");
        receiver.trust("sender", comms.public_key());
        Self {
            comms,
            bindings,
            _machine: machine,
        }
    }

    fn peer_id(&self) -> PeerId {
        self.comms.public_key().to_peer_id()
    }

    /// Whom the machine has the send `envelope_id` on record for, if it has
    /// it. Asks nobody.
    fn recorded_addressee(&self, envelope_id: Uuid) -> Option<PeerId> {
        self.bindings
            .peer_interaction()
            .peer_send_record(meerkat_core::PeerCorrelationId::from_uuid(envelope_id))
            .map(|record| record.addressee)
    }
}

/// The id an ambiguous delivery names: the send the peer took and never
/// acknowledged.
#[cfg(feature = "workspace-tests")]
fn ambiguous_delivery_of<T>(sent: Result<T, meerkat_core::comms::SendError>) -> Uuid {
    match sent {
        Err(meerkat_core::comms::SendError::AmbiguousDelivery { envelope_id, .. }) => {
            Some(envelope_id)
        }
        _ => None,
    }
    .expect("a send the peer never acknowledged is an ambiguous delivery")
}

/// The session's read of `envelope_id` asks the receiver, which holds the
/// input queued for `queued_for_ms`, and answers from that row.
#[cfg(feature = "workspace-tests")]
async fn the_read_asks_the_receiver_and_answers_from_its_row(
    receiver: &Receiver,
    session: &SendingSession,
    envelope_id: Uuid,
    queued_for_ms: u64,
) {
    use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
    use meerkat_core::{PeerSendAnswer, PeerSendRead};

    receiver
        .rows
        .admit(session.peer_id(), envelope_id, queued(queued_for_ms));
    let (served, read) = tokio::join!(
        receiver.serve_one(),
        CoreCommsRuntime::peer_send_read(session.comms.as_ref(), envelope_id)
    );
    served.expect("the status question is handled");
    let reading = match read.expect("the read answers") {
        PeerSendRead::Recorded(reading) => Some(reading),
        PeerSendRead::NotRecorded => None,
        _ => None,
    }
    .expect("the send is on record");
    assert_eq!(reading.envelope_id, envelope_id);
    assert_eq!(reading.addressee, receiver.peer_id());
    assert_eq!(
        reading.answer,
        PeerSendAnswer::Peer(Some(queued(queued_for_ms)))
    );
    assert_eq!(
        receiver.rows.lookups(),
        vec![(session.peer_id(), envelope_id)],
        "one lookup, for that send, under the sending session's key"
    );
}

/// A FENCED MESSAGE IS ON RECORD. A message fenced to one incarnation of a
/// member leaves by an arm of the send path of its own. The peer takes its
/// frame and never acknowledges it: the send is on the session's record,
/// and reading the id its ambiguous delivery named asks that peer.
///
/// RED: take the record of the send out of the fenced arm. The machine has
/// no record of the id.
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_fenced_message_is_on_record_and_its_read_asks_the_peer() {
    use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;

    let receiver = Receiver::with_source().await;
    let session = SendingSession::wired_to(&receiver).await;

    let (taken, sent) = tokio::join!(
        peer_takes_one_frame(&receiver.listener),
        CoreCommsRuntime::send(
            session.comms.as_ref(),
            meerkat_core::comms::CommsCommand::IncarnationFencedPeerMessage {
                to: meerkat_core::PeerRoute::new(receiver.peer_id()),
                body: "fenced work".to_string(),
                blocks: None,
                content_taint: None,
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                objective_id: None,
                expected_recipient: meerkat_core::comms::PeerRecipientIncarnation {
                    mob_id: "mob".to_string(),
                    agent_identity: "worker".to_string(),
                    host_id: "host".to_string(),
                    binding_generation: 1,
                    member_session_id: "member-session".to_string(),
                    generation: 1,
                    fence_token: 7,
                },
            },
        )
    );
    let envelope_id = ambiguous_delivery_of(sent);
    assert_eq!(taken, envelope_id, "the peer holds that very envelope");
    assert_eq!(
        session.recorded_addressee(envelope_id),
        Some(receiver.peer_id()),
        "a fenced message that may have left is on the session's record"
    );
    the_read_asks_the_receiver_and_answers_from_its_row(&receiver, &session, envelope_id, 40).await;
}

/// A MARKED MESSAGE IS ON RECORD. A message sent with delivery marks (a
/// brief, an attachment that was too large) leaves by the marked send. The
/// peer takes its frame and never acknowledges it: the send is on the
/// session's record like an unmarked one, and its read asks that peer.
///
/// RED: record a peer message only when it carries no marks. The machine has
/// no record of the id, while an unmarked message stays on record (the
/// session's row of an ambiguous send, above).
#[cfg(feature = "workspace-tests")]
#[tokio::test]
async fn a_marked_message_is_on_record_and_its_read_asks_the_peer() {
    use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
    use meerkat_core::comms::{PeerAttachment, PeerBrief, PeerBriefTopic, PeerMessageMarks};

    let receiver = Receiver::with_source().await;
    let session = SendingSession::wired_to(&receiver).await;
    let marks = PeerMessageMarks::default()
        .with_brief(PeerBrief::new(
            PeerBriefTopic::parse("status").expect("a topic"),
        ))
        .with_attachments(vec![PeerAttachment::too_large(
            Some("report.pdf".to_string()),
            "application/pdf",
            7_000_000,
            1_048_576,
        )]);

    let (taken, sent) = tokio::join!(
        peer_takes_one_frame(&receiver.listener),
        CoreCommsRuntime::send_marked(
            session.comms.as_ref(),
            meerkat_core::comms::CommsCommand::PeerMessage {
                objective_id: None,
                content_taint: None,
                blocks: None,
                to: meerkat_core::PeerRoute::new(receiver.peer_id()),
                body: "status: all done".to_string(),
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                in_reply_to: None,
            },
            marks,
            None,
        )
    );
    let envelope_id = ambiguous_delivery_of(sent);
    assert_eq!(taken, envelope_id, "the peer holds that very envelope");
    assert_eq!(
        session.recorded_addressee(envelope_id),
        Some(receiver.peer_id()),
        "a marked message that may have left is on the session's record"
    );
    the_read_asks_the_receiver_and_answers_from_its_row(&receiver, &session, envelope_id, 12).await;
}

/// A peer that takes one frame off its listener and closes the connection
/// without acknowledging it: the id of the envelope it took.
#[cfg(feature = "workspace-tests")]
async fn peer_takes_one_frame(listener: &TcpListener) -> Uuid {
    let (stream, _) = tokio::time::timeout(STEP, listener.accept())
        .await
        .expect("the send arrives")
        .expect("accept");
    let mut framed = Framed::new(stream, TransportCodec::new(MAX_FRAME));
    framed
        .next()
        .await
        .expect("one frame")
        .expect("the frame decodes")
        .envelope
        .id
}
