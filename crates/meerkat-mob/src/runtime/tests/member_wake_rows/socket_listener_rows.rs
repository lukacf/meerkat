#![cfg(unix)]
//! Rows for a socket member's listener at its wake.
//!
//! A member whose realm config gives its session a socket listener
//! (`comms.mode = "uds"` or `"tcp"`) is reached by a peer in another process
//! over an external edge: each side holds the other's trust row. A wake
//! builds the member's session, and with it its comms runtime, with no trust
//! rows; the mob restores the rows of the edges MobMachine holds at the
//! wake's topology step, after its readiness. The session's listeners are
//! bound by the build and accept only once that step has run. The rows hold
//! a wake before its readiness with the readiness hold and pin what an
//! outside peer's message gets there.
//!
//! The outside peer is a comms runtime of its own that reaches the member
//! only over the member's socket. Its envelopes pass a relay in front of that
//! socket, which says when one whole envelope has been handed to the
//! member's listener and what the member wrote back, so a row acts on a fact
//! and never on elapsed time.

use super::*;
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

mod failed_cleanup_rows;
mod rebuild_rows;

/// The socket every member session of a row's fixture listens on. A row
/// spawns one member, so one path serves.
fn member_socket(sockets: &Path) -> PathBuf {
    sockets.join("member.sock")
}

/// A wake fixture whose member sessions listen on a socket of their own.
async fn socket_member_fixture(label: &str) -> (WakeFixture, tempfile::TempDir) {
    socket_member_fixture_over(label, MobStorage::in_memory()).await
}

/// [`socket_member_fixture`], over `storage` (a row that resumes the mob
/// from its journal keeps the journal's stores).
async fn socket_member_fixture_over(
    label: &str,
    storage: MobStorage,
) -> (WakeFixture, tempfile::TempDir) {
    socket_member_fixture_wrapping(label, storage, |store| store).await
}

/// [`socket_member_fixture_over`], with the realm's runtime store passed
/// through `wrap` (a row that degrades a member's registration wraps the
/// store with its fault and keeps the wrapper).
async fn socket_member_fixture_wrapping(
    label: &str,
    storage: MobStorage,
    wrap: impl FnOnce(Arc<dyn meerkat_runtime::RuntimeStore>) -> Arc<dyn meerkat_runtime::RuntimeStore>,
) -> (WakeFixture, tempfile::TempDir) {
    let sockets = tempfile::Builder::new()
        .prefix("mk-sock-")
        // Under /tmp, whatever the process's temp directory is: a Unix
        // socket path is short (107 bytes on Linux, 103 on macOS), and a
        // long temp directory plus a relay's socket name passes it.
        .tempdir_in("/tmp")
        .expect("a directory for the row's sockets");
    let address = member_socket(sockets.path())
        .to_str()
        .expect("a UTF-8 socket path")
        .to_string();
    let fixture = WakeFixture::build_with_runtime_store(
        label,
        move |config| {
            config.comms.mode = meerkat_core::CommsRuntimeMode::Uds;
            config.comms.address = Some(address);
        },
        |_| {},
        false,
        None,
        storage,
        wrap,
    )
    .await;
    (fixture, sockets)
}

/// Dial the member's socket until a listener is bound there: a row may send
/// before the member's session is built.
async fn dial_member(member_socket: &Path) -> Option<tokio::net::UnixStream> {
    tokio::time::timeout(WAIT, async {
        loop {
            if let Ok(stream) = tokio::net::UnixStream::connect(member_socket).await {
                return stream;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .ok()
}

/// Carry the envelopes of the outside peer to the member's socket: for each
/// connection, read one whole length-prefixed envelope, hand it to the
/// member's listener and report it on `handed`; then carry what the member
/// writes back until it closes, and report those bytes on `answers`.
async fn relay_envelopes(
    front: tokio::net::UnixListener,
    member_socket: PathBuf,
    handed: tokio::sync::mpsc::UnboundedSender<()>,
    answers: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
) {
    while let Ok((mut peer_side, _)) = front.accept().await {
        let member_socket = member_socket.clone();
        let handed = handed.clone();
        let answers = answers.clone();
        tokio::spawn(async move {
            let mut prefix = [0_u8; 4];
            if peer_side.read_exact(&mut prefix).await.is_err() {
                return;
            }
            let mut envelope = vec![0_u8; u32::from_be_bytes(prefix) as usize];
            if peer_side.read_exact(&mut envelope).await.is_err() {
                return;
            }
            let Some(mut member_side) = dial_member(&member_socket).await else {
                return;
            };
            if member_side.write_all(&prefix).await.is_err()
                || member_side.write_all(&envelope).await.is_err()
            {
                return;
            }
            let _ = handed.send(());
            let mut answer = Vec::new();
            let mut buffer = [0_u8; 4096];
            while let Ok(read) = member_side.read(&mut buffer).await {
                if read == 0 {
                    break;
                }
                answer.extend_from_slice(&buffer[..read]);
                if peer_side.write_all(&buffer[..read]).await.is_err() {
                    break;
                }
            }
            let _ = answers.send(answer);
        });
    }
}

/// A peer outside the mob that trusts one member's key at a relay in front
/// of the member's socket.
struct OutsidePeer {
    name: String,
    runtime: Arc<meerkat_comms::CommsRuntime>,
    _finalizer: meerkat_runtime::TestPeerIngressRuntimeFinalizer,
    member_route: PeerRoute,
    handed: tokio::sync::mpsc::UnboundedReceiver<()>,
    answers: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
    relay: tokio::task::JoinHandle<()>,
}

impl Drop for OutsidePeer {
    fn drop(&mut self) {
        self.relay.abort();
    }
}

impl OutsidePeer {
    /// An outside peer that trusts the Live `member` and that the member
    /// does not trust: not linked.
    async fn not_linked(fixture: &WakeFixture, member: &AgentIdentity, sockets: &Path) -> Self {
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

        let relay_socket = sockets.join(format!("relay-{}.sock", Uuid::new_v4().simple()));
        let front = tokio::net::UnixListener::bind(&relay_socket).expect("bind the relay's socket");
        let (handed_tx, handed) = tokio::sync::mpsc::unbounded_channel();
        let (answers_tx, answers) = tokio::sync::mpsc::unbounded_channel();
        let relay = tokio::spawn(relay_envelopes(
            front,
            member_socket(sockets),
            handed_tx,
            answers_tx,
        ));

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

        Self {
            name,
            runtime,
            _finalizer: finalizer,
            member_route,
            handed,
            answers,
            relay,
        }
    }

    /// An outside peer wired with the Live `member` on both sides: the peer
    /// trusts the member, and the mob wires the member to the peer as an
    /// external edge.
    async fn wired_with(fixture: &WakeFixture, member: &AgentIdentity, sockets: &Path) -> Self {
        let peer = Self::not_linked(fixture, member, sockets).await;
        let peer_descriptor = TrustedPeerDescriptor::unsigned_with_pubkey(
            peer.name.as_str(),
            peer.runtime.public_key().to_peer_id().to_string(),
            *peer.runtime.public_key().as_bytes(),
            peer.runtime.advertised_address(),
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
        peer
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

    /// The bytes the member wrote back on the next connection it closed.
    async fn member_answer(&mut self) -> Vec<u8> {
        tokio::time::timeout(WAIT, self.answers.recv())
            .await
            .expect("the member closes the connection")
            .expect("the relay runs")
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

/// What a sender reads when nothing was acknowledged, without the envelope
/// id (every send has its own).
fn unacknowledged(answer: &Result<SendReceipt, SendError>) -> String {
    match answer {
        Err(SendError::AmbiguousDelivery { detail, .. }) => {
            format!("ambiguous delivery: {detail}")
        }
        other => format!("{other:?}"),
    }
}

/// Start a wake of the released `member` that holds before its readiness,
/// and wait until its plan is applied: the member's session and comms
/// runtime are built, its trust rows are not restored.
async fn wake_held_before_readiness(
    fixture: &WakeFixture,
    member: &AgentIdentity,
) -> (
    tokio::sync::watch::Sender<bool>,
    tokio::task::JoinHandle<Result<(), MobError>>,
) {
    let readiness = crate::runtime::actor::member_wake_turn::hold_wake_readiness_for_test(member);
    let wake = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    wait_wake_bound(fixture, member).await;
    (readiness, wake)
}

async fn woken(wake: tokio::task::JoinHandle<Result<(), MobError>>) -> Result<(), MobError> {
    tokio::time::timeout(WAIT, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task joins")
}

/// Wait until no listener holds the member's socket, and answer how a
/// connection to it is refused.
async fn refusal(socket: &Path) -> std::io::ErrorKind {
    tokio::time::timeout(WAIT, async {
        loop {
            match tokio::net::UnixStream::connect(socket).await {
                Err(error) => return error.kind(),
                Ok(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    })
    .await
    .expect("no listener is left on the member's socket")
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

    fixture.release(&member).await;
    let (readiness, wake) = wake_held_before_readiness(&fixture, &member).await;
    assert!(
        !trusts(&fixture, &member, &peer.name).await,
        "the held wake has not restored the member's trust row for the outside peer"
    );

    // The peer's message is handed whole to the member's socket in the hold.
    let held = token("socket-held");
    let sent = peer.send(&held);
    peer.envelope_handed().await;

    readiness
        .send(true)
        .expect("the held wake waits for its readiness");
    woken(wake).await.expect("the member wakes");
    assert!(
        trusts(&fixture, &member, &peer.name).await,
        "the wake restored the member's trust row for the outside peer"
    );
    // STANDING FORM: the sender's answer is awaited after the wake. (The red
    // form awaits it before the hold is released.)
    let taken = answer(sent).await;
    assert!(
        taken.is_ok(),
        "a wired outside peer's message that reached a waking member's socket before the wake \
         restored its trust rows was not taken: {taken:?}"
    );
    assert_eq!(fixture.delivered_count(&member, &held).await, 1);
    fixture.finish().await;
}

/// A wired outside peer's message dialed from before the wake is asked is
/// taken: the relay hands the envelope to the member's socket as soon as the
/// build binds it, before the build has installed the session's receive
/// authority on the comms runtime and long before any trust row.
///
/// RED: let the member's listeners serve from the session build. The
/// envelope is judged inside the build, with no receive authority or with no
/// trust row, and dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_dialed_before_a_socket_members_wake_builds_it_is_taken() {
    let (fixture, sockets) = socket_member_fixture("wake-socket-early").await;
    let member = fixture.spawn("socket-early-member").await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;
    fixture.release(&member).await;

    // The relay holds the envelope and dials the member's socket, which no
    // listener holds while the member is Dormant.
    let early = token("socket-early");
    let sent = peer.send(&early);

    let (readiness, wake) = wake_held_before_readiness(&fixture, &member).await;
    peer.envelope_handed().await;
    readiness
        .send(true)
        .expect("the held wake waits for its readiness");
    woken(wake).await.expect("the member wakes");
    let taken = answer(sent).await;
    assert!(
        taken.is_ok(),
        "a wired outside peer's message that was in the member's socket from the wake's build \
         on was not taken: {taken:?}"
    );
    assert_eq!(fixture.delivered_count(&member, &early).await, 1);
    fixture.finish().await;
}

/// A session built by a path that restores no trust rows afterwards accepts
/// at once: a spawned socket member takes a wired outside peer's message
/// with no release.
///
/// RED: hold the accept of every session's listeners. Nothing releases a
/// spawned member's, and the peer's message is never answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_spawned_socket_member_accepts_at_once() {
    let (fixture, sockets) = socket_member_fixture("spawn-socket-listener").await;
    let member = fixture.spawn("socket-spawned-member").await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;

    let body = token("socket-spawned");
    let sent = peer.send(&body);
    peer.envelope_handed().await;
    answer(sent)
        .await
        .expect("the spawned member takes the outside peer's message");
    assert!(
        !peer.member_answer().await.is_empty(),
        "the member acknowledged the message"
    );
    assert_eq!(fixture.delivered_count(&member, &body).await, 1);
    fixture.finish().await;
}

/// A wake that ends inside the hold ends the member's listeners with its
/// session: the stop rolls the wake's provision back, the connection a
/// wired peer made meanwhile is closed with nothing written, its message is
/// in no transcript, and the member's socket refuses a connection as it did
/// while the member was Dormant.
///
/// RED: let the held listener outlive its session (keep the task that waits
/// for the release apart from the runtime's listener handles). The socket
/// stays bound with nobody accepting, and the peer's connection is never
/// closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_stopped_inside_the_hold_ends_the_members_listeners_with_its_session() {
    let (fixture, sockets) = socket_member_fixture("wake-socket-stopped").await;
    let member = fixture.spawn("socket-stopped-member").await;
    let session = fixture.session(&member).await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;
    fixture.release(&member).await;
    let socket = member_socket(sockets.path());
    let dormant = refusal(&socket).await;

    let (readiness, wake) = wake_held_before_readiness(&fixture, &member).await;
    let held = token("socket-stopped");
    let sent = peer.send(&held);
    peer.envelope_handed().await;

    let stop = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.stop().await })
    };
    tokio::time::timeout(STEP, async {
        while !matches!(fixture.handle.status().await, Ok(MobState::Stopped)) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the stop lands while the wake's readiness is held");
    let _ = readiness.send(true);
    let ended = woken(wake).await;
    assert!(
        matches!(
            ended,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::MobNotRunning,
                ..
            })
        ),
        "the stop ended the wake: {ended:?}"
    );
    tokio::time::timeout(WAIT, stop)
        .await
        .expect("the stop answers")
        .expect("the stop task joins")
        .expect("the stop succeeds");

    // The connection the peer made in the hold is closed, nothing written.
    assert!(
        peer.member_answer().await.is_empty(),
        "the ended wake's listener wrote nothing back"
    );
    let unanswered = answer(sent).await;
    assert!(
        unanswered.is_err(),
        "a message to a member whose wake ended was acknowledged: {unanswered:?}"
    );
    assert!(
        !fixture.transcript(&session).await.contains(&held),
        "a message to a member whose wake ended is in its transcript"
    );
    // No listener is left on the member's socket.
    assert_eq!(
        refusal(&socket).await,
        dormant,
        "the member's socket answers as it did while the member was Dormant"
    );
    fixture.finish().await;
}

/// A Stop asked while a wake's routed binding request is with the runtime
/// ends the member's listeners with its session, as a Stop inside the
/// readiness hold does. The wake's plan is being applied there: the member's
/// session and its comms runtime are built, the wake holds no guard of the
/// mob's roster, and the actor is inside the wake's turn, so the Stop waits
/// in the actor's queue. The row releases the request once the queue holds
/// one more command than before the Stop was asked; the count does not say
/// whose command that is, and were it another's, the Stop could arrive
/// after the release and the row would run as the row above does. The
/// actor finishes the plan, hands the wake's readiness to its worker (held
/// here by the readiness hold) and takes the Stop, which closes the wake's
/// attempt; the readiness step's late commit rolls the provision back. The
/// connection a wired peer made while the request was held is closed with
/// nothing written, its message is in no transcript, and the member's
/// socket refuses a connection as it did while the member was Dormant.
///
/// RED: as the row above. Let the held listener outlive its session, and the
/// socket stays bound with nobody accepting. No mutation is known that
/// turns this row red and leaves the row above green: the two hold one pin
/// at two interleavings.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_asked_inside_a_wakes_binding_request_ends_the_members_listeners_with_its_session() {
    let (fixture, sockets) = socket_member_fixture("wake-socket-stop-queued").await;
    let member = fixture.spawn("socket-stop-queued-member").await;
    let session = fixture.session(&member).await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;
    fixture.release(&member).await;
    let socket = member_socket(sockets.path());
    let dormant = refusal(&socket).await;

    let binding = crate::runtime::composition::routed_binding_test_hold::hold(member.as_str());
    let readiness = crate::runtime::actor::member_wake_turn::hold_wake_readiness_for_test(&member);
    let wake = {
        let handle = fixture.handle.clone();
        let woken = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&woken).await })
    };
    let mut entered = binding.entered.clone();
    tokio::time::timeout(WAIT, entered.wait_for(|entered| *entered))
        .await
        .expect("the wake reaches its routed binding request")
        .expect("the binding hold stays installed");

    // The peer's message is handed whole to the member's socket while the
    // binding request is held.
    let held = token("socket-stop-queued");
    let sent = peer.send(&held);
    peer.envelope_handed().await;

    // The Stop is asked inside the hold: the actor is in the wake's turn,
    // so the command waits in its queue.
    let free = fixture.handle.command_tx.capacity();
    let stop = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.stop().await })
    };
    tokio::time::timeout(STEP, async {
        while fixture.handle.command_tx.capacity() >= free {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the actor's queue holds one more command while the binding request is held");
    assert!(
        !stop.is_finished(),
        "the Stop is not answered while the actor is inside the wake's turn"
    );

    binding
        .release
        .send(true)
        .expect("release the held binding request");
    tokio::time::timeout(STEP, async {
        while !matches!(fixture.handle.status().await, Ok(MobState::Stopped)) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the stop lands while the wake's readiness is held");
    let _ = readiness.send(true);
    let ended = woken(wake).await;
    assert!(
        matches!(
            ended,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::MobNotRunning,
                ..
            })
        ),
        "the stop ended the wake: {ended:?}"
    );
    tokio::time::timeout(WAIT, stop)
        .await
        .expect("the stop answers")
        .expect("the stop task joins")
        .expect("the stop succeeds");

    // The connection the peer made in the hold is closed, nothing written.
    assert!(
        peer.member_answer().await.is_empty(),
        "the ended wake's listener wrote nothing back"
    );
    let unanswered = answer(sent).await;
    assert!(
        unanswered.is_err(),
        "a message to a member whose wake ended was acknowledged: {unanswered:?}"
    );
    assert!(
        !fixture.transcript(&session).await.contains(&held),
        "a message to a member whose wake ended is in its transcript"
    );
    // No listener is left on the member's socket.
    assert_eq!(
        refusal(&socket).await,
        dormant,
        "the member's socket answers as it did while the member was Dormant"
    );
    fixture.finish().await;
}

/// An outside peer the member is not wired to gets one answer whenever its
/// envelope reaches the member's socket: the connection is closed with
/// nothing written and the sender reads an unacknowledged delivery, the same
/// for a Live member, for a waking member whose listeners accept only after
/// the wake's topology step, and for the woken member afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_not_linked_peer_reads_one_answer_before_and_after_a_waking_members_listeners_accept() {
    let (fixture, sockets) = socket_member_fixture("wake-socket-not-linked").await;
    let member = fixture.spawn("socket-unlinked-member").await;
    // A wired peer, so the wake has a trust row to restore.
    let _wired = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;
    let mut stranger = OutsidePeer::not_linked(&fixture, &member, sockets.path()).await;

    let sent = stranger.send(&token("unlinked-live"));
    stranger.envelope_handed().await;
    let live_bytes = stranger.member_answer().await;
    let live = unacknowledged(&answer(sent).await);

    fixture.release(&member).await;
    let (readiness, wake) = wake_held_before_readiness(&fixture, &member).await;
    let sent = stranger.send(&token("unlinked-held"));
    stranger.envelope_handed().await;
    readiness
        .send(true)
        .expect("the held wake waits for its readiness");
    woken(wake).await.expect("the member wakes");
    let held_bytes = stranger.member_answer().await;
    let held = unacknowledged(&answer(sent).await);

    let sent = stranger.send(&token("unlinked-woken"));
    stranger.envelope_handed().await;
    let woken_bytes = stranger.member_answer().await;
    let woken_answer = unacknowledged(&answer(sent).await);

    assert!(
        live_bytes.is_empty(),
        "a Live member writes nothing back to a peer it is not wired to"
    );
    assert_eq!(
        held_bytes, live_bytes,
        "the bytes a not linked peer reads from a waking member"
    );
    assert_eq!(
        woken_bytes, live_bytes,
        "the bytes a not linked peer reads from the woken member"
    );
    assert!(
        live.starts_with("ambiguous delivery: "),
        "a not linked peer reads an unacknowledged delivery: {live}"
    );
    assert_eq!(
        held, live,
        "what a not linked peer reads from a waking member"
    );
    assert_eq!(
        woken_answer, live,
        "what a not linked peer reads from the woken member"
    );
    assert!(
        !trusts(&fixture, &member, &stranger.name).await,
        "the member holds no trust row for the peer it is not wired to"
    );
    fixture.finish().await;
}

/// A wired outside peer's message dialed from before a cold resume restores
/// the member is taken. The host dies (the mob's tasks stop and the member's
/// session actor is gone, so nothing listens on its socket); the peer sends,
/// and the relay hands the envelope over as soon as the resume's build binds
/// the socket. The resume restores the member's trust rows in its trust
/// batch, after every member's build, and releases the listeners then.
///
/// RED: let the member's listeners serve from the session build. The
/// envelope is judged during the resume's restore, with no trust row, and
/// dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_dialed_before_a_cold_resume_restores_a_socket_member_is_taken() {
    let storage = MobStorage::in_memory();
    let events = storage.events.clone();
    let runtime_metadata = storage.runtime_metadata.clone();
    let (fixture, sockets) = socket_member_fixture_over("boot-socket-listener", storage).await;
    let member = fixture.spawn("socket-boot-member").await;
    let session = fixture.session(&member).await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;

    crash_stop_and_release_routes(fixture.handle.clone()).await;
    MobSessionService::discard_live_session(&*fixture.service, &session)
        .await
        .expect("the dead host's session actor is gone");
    refusal(&member_socket(sockets.path())).await;

    let body = token("socket-boot");
    let sent = peer.send(&body);

    let resume = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
        events,
        runtime_metadata,
    ))
    .with_session_service(fixture.service.clone())
    .with_default_llm_client(Arc::new(fixture.client.clone()))
    .with_member_restore_policy(MemberRestorePolicy::Eager)
    .notify_orchestrator_on_resume(false);
    let resumed = tokio::time::timeout(WAIT, Box::pin(resume.resume()))
        .await
        .expect("the resume answers")
        .expect("the mob resumes from its journal");

    peer.envelope_handed().await;
    let taken = answer(sent).await;
    assert!(
        taken.is_ok(),
        "a wired outside peer's message that was in the member's socket from the resume's build \
         on was not taken: {taken:?}"
    );
    let restored = resumed
        .resolve_bridge_session_id(&member)
        .await
        .expect("the restored member's session");
    tokio::time::timeout(WAIT, async {
        while !fixture.transcript(&restored).await.contains(&body) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the message reaches the restored member's transcript");
    assert_eq!(
        fixture.transcript(&restored).await.matches(&body).count(),
        1
    );
    let _ = tokio::time::timeout(WAIT, resumed.shutdown()).await;
    fixture.finish().await;
}

/// A cold resume's guard releases the listeners it took when it is dropped,
/// whatever ended the resume before its trust batch (a failure, or a start
/// dropped after a restore handed its member's comms runtime over): the
/// held listener serves the connection that waited, and is not left bound
/// and silent. The resume makes the guard before its first restore, and
/// every restore that provisions hands its member over (the source row
/// below holds both).
///
/// RED: let the guard forget what it took. The connection that waited is
/// never served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_cold_resume_guard_releases_the_listeners_it_took() {
    let mut runtime = meerkat_comms::CommsRuntime::inproc_only(&format!(
        "guarded-listener-{}",
        Uuid::new_v4().simple()
    ))
    .expect("a comms runtime");
    runtime
        .set_listen_tcp_for_unstarted_runtime(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
        .expect("configure the listener");
    runtime
        .hold_listener_accept_for_unstarted_runtime()
        .expect("hold the listener's accept");
    runtime
        .start_listeners()
        .await
        .expect("the held listener is bound");
    let address = runtime
        .bound_tcp_listener_address()
        .expect("the bound listener's address");
    // The session holds its comms runtime for as long as it lives: only a
    // release, never the end of the runtime, serves the connection below.
    let runtime = Arc::new(runtime);
    let guard = crate::runtime::builder::RestoredMemberListeners::default();
    guard.hold(runtime.clone());

    let mut waiting = tokio::net::TcpStream::connect(address)
        .await
        .expect("a connection to the bound listener waits");
    // One frame that is no envelope: a listener that serves it closes.
    waiting
        .write_all(&[0, 0, 0, 1, 0xff])
        .await
        .expect("write to the waiting connection");

    drop(guard);
    let mut written = Vec::new();
    let _ = tokio::time::timeout(WAIT, waiting.read_to_end(&mut written))
        .await
        .expect("the released listener serves the connection that waited");
    assert!(written.is_empty(), "nothing was written back: {written:?}");
    drop(runtime);
}

/// The listeners of a restored member are released by the two steps that
/// restore its trust rows: the wake's topology step, before it resolves the
/// member Live, and the cold resume once its trust batch has run. A restore
/// that ends otherwise ends the session it built; the ways out that can
/// leave the session standing release its listeners too (a wake step that
/// ended without its own result, a wake rollback that did not settle, a cold
/// resume that fails or is dropped after its first restore, through its
/// guard). The request to hold them is made in one place, for the provisions
/// whose caller restores the member's trust rows afterwards: a cold restore,
/// the rebuild of an explicit Resume or a registration reload, and the
/// successor of a respawn, whose release sites the row's second half holds.
/// A cleanup that fails after a rebuild's own steps are gone releases too:
/// a spawn's two cleanups through one helper, and a provision's own cleanup
/// where it answers an error (the rows for a failed cleanup run them).
#[test]
fn restored_member_listeners_are_released_by_the_steps_that_restore_their_trust_rows() {
    use super::super::fail_stop_cause::{function_body, shipped_code};

    const RELEASE: &str = ".release_held_listeners()";
    const REQUEST: &str = ".request_peer_listener_hold()";
    const UNSETTLED: &str = "release_listeners_left_by_unsettled_cleanup(";
    let runtime = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    )
    .join("src")
    .join("runtime");
    let shipped = |file: &str| {
        let source = std::fs::read_to_string(runtime.join(file))
            .unwrap_or_else(|error| panic!("read {file}: {error}"));
        shipped_code(&source)
    };
    fn sources(dir: &Path, root: &Path, found: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).expect("read the runtime sources") {
            let path = entry.expect("a runtime source entry").path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name != "tests") {
                    sources(&path, root, found);
                }
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(
                    path.strip_prefix(root)
                        .expect("a path under the runtime sources")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    let mut files = Vec::new();
    sources(&runtime, &runtime, &mut files);
    files.sort();
    let calls = |needle: &str| {
        files
            .iter()
            .filter_map(|file| {
                let count = shipped(file).matches(needle).count();
                (count > 0).then(|| (file.clone(), count))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        calls(RELEASE),
        vec![
            ("actor/member_wake_turn.rs".to_string(), 1),
            ("builder.rs".to_string(), 1),
            ("provision_guard.rs".to_string(), 2),
            ("provisioner.rs".to_string(), 1),
        ],
        "the shipped calls of {RELEASE}"
    );
    // A rollback of any provision that does not settle releases the
    // listeners of the session it may leave, once.
    let guard = shipped("provision_guard.rs");
    let rollback = function_body(&guard, "async fn attempt_rollback(")
        .expect("provision_guard.rs rolls a provision back");
    assert!(
        guard[rollback.clone()].contains("if !self.rollback_attempted")
            && guard[rollback].matches(RELEASE).count() == 1,
        "a rollback that does not settle releases the listeners it leaves, at its first failure"
    );
    // A cleanup that fails after the rebuild's own steps are gone releases
    // through one helper, which a spawn's two cleanups call and nothing
    // else does.
    let helper = function_body(
        &guard,
        "async fn release_listeners_left_by_unsettled_cleanup(",
    )
    .expect("provision_guard.rs releases for a cleanup that did not settle");
    assert_eq!(
        guard[helper].matches(RELEASE).count(),
        1,
        "the helper releases the listeners of the session it is given"
    );
    assert_eq!(
        calls(UNSETTLED),
        vec![
            ("actor.rs".to_string(), 2),
            ("provision_guard.rs".to_string(), 1),
        ],
        "the shipped uses of {UNSETTLED}: its definition and a spawn's two cleanups"
    );
    assert_eq!(
        calls(REQUEST),
        vec![("provisioner.rs".to_string(), 1)],
        "the shipped calls of {REQUEST}"
    );

    let wake = shipped("actor/member_wake_turn.rs");
    let body_of = |signature: &str| {
        let body = function_body(&wake, signature)
            .unwrap_or_else(|| panic!("member_wake_turn.rs has no shipped `{signature}`"));
        &wake[body]
    };
    const RELEASE_OF: &str = "release_listeners_of(";
    assert!(
        body_of("async fn release_listeners_of(").contains(RELEASE),
        "release_listeners_of releases the listeners of the runtime it is given"
    );
    assert!(
        body_of("async fn release_restored_member_listeners(").contains(RELEASE_OF),
        "the wake's release goes through release_listeners_of"
    );
    // The wake releases when its topology step restored the trust rows,
    // before it resolves the member Live. The step's body is built in a frame
    // of its own, so the function that holds the body is the one read.
    let call = "self.release_restored_member_listeners(";
    let step = body_of("async fn advance_member_wake_topology_body(");
    let released = step
        .find(call)
        .expect("the topology step releases the member's listeners");
    let live = step
        .find("self.resolve_member_wake_ready(")
        .expect("the topology step resolves the member Live");
    assert!(
        released < live,
        "the listeners are released before the member is resolved Live"
    );
    // A wake that ends without ending the session it built releases too: a
    // step that ended without its own result, and a rollback that did not
    // settle (the kept seat session, the awaited rollback, the detached
    // one).
    assert!(
        body_of("async fn commit_member_wake_step(").contains(call),
        "a wake step that ended without its result releases the member's listeners"
    );
    assert_eq!(
        wake.matches(call).count(),
        2,
        "the wake releases by its member in two places"
    );
    assert_eq!(
        body_of("fn roll_back_member_wake(")
            .matches(RELEASE_OF)
            .count(),
        2,
        "a wake rollback that does not settle releases the listeners it leaves"
    );
    assert_eq!(
        body_of("fn roll_back_member_wake_provision(")
            .matches(RELEASE_OF)
            .count(),
        1,
        "a detached wake rollback that does not settle releases the listeners it leaves"
    );
    assert_eq!(
        body_of("async fn plan_member_wake(")
            .matches(RELEASE_OF)
            .count(),
        1,
        "the restore step's own rollback of a refused endpoint releases the listeners it leaves"
    );
    // Every rollback of a wake's provision is one of the sites above.
    assert_eq!(
        wake.matches(".rollback_retaining_custody()").count(),
        3,
        "a wake rolls its provision back in three places"
    );

    let builder = shipped("builder.rs");
    assert!(
        builder.contains("impl Drop for RestoredMemberListeners"),
        "the cold resume's guard releases the restored members' listeners when it goes"
    );
    // The guard exists before the first restore, every restore that
    // provisions hands it the member's runtime, and the resume drops it
    // after its trust batch.
    let made = builder
        .find("let held_member_listeners = RestoredMemberListeners::default();")
        .expect("the cold resume makes its guard");
    let restores = builder
        .find("&restore_context,")
        .expect("the cold resume restores its members");
    let dropped = builder
        .find("drop(held_member_listeners);")
        .expect("the cold resume releases the restored members' listeners");
    assert!(
        made < restores && restores < dropped,
        "the guard is made before the restore and dropped after it"
    );
    assert!(
        builder[made..restores].contains("restored_listeners: Some(&held_member_listeners)"),
        "the restore context carries the guard"
    );
    assert!(
        builder[restores..dropped].contains("reconcile_resume_topology("),
        "the cold resume releases the listeners after its trust batch"
    );
    assert_eq!(
        builder
            .matches("held.take(ctx.provisioner, &receipt.member_ref)")
            .count(),
        2,
        "both restore provisions hand the guard the member's comms runtime"
    );

    // The actor's rebuilds whose trust rows return in a later step of their
    // own: an explicit Resume's rebuild and a registration reload's revival.
    // The hold is asked for both, and for nothing with no revival intent.
    let provisioner = shipped("provisioner.rs");
    let asked = function_body(&provisioner, "fn restores_trust_rows_after_the_build(")
        .expect("provisioner.rs says which provisions hold their listeners");
    assert!(
        provisioner[asked.clone()].contains("Self::None => false")
            && provisioner[asked].contains(
                "Self::MissingLiveMaterialization | Self::ColdRestore | Self::RespawnRestore => true"
            ),
        "the hold is asked for a cold restore, a missing-live rebuild and a respawn's successor, \
         and for no other spawn"
    );
    // A provision's own cleanup releases where it answers an error, after
    // it looked at its own outcome.
    let owned = function_body(&provisioner, "async fn cleanup_owned_parts(")
        .expect("provisioner.rs has the provision's own cleanup");
    let unsettled = provisioner[owned.clone()]
        .find("if outcome.is_err()")
        .expect("the provision's own cleanup looks at its outcome");
    assert!(
        provisioner[owned][unsettled..].contains(RELEASE),
        "a provision's own cleanup that did not settle releases the listeners of its session"
    );
    let body_in = |source: &str, file: &str, signature: &str| {
        let body = function_body(source, signature)
            .unwrap_or_else(|| panic!("{file} has no shipped `{signature}`"));
        source[body].to_string()
    };
    const RESUME_GUARD: &str = "explicit_resume_held_listeners";
    const RESUME_RELEASE: &str = "self.explicit_resume_held_listeners.release()";
    let resume = shipped("actor/explicit_resume.rs");
    assert!(
        body_in(
            &resume,
            "explicit_resume.rs",
            "async fn accept_explicit_resume_member("
        )
        .contains(RESUME_GUARD),
        "an accepted rebuild hands the Resume's guard its member's comms runtime"
    );
    assert_eq!(
        resume.matches(RESUME_GUARD).count(),
        1,
        "the Resume's guard takes a member at its acceptance only"
    );
    for signature in [
        "async fn explicit_resume_member_unproven(",
        "async fn explicit_resume_member_cleanup_held(",
    ] {
        assert_eq!(
            body_in(&resume, "explicit_resume.rs", signature)
                .matches(RELEASE_OF)
                .count(),
            1,
            "`{signature}`: a rebuild whose cleanup did not settle releases the listeners it leaves"
        );
    }
    assert!(
        body_in(
            &resume,
            "explicit_resume.rs",
            "async fn explicit_resume_member_cleanup_held(",
        )
        .contains("if attempts == 1 {"),
        "a retained cleanup releases at its first notice only: a later notice must not release \
         a hold a newer rebuild of the member asked for"
    );
    // The Resume releases when its topology step ended, before it reads the
    // outcome, at every end of its attempt, and when the next one begins.
    let control = shipped("actor/resume_topology_control.rs");
    let completed = body_in(
        &control,
        "resume_topology_control.rs",
        "async fn resume_topology_completed(",
    );
    let released = completed
        .find(RESUME_RELEASE)
        .expect("the Resume's topology completion releases the rebuilt members' listeners");
    let read = completed
        .find("match outcome")
        .expect("the Resume's topology completion reads its outcome");
    assert!(
        released < read,
        "the listeners are released whatever the topology step's outcome"
    );
    let actor = shipped("actor.rs");
    for signature in [
        "fn finish_explicit_resume_attempt(",
        "async fn begin_resume_lifecycle(",
    ] {
        assert_eq!(
            body_in(&actor, "actor.rs", signature)
                .matches(RESUME_RELEASE)
                .count(),
            1,
            "`{signature}` releases the listeners the Resume's guard holds"
        );
    }

    // A reload's revival takes the rebuilt session's listeners when its
    // build returns, releases them once its topology step has drained,
    // before the Ready step, and releases by the member's ref where a step
    // ended without its own result.
    let reload = shipped("actor/reload_revival.rs");
    let committed = body_in(
        &reload,
        "reload_revival.rs",
        "async fn commit_warm_revival(",
    );
    let taken = committed
        .find("work.held_listeners")
        .expect("the revival takes the listeners of the session it built");
    let built = committed
        .find("RevivalStep::Built(Ok(built)) =>")
        .expect("the revival has a Built step");
    let judged = committed
        .find("let matches_session")
        .expect("the Built step judges its build");
    assert!(
        built < taken && taken < judged,
        "the Built step takes the listeners before it judges the build"
    );
    assert_eq!(
        committed.matches(RELEASE_OF).count(),
        1,
        "a revival step that ended without its own result releases the member's listeners"
    );
    let topology = body_in(
        &reload,
        "reload_revival.rs",
        "async fn advance_warm_topology(",
    );
    let released = topology
        .find("work.held_listeners.release()")
        .expect("the revival releases the listeners once its topology has drained");
    let ready = topology
        .find("ResolveMemberRevivalSucceeded")
        .expect("the revival has a Ready step");
    assert!(
        released < ready,
        "the listeners are released before the member is resolved Live"
    );
    assert!(
        reload.contains("held_listeners: super::super::builder::RestoredMemberListeners,"),
        "the revival's work owns the guard, so its end releases what it took"
    );
}

/// A respawn's successor, provisioned through a spawn, is released by its
/// own activation and by nothing that names its member. The spawn says it is
/// a respawn on both of its provision requests; the activation owns a guard
/// over the listeners of the session that spawn built, taken when the
/// activation is admitted, released once its wiring step has realized the
/// restored wiring, before the kickoff, and dropped when the activation
/// ends.
///
/// RED: let a spawn's settle release by its member's identity. An
/// activation declined because a successor owns the identity by then
/// releases the successor's listeners before the successor's trust rows.
///
/// This is a source row: it reads the shipped text of the activation and
/// runs none of it. It holds that the guard is there and that nothing in
/// the activation releases by a member's identity or ref, which is the form
/// that cannot reach a successor. It does not show a declined stale
/// activation leaving a successor's listeners held: no row drives one
/// activation across a respawn of its own identity, and no ordinary
/// sequence does, because a respawn of a member waits for that member's
/// activation (the spawn activation rows hold that wait). The other way to
/// a successor, a retire followed by a spawn, waits at the same checks by
/// read; no row holds the retire's wait.
#[test]
fn a_spawn_releases_only_the_listeners_of_the_session_it_built() {
    use super::super::fail_stop_cause::{function_body, shipped_code};

    let runtime = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR")
            .expect("CARGO_MANIFEST_DIR is set for test processes"),
    )
    .join("src")
    .join("runtime");
    let shipped = |file: &str| {
        let source = std::fs::read_to_string(runtime.join(file))
            .unwrap_or_else(|error| panic!("read {file}: {error}"));
        shipped_code(&source)
    };
    let activation = shipped("actor/spawn_activation.rs");
    assert!(
        !activation.contains("self.release_restored_member_listeners(")
            && !activation.contains("release_listeners_of("),
        "a spawn's activation releases nothing by its member's identity or ref: a successor may \
         own the identity by then, and its listeners are its own rebuild's to release"
    );
    assert!(
        activation.contains("held_listeners: super::super::builder::RestoredMemberListeners,"),
        "the activation owns the guard, so its end releases what it took"
    );
    assert!(
        activation.contains(".take(self.provisioner.as_ref(), &state.member_ref)"),
        "the activation takes the listeners of the session its spawn built"
    );
    let taken = activation
        .find(".take(self.provisioner.as_ref(), &state.member_ref)")
        .expect("the take is there");
    let respawn_only = activation[..taken]
        .rfind("if receipt.respawn_origin.is_some() {")
        .expect("the activation takes only for a respawn");
    assert!(
        !activation[respawn_only..taken].contains('}'),
        "only a respawn's activation reads the comms runtime at its admission: a spawn that is \
         no respawn reads nothing more than it did"
    );
    let body_of = |signature: &str| {
        let body = function_body(&activation, signature)
            .unwrap_or_else(|| panic!("spawn_activation.rs has no shipped `{signature}`"));
        &activation[body]
    };
    let step = body_of("async fn advance_spawn_activation(");
    let realized = step
        .find("self.realize_spawn_wiring(")
        .expect("the activation has a wiring step");
    let released = step
        .find("pending.held_listeners.release()")
        .expect("the activation releases the successor's listeners");
    let kickoff = step
        .find("pending.phase = SpawnActivationPhase::Kickoff;")
        .expect("the activation goes on to its kickoff");
    assert!(
        realized < released && released < kickoff,
        "the listeners are released after the wiring step and before the kickoff"
    );
    assert!(
        body_of("async fn settle_spawn_activation(").contains("drop(held_listeners);"),
        "an activation that ends drops its guard"
    );

    let actor = shipped("actor.rs");
    assert_eq!(
        actor
            .matches("runtime_revival_intent: spawn_revival_intent,")
            .count(),
        2,
        "both provision requests of a spawn carry whether it is a respawn"
    );
    assert!(
        actor.contains("super::provisioner::RuntimeRevivalIntent::RespawnRestore"),
        "a spawn whose source is a respawn says so"
    );
}
