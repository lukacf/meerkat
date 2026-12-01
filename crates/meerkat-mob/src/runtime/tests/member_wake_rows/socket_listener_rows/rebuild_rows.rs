//! Rows for a socket member's listener at the rebuilds that are not a wake
//! or a cold resume: an explicit Resume that rebuilds the member's session,
//! and a registration reload.
//!
//! Each builds the member's session, and with it its comms runtime with no
//! trust rows, and restores the rows of the member's edges in a later step
//! of its own. The rows hold a rebuild between the two with a test hold the
//! rebuild already has and pin what a wired outside peer's message gets
//! there.

use super::*;
use crate::runtime::provisioner::provision_finish_test_hooks;
use crate::runtime::tests::actor_isolation::FaultInjectingRuntimeStore;

/// Wait for an explicit Resume to answer. A resume held longer than its
/// inactivity window answers that it stalled and stays joinable; the row
/// joins it once.
async fn lifted(fixture: &WakeFixture, lift: tokio::task::JoinHandle<Result<(), MobError>>) {
    let first = tokio::time::timeout(WAIT, lift)
        .await
        .expect("the resume answers")
        .expect("the resume task joins");
    match first {
        Ok(()) => {}
        Err(MobError::LifecycleOperationProgressStalled { .. }) => {
            tokio::time::timeout(WAIT, fixture.handle.resume())
                .await
                .expect("the joined resume answers")
                .expect("the joined resume succeeds");
        }
        Err(error) => panic!("the resume failed: {error}"),
    }
}

/// A wired outside peer's message that is in a socket member's socket while
/// an explicit Resume rebuilds the member is taken. The mob is stopped and
/// the member's session actor is gone; the Resume rebuilds the session and
/// restores the member's trust rows only in its own topology step, after
/// every member's rebuild. The row holds the rebuild's provision once the
/// session and its comms runtime exist.
///
/// RED: let the rebuilt member's listeners serve from the session build. The
/// message is read while the member trusts nobody and dropped as an
/// untrusted sender's.
///
/// The row has two forms that differ in one wait. The red form awaits the
/// sender's answer inside the hold, after the relay reported the hand-off.
/// A member whose listeners accept only after its trust rows cannot answer
/// inside the hold, so the standing form releases the hold on the relay's
/// report and awaits the answer after the Resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wired_outside_peers_message_to_a_socket_member_an_explicit_resume_rebuilds_is_taken() {
    let (fixture, sockets) = socket_member_fixture("resume-socket-listener").await;
    let member = fixture.spawn("socket-resumed-member").await;
    let session = fixture.session(&member).await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;

    tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the stop answers")
        .expect("the mob stops");
    MobSessionService::discard_live_session(&*fixture.service, &session)
        .await
        .expect("the stopped member's session actor is discarded");
    refusal(&member_socket(sockets.path())).await;

    let mut hold = provision_finish_test_hooks::hold_before_bind(&session);
    let lift = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.resume().await })
    };
    tokio::time::timeout(WAIT, hold.entered.wait_for(|entered| *entered))
        .await
        .expect("the Resume's rebuild reaches its bind")
        .expect("the bind hold stays armed");
    assert!(
        !trusts(&fixture, &member, &peer.name).await,
        "the held rebuild has not restored the member's trust row for the outside peer"
    );

    // The peer's message is handed whole to the member's socket in the hold.
    let body = token("socket-resumed");
    let sent = peer.send(&body);
    peer.envelope_handed().await;
    // RED FORM: the sender's answer is awaited inside the hold. (The standing
    // form awaits it after the Resume.)
    let taken = answer(sent).await;

    hold.release.send_replace(true);
    lifted(&fixture, lift).await;
    assert!(
        trusts(&fixture, &member, &peer.name).await,
        "the Resume restored the member's trust row for the outside peer"
    );
    assert!(
        taken.is_ok(),
        "a wired outside peer's message that reached a socket member's socket while an explicit \
         Resume rebuilt the member was not taken: {taken:?}"
    );
    assert_eq!(fixture.delivered_count(&member, &body).await, 1);
    fixture.finish().await;
}

/// A wired outside peer's message that is in a socket member's socket while
/// a registration reload rebuilds the member is taken. The member's runtime
/// registration is degraded (a commit of its run failed); the reload
/// discards it, rebuilds the session and restores the member's trust rows
/// in its own topology step, after the rebuilt member's readiness. The row
/// pauses the reload before that readiness.
///
/// RED: let the rebuilt member's listeners serve from the session build. The
/// message is read while the member trusts nobody and dropped as an
/// untrusted sender's.
///
/// The two forms differ in one wait, as in the row above.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wired_outside_peers_message_to_a_socket_member_a_registration_reload_rebuilds_is_taken()
{
    let mut faults = None;
    let (fixture, sockets) = socket_member_fixture_wrapping(
        "reload-socket-listener",
        MobStorage::in_memory(),
        |store| {
            let wrapper = FaultInjectingRuntimeStore::wrapping(store);
            faults = Some(Arc::clone(&wrapper));
            wrapper
        },
    )
    .await;
    let faults = faults.expect("the fixture wraps its runtime store");
    let member = fixture.spawn("socket-reloaded-member").await;
    let session = fixture.session(&member).await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;

    // Degrade the member's registration: the commit of one run fails.
    faults.fail_commit(&session, true);
    let entry = fixture.entry(&member).await;
    let degrading = token("socket-degrade");
    let _turn = tokio::time::timeout(
        WAIT,
        fixture.handle.start_work_with_mode(
            entry.agent_runtime_id,
            entry.fence_token,
            WorkRef::new(),
            WorkSpec::new(degrading.as_str(), WorkOrigin::Internal),
            HandlingMode::Queue,
        ),
    )
    .await
    .expect("the delivery before the degradation is admitted in time")
    .expect("the delivery before the degradation is admitted");
    let machine = MobSessionService::acquire_runtime_adapter(&*fixture.service, None)
        .expect("the service's runtime")
        .expect("a runtime-backed service");
    tokio::time::timeout(WAIT, async {
        while machine.durability_reload_required(&session).await.is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the member's registration is degraded");
    faults.fail_commit(&session, false);

    let (entered, release) =
        crate::runtime::actor::reload_revival::pause_before_readiness_for_test(session.clone());
    let reload = {
        let handle = fixture.handle.clone();
        let reloaded = member.clone();
        tokio::spawn(async move { handle.reload_member_registration(&reloaded).await })
    };
    tokio::time::timeout(WAIT, entered)
        .await
        .expect("the reload's rebuild reaches its readiness")
        .expect("the readiness pause stays armed");
    assert!(
        !trusts(&fixture, &member, &peer.name).await,
        "the paused reload has not restored the member's trust row for the outside peer"
    );

    // The peer's message is handed whole to the member's socket in the pause.
    let body = token("socket-reloaded");
    let sent = peer.send(&body);
    peer.envelope_handed().await;
    // RED FORM: the sender's answer is awaited inside the pause. (The
    // standing form awaits it after the reload.)
    let taken = answer(sent).await;

    release
        .send(())
        .expect("the paused reload waits for its readiness");
    tokio::time::timeout(WAIT, reload)
        .await
        .expect("the reload answers")
        .expect("the reload task joins")
        .expect("the reload succeeds");
    assert!(
        trusts(&fixture, &member, &peer.name).await,
        "the reload restored the member's trust row for the outside peer"
    );
    assert!(
        taken.is_ok(),
        "a wired outside peer's message that reached a socket member's socket while a \
         registration reload rebuilt the member was not taken: {taken:?}"
    );
    assert_eq!(fixture.delivered_count(&member, &body).await, 1);
    fixture.finish().await;
}
