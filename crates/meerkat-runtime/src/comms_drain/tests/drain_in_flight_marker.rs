//! Rows of the comms drain's in-flight marker.
//!
//! A volatile inbox item is popped before the runtime accepted it. The drain
//! task raises the session entry's marker BEFORE that pop and lowers it after
//! the item was accepted, so no instant shows the inbox and the marker both
//! empty; an aborted task lowers it too. The rows read the marker through
//! `MeerkatMachine::session_quiescence`, the read a host uses.

use super::*;
use crate::{SessionQuiescence, SessionQuiescenceRead};

fn registered(read: SessionQuiescenceRead) -> SessionQuiescence {
    match read {
        SessionQuiescenceRead::Registered(quiescence) => quiescence,
        other => panic!("expected a registered session's evidence, got {other:?}"),
    }
}

struct VolatileDrainFixture {
    adapter: Arc<MeerkatMachine>,
    session_id: SessionId,
    runtime: Arc<OneShotPeerRequestRuntime>,
    comms: Arc<dyn CommsRuntime>,
}

/// A registered session and a one-item inbox holding a silent request, which
/// this queue delivers under the volatile contract.
async fn volatile_drain_fixture() -> VolatileDrainFixture {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    adapter
        .register_session(session_id.clone())
        .await
        .expect("register session");
    let candidate = inbound_peer_request_candidate(PeerInputClass::SilentRequest);
    let peer_authority: Arc<dyn meerkat_core::handles::PeerInteractionHandle> =
        Arc::new(CountingPeerInteractionHandle::default());
    let runtime = Arc::new(OneShotPeerRequestRuntime::with_complete_authority(
        candidate,
        peer_authority,
    ));
    let comms: Arc<dyn CommsRuntime> = runtime.clone();
    VolatileDrainFixture {
        adapter,
        session_id,
        runtime,
        comms,
    }
}

/// A probe that records the session's quiescence read each time it runs. It
/// holds the comms runtime weakly: the runtime owns the queue that owns the
/// probe.
fn recording_probe(
    fixture: &VolatileDrainFixture,
) -> (
    Arc<dyn Fn() + Send + Sync>,
    Arc<std::sync::Mutex<Vec<SessionQuiescenceRead>>>,
) {
    let reads = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = Arc::clone(&reads);
    let adapter = Arc::clone(&fixture.adapter);
    let session_id = fixture.session_id.clone();
    let comms = Arc::downgrade(&fixture.comms);
    let probe: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let Some(comms) = comms.upgrade() else {
            return;
        };
        recorded
            .lock()
            .expect("recorded reads mutex")
            .push(adapter.session_quiescence(&session_id, &comms));
    });
    (probe, reads)
}

#[tokio::test]
async fn a_volatile_item_raises_the_drain_marker_before_its_pop_and_lowers_it_after_acceptance() {
    let fixture = volatile_drain_fixture().await;
    let (claim_probe, at_claims) = recording_probe(&fixture);
    let (handoff_probe, at_handoffs) = recording_probe(&fixture);
    fixture.runtime.queue.probe_claims(claim_probe);
    fixture.runtime.queue.probe_handoffs(handoff_probe);

    let drain = spawn_authorized_test_comms_drain(
        fixture.adapter.clone(),
        fixture.session_id.clone(),
        fixture.comms.clone(),
        Duration::from_millis(10),
    )
    .await;
    tokio::time::timeout(Duration::from_secs(5), drain)
        .await
        .expect("the drain exits at its idle timeout after the one item")
        .expect("the drain task does not panic");

    let at_handoffs = at_handoffs.lock().expect("handoff reads mutex").clone();
    assert_eq!(
        at_handoffs.len(),
        1,
        "one volatile hand-off: {at_handoffs:#?}"
    );
    let at_pop = registered(at_handoffs[0].clone());
    assert!(
        at_pop.drain_item_in_hand,
        "the marker is raised before the item leaves the inbox: {at_pop:#?}"
    );
    assert_eq!(
        at_pop.active_inputs, 0,
        "the runtime has not accepted the item at its pop: {at_pop:#?}"
    );
    assert!(!at_pop.is_quiet());

    let at_claims = at_claims.lock().expect("claim reads mutex").clone();
    assert!(
        at_claims.len() >= 2,
        "the drain claims the item and then finds the inbox empty: {at_claims:#?}"
    );
    let before_item = registered(at_claims[0].clone());
    assert!(
        !before_item.drain_item_in_hand && before_item.active_inputs == 0,
        "nothing is in hand before the first claim: {before_item:#?}"
    );
    let after_item = registered(at_claims[1].clone());
    assert!(
        !after_item.drain_item_in_hand,
        "the marker is lowered once the item's step ended: {after_item:#?}"
    );
    assert_eq!(
        after_item.active_inputs, 1,
        "by then the runtime holds the accepted item as an input: {after_item:#?}"
    );
    assert!(
        after_item.generation > at_pop.generation && at_pop.generation > before_item.generation,
        "the raise, the acceptance and the lower each moved the generation: \
         {before_item:#?} {at_pop:#?} {after_item:#?}"
    );
    assert_eq!(fixture.runtime.queue.remaining(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_aborted_drain_task_lowers_the_marker_of_the_item_it_held() {
    let fixture = volatile_drain_fixture().await;
    // Hold the drain task at the volatile hand-off, the guard already taken.
    let (at_handoff_tx, at_handoff_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = std::sync::Mutex::new(release_rx);
    fixture.runtime.queue.probe_handoffs(Arc::new(move || {
        let _ = at_handoff_tx.send(());
        let _ = release_rx
            .lock()
            .expect("release receiver mutex")
            .recv_timeout(Duration::from_secs(10));
    }));

    let drain = spawn_authorized_test_comms_drain(
        fixture.adapter.clone(),
        fixture.session_id.clone(),
        fixture.comms.clone(),
        Duration::from_mins(1),
    )
    .await;
    tokio::task::spawn_blocking(move || at_handoff_rx.recv_timeout(Duration::from_secs(10)))
        .await
        .expect("the wait for the hand-off does not panic")
        .expect("the drain reaches the volatile hand-off");

    let held = registered(
        fixture
            .adapter
            .session_quiescence(&fixture.session_id, &fixture.comms),
    );
    assert!(
        held.drain_item_in_hand,
        "the task holds the guard at the hand-off: {held:#?}"
    );

    drain.abort();
    release_tx.send(()).expect("release the held hand-off");
    let joined = tokio::time::timeout(Duration::from_secs(5), drain)
        .await
        .expect("the aborted drain ends");
    assert!(
        joined.is_err_and(|error| error.is_cancelled()),
        "the drain task was aborted, not finished"
    );

    let after = registered(
        fixture
            .adapter
            .session_quiescence(&fixture.session_id, &fixture.comms),
    );
    assert!(
        !after.drain_item_in_hand,
        "the abort dropped the guard and lowered the marker: {after:#?}"
    );
    assert!(
        after.generation > held.generation,
        "the lower moved the generation: {held:#?} {after:#?}"
    );
}
