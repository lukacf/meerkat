//! What an exact-correlation peer request answers when its send made no
//! connection to the peer's address.
//!
//! These are the requests a caller sends when it must know whether a command
//! can have reached its peer: a mob's supervisor sends its member hosts their
//! commands with them. A send that ended before any connection to the peer
//! existed certifies that it cannot: no byte of the envelope left this
//! process. Such a request answers the typed transport failure and is closed
//! in the session's machine at once. Once a connection existed, the peer may
//! hold the envelope, and the request stays an ambiguous delivery.

use super::*;

const INTENT: &str = "not-sent-rows";

/// The exact-correlation peer request sends of the runtime.
#[derive(Clone, Copy, Debug)]
enum Entry {
    WithId,
    WithIdBefore,
    AtEndpointWithId,
    AtEndpointWithIdBefore,
}

impl Entry {
    const ALL: [Self; 4] = [
        Self::WithId,
        Self::WithIdBefore,
        Self::AtEndpointWithId,
        Self::AtEndpointWithIdBefore,
    ];

    /// Send one request to `to` by this entry point. A deadline, where the
    /// entry takes one, is far enough away that it never ends the send.
    async fn request(
        self,
        runtime: &CommsRuntime,
        interaction_id: Uuid,
        to: PeerRoute,
    ) -> Result<SendReceipt, SendError> {
        let params = serde_json::json!({ "probe": format!("{self:?}") });
        let reply_endpoint =
            || parse_peer_address("tcp://127.0.0.1:4311").expect("a reply endpoint");
        let deadline = || Instant::now() + std::time::Duration::from_secs(60);
        match self {
            Self::WithId => {
                runtime
                    .send_peer_request_with_id(interaction_id, to, INTENT, params)
                    .await
            }
            Self::WithIdBefore => {
                runtime
                    .send_peer_request_with_id_before(
                        interaction_id,
                        to,
                        INTENT,
                        params,
                        deadline(),
                    )
                    .await
            }
            Self::AtEndpointWithId => {
                runtime
                    .send_peer_request_at_endpoint_with_id(
                        interaction_id,
                        to,
                        INTENT,
                        params,
                        reply_endpoint(),
                    )
                    .await
            }
            Self::AtEndpointWithIdBefore => {
                runtime
                    .send_peer_request_at_endpoint_with_id_before(
                        interaction_id,
                        to,
                        INTENT,
                        params,
                        reply_endpoint(),
                        deadline(),
                    )
                    .await
            }
        }
    }
}

fn unique(label: &str) -> String {
    format!("not-sent-{label}-{}", Uuid::new_v4().simple())
}

/// `runtime` as a requester whose peer requests a test authority records,
/// trusting a peer of a fresh identity at `address`. Answers the requester
/// and the peer's route.
async fn requester_trusting_a_peer_at(
    runtime: CommsRuntime,
    address: &str,
) -> (Arc<CommsRuntime>, PeerRoute) {
    let peer_name = unique("peer");
    let peer_pubkey = Keypair::generate().public_key();
    let runtime = Arc::new(runtime);
    install_test_peer_request_response_authority(&runtime);
    add_trusted_peer_with_generated_authority(
        &runtime,
        trusted_descriptor(&peer_name, peer_pubkey, address),
    )
    .await;
    (runtime, peer_route(&peer_name, peer_pubkey))
}

/// A loopback TCP address at which nothing listens: a port that was bound,
/// read and closed, so a dial to it is refused.
async fn an_address_nothing_listens_on() -> String {
    let closed = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a port to close");
    let address = format!("tcp://{}", closed.local_addr().expect("the closed port"));
    drop(closed);
    address
}

/// What the session's machine holds of the request `interaction_id`.
fn outbound_state_of(
    runtime: &CommsRuntime,
    interaction_id: Uuid,
) -> Option<meerkat_core::OutboundPeerRequestState> {
    runtime
        .peer_interaction_handle()
        .expect("the requester's peer interaction authority")
        .outbound_state(meerkat_core::PeerCorrelationId::from_uuid(interaction_id))
}

/// A request whose send made no connection: the typed transport failure, and
/// nothing left of it in the session's machine.
fn assert_was_not_sent(
    runtime: &CommsRuntime,
    interaction_id: Uuid,
    sent: &Result<SendReceipt, SendError>,
    what: &str,
) {
    assert!(
        matches!(sent, Err(SendError::Transport(_))),
        "{what}: no connection to the peer's address was made, so the request answers the \
         typed transport failure and not an ambiguous delivery, got {sent:?}"
    );
    assert_eq!(
        outbound_state_of(runtime, interaction_id),
        None,
        "{what}: a request that was not sent is closed in the session's machine at once"
    );
}

/// A dial that is refused made no connection, by every exact-correlation
/// entry point.
#[tokio::test]
async fn a_request_whose_dial_is_refused_was_not_sent() {
    for entry in Entry::ALL {
        let address = an_address_nothing_listens_on().await;
        let (runtime, to) = requester_trusting_a_peer_at(
            CommsRuntime::inproc_only(&unique("refused")).unwrap(),
            &address,
        )
        .await;
        let interaction_id = Uuid::new_v4();

        let sent = entry.request(&runtime, interaction_id, to).await;

        assert_was_not_sent(
            &runtime,
            interaction_id,
            &sent,
            &format!("{entry:?} to a closed port"),
        );
    }
}

/// An address that names no port is never dialled.
#[tokio::test]
async fn a_request_to_an_address_that_names_no_port_was_not_sent() {
    let (runtime, to) = requester_trusting_a_peer_at(
        CommsRuntime::inproc_only(&unique("no-port")).unwrap(),
        "tcp://127.0.0.1",
    )
    .await;
    let interaction_id = Uuid::new_v4();

    let sent = Entry::AtEndpointWithIdBefore
        .request(&runtime, interaction_id, to)
        .await;

    assert_was_not_sent(
        &runtime,
        interaction_id,
        &sent,
        "a request to an address with no port",
    );
}

/// A dial that is left waiting until the send's budget ends (a host that
/// does not answer) made no connection either.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_request_whose_dial_is_left_waiting_for_the_whole_send_budget_was_not_sent() {
    let staged = crate::router::tests::an_address_that_takes_no_dial().await;
    let tmp = tempfile::TempDir::new().unwrap();
    let mut config = test_runtime_config(&unique("left-waiting"), &tmp);
    config.comms_config.ack_timeout_secs = 1;
    let (runtime, to) =
        requester_trusting_a_peer_at(CommsRuntime::new(config).await.unwrap(), &staged.address)
            .await;
    let interaction_id = Uuid::new_v4();

    let started = tokio::time::Instant::now();
    let sent = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        Entry::AtEndpointWithIdBefore.request(&runtime, interaction_id, to),
    )
    .await
    .expect("a request whose dial is left waiting ends at its send budget");
    let elapsed = started.elapsed();

    assert_was_not_sent(
        &runtime,
        interaction_id,
        &sent,
        "a request whose dial was left waiting",
    );
    assert!(
        elapsed >= std::time::Duration::from_secs(1)
            && elapsed < std::time::Duration::from_secs(10),
        "the request ends at the configured send budget of 1s, got {elapsed:?}"
    );
    drop(staged);
}

/// Once the peer's address took the connection and the frame, the peer may
/// hold the request: without an acknowledgement its delivery stays
/// ambiguous, and the session's machine keeps it as sent.
#[tokio::test]
async fn a_request_whose_frame_was_taken_and_not_acknowledged_stays_an_ambiguous_delivery() {
    use tokio::io::AsyncReadExt as _;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind the peer's address");
    let address = format!("tcp://{}", listener.local_addr().expect("the peer's port"));
    let taken = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("the request's connection");
        let mut prefix = [0u8; 4];
        stream
            .read_exact(&mut prefix)
            .await
            .expect("the frame's length");
        let mut frame = vec![0u8; u32::from_be_bytes(prefix) as usize];
        stream.read_exact(&mut frame).await.expect("the frame");
        // The connection is closed here with nothing written to it.
    });
    let (runtime, to) = requester_trusting_a_peer_at(
        CommsRuntime::inproc_only(&unique("taken")).unwrap(),
        &address,
    )
    .await;
    let interaction_id = Uuid::new_v4();

    let sent = Entry::AtEndpointWithIdBefore
        .request(&runtime, interaction_id, to)
        .await;
    taken.await.expect("the peer took the whole frame");

    assert!(
        matches!(
            &sent,
            Err(SendError::AmbiguousDelivery { envelope_id, .. }) if *envelope_id == interaction_id
        ),
        "a request whose frame was taken and not acknowledged may have been delivered, got \
         {sent:?}"
    );
    assert_eq!(
        outbound_state_of(&runtime, interaction_id),
        Some(meerkat_core::OutboundPeerRequestState::Sent),
        "a request that may have been delivered stays sent in the session's machine"
    );
}
