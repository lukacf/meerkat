#![cfg(unix)]
//! Rows for a socket member's listener at its wake.
//!
//! A member whose realm config gives its session a socket listener
//! (`comms.mode = "uds"` or `"tcp"`) is reached by a peer in another process
//! over an external edge: each side holds the other's trust row. A wake
//! builds the member's session, and with it its comms runtime, with no trust
//! rows; the mob restores the rows of the edges MobMachine holds at the
//! wake's topology step, after its readiness. The rows hold a wake in that
//! span with the readiness hold and pin what a wired outside peer's message
//! gets there.
//!
//! The outside peer is a comms runtime of its own that reaches the member
//! only over the member's socket. Its envelopes pass a relay in front of that
//! socket, which says when one whole envelope has been handed to the
//! member's listener, so a row acts on a fact and never on elapsed time.

use super::*;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The socket every member session of a row's fixture listens on. A row
/// spawns one member, so one path serves.
fn member_socket(sockets: &Path) -> PathBuf {
    sockets.join("member.sock")
}

/// A wake fixture whose member sessions listen on a socket of their own.
async fn socket_member_fixture(label: &str) -> (WakeFixture, tempfile::TempDir) {
    let sockets = tempfile::Builder::new()
        .prefix("mk-sock-")
        .tempdir()
        .expect("a directory for the row's sockets");
    let address = member_socket(sockets.path())
        .to_str()
        .expect("a UTF-8 socket path")
        .to_string();
    let fixture = WakeFixture::new_with_config(label, move |config| {
        config.comms.mode = meerkat_core::CommsRuntimeMode::Uds;
        config.comms.address = Some(address);
    })
    .await;
    (fixture, sockets)
}

/// Carry the envelopes of the outside peer to the member's socket: for each
/// connection, read one whole length-prefixed envelope, hand it to the
/// member's listener, report it on `handed`, then carry bytes both ways until
/// either side closes.
async fn relay_envelopes(
    front: tokio::net::UnixListener,
    member_socket: PathBuf,
    handed: tokio::sync::mpsc::UnboundedSender<()>,
) {
    while let Ok((mut peer_side, _)) = front.accept().await {
        let member_socket = member_socket.clone();
        let handed = handed.clone();
        tokio::spawn(async move {
            let mut prefix = [0_u8; 4];
            if peer_side.read_exact(&mut prefix).await.is_err() {
                return;
            }
            let mut envelope = vec![0_u8; u32::from_be_bytes(prefix) as usize];
            if peer_side.read_exact(&mut envelope).await.is_err() {
                return;
            }
            let Ok(mut member_side) = tokio::net::UnixStream::connect(&member_socket).await else {
                return;
            };
            if member_side.write_all(&prefix).await.is_err()
                || member_side.write_all(&envelope).await.is_err()
            {
                return;
            }
            let _ = handed.send(());
            let _ = tokio::io::copy_bidirectional(&mut peer_side, &mut member_side).await;
        });
    }
}

/// A peer outside the mob, wired with one member on both sides.
struct OutsidePeer {
    name: String,
    runtime: Arc<meerkat_comms::CommsRuntime>,
    _finalizer: meerkat_runtime::TestPeerIngressRuntimeFinalizer,
    member_route: PeerRoute,
    handed: tokio::sync::mpsc::UnboundedReceiver<()>,
    relay: tokio::task::JoinHandle<()>,
}

impl Drop for OutsidePeer {
    fn drop(&mut self) {
        self.relay.abort();
    }
}

impl OutsidePeer {
    /// An outside peer wired with the Live `member`: the peer trusts the
    /// member's key at the relay's address, and the mob wires the member to
    /// the peer as an external edge.
    async fn wired_with(fixture: &WakeFixture, member: &AgentIdentity, sockets: &Path) -> Self {
        let name = format!("outside-peer-{}", Uuid::new_v4().simple());
        let runtime = Arc::new(
            meerkat_comms::CommsRuntime::inproc_only(&name).expect("outside peer runtime"),
        );
        let (_peer_comms, finalizer) =
            meerkat_runtime::test_peer_comms_handle_and_runtime_finalizer();
        finalizer
            .install_on(runtime.as_ref())
            .expect("install the outside peer's ingress authority");
        runtime.install_peer_request_response_authority(
            meerkat_comms::PeerRequestResponseAuthority::new(
                finalizer.peer_interaction_handle(),
                finalizer.interaction_stream_handle(),
            ),
        );

        let relay_socket = sockets.join("relay.sock");
        let front = tokio::net::UnixListener::bind(&relay_socket).expect("bind the relay's socket");
        let (handed_tx, handed) = tokio::sync::mpsc::unbounded_channel();
        let relay = tokio::spawn(relay_envelopes(front, member_socket(sockets), handed_tx));

        let member_comms = fixture.comms(member).await;
        let member_name = fixture.comms_name(member);
        let member_at_relay = TrustedPeerDescriptor::unsigned_with_pubkey(
            member_name.as_str(),
            member_comms
                .peer_id()
                .expect("the member's peer id")
                .to_string(),
            member_comms
                .public_key_bytes()
                .expect("the member's public key"),
            format!("uds://{}", relay_socket.display()),
        )
        .expect("the member's descriptor at the relay");
        install_live_external_peer_trust(
            &finalizer,
            &runtime,
            member_at_relay,
            "the outside peer trusts the member",
        )
        .await;
        let member_route = test_trusted_peer_route(&runtime, &member_name);

        let peer_descriptor = TrustedPeerDescriptor::unsigned_with_pubkey(
            name.as_str(),
            runtime.public_key().to_peer_id().to_string(),
            *runtime.public_key().as_bytes(),
            runtime.advertised_address(),
        )
        .expect("the outside peer's descriptor");
        tokio::time::timeout(
            WAIT,
            fixture
                .handle
                .wire(member.clone(), PeerTarget::External(peer_descriptor)),
        )
        .await
        .expect("the external wire answers")
        .expect("the member is wired to the outside peer");

        Self {
            name,
            runtime,
            _finalizer: finalizer,
            member_route,
            handed,
            relay,
        }
    }

    /// Send `body` to the member, on a task of its own.
    fn send(&self, body: &str) -> tokio::task::JoinHandle<Result<SendReceipt, SendError>> {
        let runtime = Arc::clone(&self.runtime);
        let to = self.member_route.clone();
        let body = body.to_string();
        tokio::spawn(async move {
            CoreCommsRuntime::send(
                &*runtime,
                CommsCommand::PeerMessage {
                    objective_id: None,
                    content_taint: None,
                    to,
                    body,
                    blocks: None,
                    handling_mode: HandlingMode::Queue,
                    in_reply_to: None,
                },
            )
            .await
        })
    }

    /// Wait until the relay handed one more whole envelope to the member's
    /// socket.
    async fn envelope_handed(&mut self) {
        tokio::time::timeout(WAIT, self.handed.recv())
            .await
            .expect("the relay hands the envelope to the member's socket")
            .expect("the relay runs");
    }
}

/// Whether `member`'s comms runtime holds a trust row named `peer`.
async fn trusts(fixture: &WakeFixture, member: &AgentIdentity, peer: &str) -> bool {
    fixture
        .comms(member)
        .await
        .peers()
        .await
        .iter()
        .any(|entry| entry.name.as_str() == peer)
}

async fn answer(
    sent: tokio::task::JoinHandle<Result<SendReceipt, SendError>>,
) -> Result<SendReceipt, SendError> {
    tokio::time::timeout(WAIT, sent)
        .await
        .expect("the send answers")
        .expect("the send task joins")
}

/// A wired outside peer's message that is in a waking member's socket before
/// the wake restored the member's trust rows is taken: the member answers it
/// once the rows are in, and it is delivered once.
///
/// RED: let the member's listeners serve from the session build. The message
/// is read while the member trusts nobody and dropped as an untrusted
/// sender's; the peer reads an offline member and the message is in no
/// transcript.
///
/// The row has two forms that differ in one wait. The red form awaits the
/// sender's answer inside the hold, after the relay reported the hand-off:
/// a listener that serves there has judged the envelope against no trust row
/// before the hold is released, so the order is fixed by the row. A member
/// whose listeners accept only after its trust rows cannot answer inside the
/// hold, so the standing form releases the hold on the relay's report and
/// awaits the answer after the wake.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wired_outside_peers_message_to_a_waking_socket_member_is_taken() {
    let (fixture, sockets) = socket_member_fixture("wake-socket-listener").await;
    let member = fixture.spawn("socket-member").await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;

    // The contrast: the Live member takes the peer's message over its socket.
    let live = token("socket-live");
    let sent = peer.send(&live);
    peer.envelope_handed().await;
    answer(sent)
        .await
        .expect("the Live member takes the outside peer's message");
    assert_eq!(fixture.delivered_count(&member, &live).await, 1);

    // A wake held between its applied plan and its readiness: the member's
    // session and comms runtime are built, its trust rows are not restored.
    fixture.release(&member).await;
    let readiness = crate::runtime::actor::member_wake_turn::hold_wake_readiness_for_test(&member);
    let wake = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    wait_wake_bound(&fixture, &member).await;
    assert!(
        !trusts(&fixture, &member, &peer.name).await,
        "the held wake has not restored the member's trust row for the outside peer"
    );

    // The peer's message is handed whole to the member's socket in the hold.
    let held = token("socket-held");
    let sent = peer.send(&held);
    peer.envelope_handed().await;

    // RED FORM: the sender's answer is awaited here, inside the hold, so the
    // envelope is judged before the wake restores any trust row.
    let taken = answer(sent).await;

    readiness
        .send(true)
        .expect("the held wake waits for its readiness");
    tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task joins")
        .expect("the member wakes");
    assert!(
        trusts(&fixture, &member, &peer.name).await,
        "the wake restored the member's trust row for the outside peer"
    );
    assert!(
        taken.is_ok(),
        "a wired outside peer's message that reached a waking member's socket before the wake \
         restored its trust rows was not taken: {taken:?}"
    );
    assert_eq!(fixture.delivered_count(&member, &held).await, 1);
    fixture.finish().await;
}
