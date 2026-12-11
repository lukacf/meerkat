//! Rows for a socket member's listener at the rebuilds that are not a wake
//! or a cold resume: an explicit Resume that rebuilds the member's session,
//! a registration reload, and a respawn that spawns the member's successor.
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
pub(super) async fn lifted(
    fixture: &WakeFixture,
    lift: tokio::task::JoinHandle<Result<(), MobError>>,
) {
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

/// Wait for a registration reload to answer that it succeeded. A reload's
/// caller observation is bounded (five seconds in a test build), and a row
/// that holds the reload inside that bound can outlast it on a loaded host:
/// the call then answers that it timed out at a stage, while the reload
/// goes on to its settlement in the member's lane. A repeated call queues
/// behind that work and observes the resulting registration; the row
/// repeats it within its own bound.
async fn reloaded(
    fixture: &WakeFixture,
    member: &AgentIdentity,
    reload: tokio::task::JoinHandle<Result<crate::runtime::handle::MemberReloadOutcome, MobError>>,
) -> crate::runtime::handle::MemberReloadOutcome {
    let first = tokio::time::timeout(WAIT, reload)
        .await
        .expect("the reload answers")
        .expect("the reload task joins");
    match first {
        Ok(outcome) => outcome,
        Err(MobError::MemberReloadTimedOut { stage, .. }) => {
            eprintln!("ROW the reload's first observation ended at {stage}: the call is repeated");
            tokio::time::timeout(WAIT, async {
                loop {
                    match fixture.handle.reload_member_registration(member).await {
                        Err(MobError::MemberReloadTimedOut { .. }) => {}
                        answered => break answered,
                    }
                }
            })
            .await
            .expect("the repeated reload answers")
            .expect("the repeated reload succeeds")
        }
        Err(error) => panic!("the reload failed: {error:?}"),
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

    hold.release.send_replace(true);
    lifted(&fixture, lift).await;
    assert!(
        trusts(&fixture, &member, &peer.name).await,
        "the Resume restored the member's trust row for the outside peer"
    );
    // STANDING FORM: the sender's answer is awaited after the Resume. (The
    // red form awaits it before the hold is released.)
    let taken = answer(sent).await;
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

    release
        .send(())
        .expect("the paused reload waits for its readiness");
    reloaded(&fixture, &member, reload).await;
    assert!(
        trusts(&fixture, &member, &peer.name).await,
        "the reload restored the member's trust row for the outside peer"
    );
    // STANDING FORM: the sender's answer is awaited after the reload. (The
    // red form awaits it before the pause is released.)
    let taken = answer(sent).await;
    assert!(
        taken.is_ok(),
        "a wired outside peer's message that reached a socket member's socket while a \
         registration reload rebuilt the member was not taken: {taken:?}"
    );
    assert_eq!(fixture.delivered_count(&member, &body).await, 1);
    fixture.finish().await;
}

/// An explicit Resume that a Stop supersedes while a member's rebuild is
/// held rolls that rebuild back: the session it built ends, and its
/// listeners with it. The connection that waited is closed with nothing
/// written and the message was not taken; nothing listens on the member's
/// socket afterwards.
///
/// RED: let the rebuild's listeners outlive its rollback, bound and with
/// their accept held (the Resume's guard, or anything else, keeping the
/// comms runtime). The waiting connection is never closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_explicit_resume_stopped_inside_the_hold_ends_the_rebuilt_members_listeners_with_its_session()
 {
    let (fixture, sockets) = socket_member_fixture("resume-socket-stopped").await;
    let member = fixture.spawn("socket-unresumed-member").await;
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

    let body = token("socket-unresumed");
    let sent = peer.send(&body);
    peer.envelope_handed().await;

    // The Stop cancels the Resume in flight and waits behind it.
    let stop = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.stop().await })
    };
    let mut state = fixture.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        WAIT,
        state.wait_for(|state| state.explicit_resume_cancel_requested),
    )
    .await
    .expect("the Stop cancels the Resume in flight")
    .expect("the machine state is published");

    hold.release.send_replace(true);
    let lifted = tokio::time::timeout(WAIT, lift)
        .await
        .expect("the superseded Resume answers")
        .expect("the Resume task joins");
    assert!(
        lifted.is_err(),
        "a Resume a Stop superseded does not answer Ok"
    );
    tokio::time::timeout(WAIT, stop)
        .await
        .expect("the Stop answers")
        .expect("the Stop task joins")
        .expect("the mob stops");

    let written = peer.member_answer().await;
    assert!(
        written.is_empty(),
        "the member wrote nothing back on the connection that waited: {written:?}"
    );
    let refused = answer(sent).await;
    assert!(
        refused.is_err(),
        "a message to a rebuild that was rolled back is not acknowledged: {refused:?}"
    );
    refusal(&member_socket(sockets.path())).await;
    assert!(
        !fixture.transcript(&session).await.contains(&body),
        "the message is in no transcript"
    );
    fixture.finish().await;
}

/// A registration reload whose attempt a Stop closes while its rebuilt
/// member's readiness is paused rolls the rebuild back: the session it
/// built ends, and its listeners with it. The connection that waited is
/// closed with nothing written and the message was not taken; nothing
/// listens on the member's socket afterwards.
///
/// RED: let the revival's work keep the listeners it took past the rollback
/// (forget to release what it holds when it goes). The waiting connection
/// is never closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reload_stopped_inside_the_pause_ends_the_rebuilt_members_listeners_with_its_session() {
    let mut faults = None;
    let (fixture, sockets) =
        socket_member_fixture_wrapping("reload-socket-stopped", MobStorage::in_memory(), |store| {
            let wrapper = FaultInjectingRuntimeStore::wrapping(store);
            faults = Some(Arc::clone(&wrapper));
            wrapper
        })
        .await;
    let faults = faults.expect("the fixture wraps its runtime store");
    let member = fixture.spawn("socket-unreloaded-member").await;
    let session = fixture.session(&member).await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;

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

    let body = token("socket-unreloaded");
    let sent = peer.send(&body);
    peer.envelope_handed().await;

    // The Stop closes the reload's open attempt while its readiness is
    // paused.
    let stop = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.stop().await })
    };
    fixture
        .wait_residency(&member, Some(mob_dsl::MemberMaterializationPhase::Dormant))
        .await;
    release
        .send(())
        .expect("the paused reload waits for its readiness");
    let _ = tokio::time::timeout(WAIT, reload)
        .await
        .expect("the reload answers")
        .expect("the reload task joins");
    tokio::time::timeout(WAIT, stop)
        .await
        .expect("the Stop answers")
        .expect("the Stop task joins")
        .expect("the mob stops");

    let written = peer.member_answer().await;
    assert!(
        written.is_empty(),
        "the member wrote nothing back on the connection that waited: {written:?}"
    );
    let refused = answer(sent).await;
    assert!(
        refused.is_err(),
        "a message to a rebuild that was rolled back is not acknowledged: {refused:?}"
    );
    refusal(&member_socket(sockets.path())).await;
    assert!(
        !fixture.transcript(&session).await.contains(&body),
        "the message is in no transcript"
    );
    fixture.finish().await;
}

/// A wired outside peer's message that is in a socket member's socket while
/// a respawn builds the member's successor is taken. The respawn retires
/// the member and spawns its successor on a new session, which listens on
/// the member's socket under the member's key; the spawn's activation
/// restores the predecessor's wiring, and with it the trust row of the
/// outside peer, in its wiring step, after the build. The row holds the
/// activation before that step.
///
/// RED: let the successor's listeners serve from the session build. The
/// message is read while the successor trusts nobody and dropped as an
/// untrusted sender's.
///
/// The two forms differ in one wait, as in the rows above.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wired_outside_peers_message_to_a_socket_member_a_respawn_rebuilds_is_taken() {
    let (fixture, sockets) = socket_member_fixture("respawn-socket-listener").await;
    let member = fixture.spawn("socket-respawned-member").await;
    let predecessor = fixture.session(&member).await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;

    let mut hold = crate::runtime::actor::spawn_activation::hold_spawn_wiring_for_test(&member);
    let respawn = {
        let handle = fixture.handle.clone();
        let respawned = member.clone();
        tokio::spawn(async move { handle.respawn(respawned, None).await })
    };
    tokio::time::timeout(WAIT, hold.entered.wait_for(|entered| *entered))
        .await
        .expect("the respawn's successor reaches its wiring step")
        .expect("the wiring hold stays armed");

    // The peer's message is handed whole to the successor's socket in the
    // hold.
    let body = token("socket-respawned");
    let sent = peer.send(&body);
    peer.envelope_handed().await;

    hold.release.send_replace(true);
    tokio::time::timeout(WAIT, respawn)
        .await
        .expect("the respawn answers")
        .expect("the respawn task joins")
        .expect("the respawn succeeds");
    assert_ne!(
        fixture.session(&member).await,
        predecessor,
        "the respawn built its successor on a new session"
    );
    assert!(
        trusts(&fixture, &member, &peer.name).await,
        "the respawn restored the member's trust row for the outside peer"
    );
    // STANDING FORM: the sender's answer is awaited after the respawn. (The
    // red form awaits it before the hold is released.)
    let taken = answer(sent).await;
    assert!(
        taken.is_ok(),
        "a wired outside peer's message that reached a socket member's socket while a respawn \
         built its successor was not taken: {taken:?}"
    );
    assert_eq!(fixture.delivered_count(&member, &body).await, 1);
    fixture.finish().await;
}

/// A comms runtime with one bound listener whose accept is held, as a
/// rebuild builds a socket member's session, and a connection that waits on
/// that listener with one frame written.
async fn held_listener() -> (Arc<meerkat_comms::CommsRuntime>, tokio::net::TcpStream) {
    let mut runtime = meerkat_comms::CommsRuntime::inproc_only(&format!(
        "rebuilt-listener-{}",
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
    let mut waiting = tokio::net::TcpStream::connect(address)
        .await
        .expect("a connection to the bound listener waits");
    // One frame that is no envelope: a listener that serves it closes.
    waiting
        .write_all(&[0, 0, 0, 1, 0xff])
        .await
        .expect("write to the waiting connection");
    (Arc::new(runtime), waiting)
}

/// Wait until the listener closed the connection that waited on it: it
/// served the one frame (no envelope) or it ended. Nothing was written back.
async fn served(mut waiting: tokio::net::TcpStream) {
    let mut written = Vec::new();
    let _ = tokio::time::timeout(WAIT, waiting.read_to_end(&mut written))
        .await
        .expect("the listener closes the connection that waited");
    assert!(written.is_empty(), "nothing was written back: {written:?}");
}

/// The guard a rebuild holds over the listeners it took releases them by
/// name: the held listener serves the connection that waited, the guard
/// remembers nothing afterwards, and it can take another runtime, which its
/// end then releases.
///
/// RED: let the release by name leave the listeners held. The connection
/// that waited is never served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rebuilds_guard_releases_the_listeners_it_took_by_name() {
    // The session holds its comms runtime for as long as it lives: only a
    // release, never the end of the runtime, serves the connections below.
    let guard = crate::runtime::builder::RestoredMemberListeners::default();
    let (first, first_waiting) = held_listener().await;
    guard.hold(first.clone());
    guard.release();
    served(first_waiting).await;

    let (second, second_waiting) = held_listener().await;
    guard.hold(second.clone());
    drop(guard);
    served(second_waiting).await;
    drop((first, second));
}

/// The guard does not keep a session's comms runtime alive. A session that
/// ends while a rebuild still holds its guard (a spawn's activation that is
/// parked before its wiring step, a Resume attempt that is still open) drops
/// its runtime, and the runtime ends its listener: the connection that
/// waited is closed, and the member's address is free for the session that
/// is built next. The guard is still there and is released afterwards, to
/// no effect.
///
/// RED: let the guard hold the runtime itself. The ended session's listener
/// stays bound with its accept held until the guard goes, and the connection
/// that waited is not closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rebuilds_guard_does_not_keep_an_ended_sessions_listener_bound() {
    let guard = crate::runtime::builder::RestoredMemberListeners::default();
    let (runtime, waiting) = held_listener().await;
    guard.hold(runtime.clone());
    // The session ends: it held the only other reference to its runtime.
    drop(runtime);
    served(waiting).await;
    guard.release();
}
