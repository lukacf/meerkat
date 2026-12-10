//! Rows for a socket member's listener where the cleanup of a rebuild does
//! not settle.
//!
//! A rebuild that restores the member's trust rows after its build builds
//! the member's session with the accept of its listeners held. When such a
//! rebuild fails and its cleanup fails too, the session it built may stand,
//! and nothing of the rebuild is left to release its listeners: they would
//! stay bound with nobody accepting, and a wired peer's connection would
//! wait until the session is ended.
//!
//! Three cleanups leave the session standing after one failure: the cleanup
//! of a pending spawn a lifecycle step cancels, the disposal of a spawn
//! result nobody takes, and a provision's own cleanup once its executor
//! attachment serves. Each releases the listeners of the session it leaves,
//! at its first failure. Where another step ends the session all the same,
//! the release changes nothing that lasts, and a row pins each of those: a
//! provision that fails before its attachment is made, one that fails while
//! the attachment is pending, and an explicit Resume, whose worker retries
//! a retirement that did not settle.
//!
//! One more row holds the neighbouring case of a rebuild's own step that
//! ends without its result: a registration reload's construction step, whose
//! declared commit for that end releases the listeners of the session the
//! step built.
//!
//! Every row needs a fault: no cleanup fails, and no step ends without its
//! result, in an ordinary run. The rows inject one with a test seam and
//! judge the outcome at the member's socket.

use super::*;
use crate::runtime::provisioner::provision_finish_test_hooks;
use crate::runtime::provisioner::provision_finish_test_hooks::ProvisionFinishFault;
use crate::runtime::tests::actor_isolation::FaultInjectingRuntimeStore;

/// A socket member whose runtime registration is degraded (the commit of
/// one of its runs failed), and the outside peer wired to it.
struct DegradedMember {
    fixture: WakeFixture,
    sockets: tempfile::TempDir,
    member: AgentIdentity,
    session: SessionId,
    peer: OutsidePeer,
}

async fn degraded_socket_member(label: &str, name: &str) -> DegradedMember {
    let mut faults = None;
    let (fixture, sockets) =
        socket_member_fixture_wrapping(label, MobStorage::in_memory(), |store| {
            let wrapper = FaultInjectingRuntimeStore::wrapping(store);
            faults = Some(Arc::clone(&wrapper));
            wrapper
        })
        .await;
    let faults = faults.expect("the fixture wraps its runtime store");
    let member = fixture.spawn(name).await;
    let session = fixture.session(&member).await;
    let peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;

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
    DegradedMember {
        fixture,
        sockets,
        member,
        session,
        peer,
    }
}

/// Wait until the provision of `session` failed at `fault` and ran its own
/// cleanup, which did not settle.
async fn provision_failed_and_its_cleanup_did_not_settle(
    session: &SessionId,
    fault: ProvisionFinishFault,
) {
    tokio::time::timeout(WAIT, async {
        while provision_finish_test_hooks::armed(session, fault) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the rebuild's provision reached the step it fails at");
    tokio::time::timeout(WAIT, async {
        while provision_finish_test_hooks::owned_cleanup_fault_armed(session) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the failed provision ran its own cleanup, which did not settle");
}

/// The body of a message a wired peer sent to a member's socket, and its
/// send.
type SentMessage = (
    String,
    tokio::task::JoinHandle<Result<SendReceipt, SendError>>,
);

/// Reload the degraded member's registration with a rebuild whose provision
/// fails at `fault` and whose own cleanup does not settle. The provision is
/// held once its session and comms runtime exist, and the peer's message is
/// handed whole to the member's socket in that hold.
async fn reload_whose_provision_fails_at(
    degraded: &mut DegradedMember,
    fault: ProvisionFinishFault,
) -> SentMessage {
    let session = degraded.session.clone();
    let mut hold = provision_finish_test_hooks::hold_before_bind(&session);
    provision_finish_test_hooks::fail(&session, fault);
    provision_finish_test_hooks::fail_owned_cleanup(&session);
    let reload = {
        let handle = degraded.fixture.handle.clone();
        let reloaded = degraded.member.clone();
        tokio::spawn(async move { handle.reload_member_registration(&reloaded).await })
    };
    tokio::time::timeout(WAIT, hold.entered.wait_for(|entered| *entered))
        .await
        .expect("the reload's rebuild reaches its bind")
        .expect("the bind hold stays armed");

    let body = token("socket-unsettled");
    let sent = degraded.peer.send(&body);
    degraded.peer.envelope_handed().await;

    hold.release.send_replace(true);
    // The reload answers for the registration it discarded, whatever became
    // of the rebuild; a row judges the rebuild by its faults and at the
    // socket.
    let _reloaded = tokio::time::timeout(WAIT, reload)
        .await
        .expect("the reload answers")
        .expect("the reload task joins");
    provision_failed_and_its_cleanup_did_not_settle(&session, fault).await;
    (body, sent)
}

/// The session a rebuild built has ended, and its listener with it: the
/// connection that waited on the held listener is closed with nothing
/// written, the message was not taken, and nothing listens on the member's
/// socket.
async fn ended_with_its_listener(
    fixture: &WakeFixture,
    sockets: &Path,
    session: &SessionId,
    peer: &mut OutsidePeer,
    (body, sent): SentMessage,
) {
    let written = peer.member_answer().await;
    assert!(
        written.is_empty(),
        "the session that ended wrote nothing back: {written:?}"
    );
    let unanswered = answer(sent).await;
    assert!(
        unanswered.is_err(),
        "a message to a rebuild that failed is not acknowledged: {unanswered:?}"
    );
    assert!(
        !fixture.transcript(session).await.contains(&body),
        "the message is in no transcript"
    );
    refusal(&member_socket(sockets)).await;
}

/// A provision that fails before its executor attachment is made, and whose
/// own cleanup does not settle, still ends the session it built. A
/// registration reload's rebuild fails right after its bind hold, when the
/// session and its comms runtime exist and nothing of the finish ran, and
/// the provision's cleanup of what it holds answers an error before it
/// cleaned anything. The reload holds an error and no receipt. The session
/// ends all the same: the prepared claim the cleanup was handed is still
/// armed, it rolls back when it is dropped, and that rollback ends the
/// session's actor through the claim's own cleanup of it. The connection a
/// wired peer made meanwhile is closed with nothing written, and nothing
/// listens on the member's socket afterwards.
///
/// This row was green before a failed cleanup released anything, and it
/// stays green: the cleanup that did not settle now releases the listener,
/// and the dropped claim ends the session; the order of the two is not
/// fixed, and the row is green either way. Should that drop-time rollback
/// fail too, the session would stand with its listener released; no row
/// brings that about. Once the attachment is made the claim is disarmed and
/// its drop does nothing: the rows on a pending and on a serving attachment
/// hold those stages.
///
/// RED: let the dropped claim roll nothing back, or its rollback not discard
/// the actor. The session stands, and its listener, released by the cleanup
/// that did not settle, stays bound: the waiting connection is closed, and
/// something still listens on the member's socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_cleanup_before_the_attachment_is_made_still_ends_the_session_the_provision_built()
{
    let mut degraded =
        degraded_socket_member("reload-cleanup-unsettled", "socket-unsettled-member").await;
    let message =
        reload_whose_provision_fails_at(&mut degraded, ProvisionFinishFault::AfterBindHold).await;
    let DegradedMember {
        fixture,
        sockets,
        session,
        mut peer,
        ..
    } = degraded;
    ended_with_its_listener(&fixture, sockets.path(), &session, &mut peer, message).await;
    fixture.finish().await;
}

/// A provision that fails at the serving commit of its executor attachment,
/// and whose own cleanup does not settle, still ends the session it built.
/// The attachment is made and pending; the refused commit hands it to its
/// teardown, and the provision's cleanup answers an error before it cleaned
/// anything. The prepared claim was disarmed when the attachment was made,
/// so its drop does nothing. The session ends all the same: the provision
/// joins the pending attachment's teardown after its own cleanup, whatever
/// that cleanup answered, and the teardown ends the session's actor through
/// the attachment's own cleanup of it. The connection a wired peer made
/// meanwhile is closed with nothing written, and nothing listens on the
/// member's socket afterwards.
///
/// This row was green before a failed cleanup released anything, and it
/// stays green.
///
/// RED: let the attachment's cleanup of its actor discard nothing. The
/// session stands, and its listener, released by the cleanup that did not
/// settle, stays bound: the waiting connection is closed, and something
/// still listens on the member's socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_cleanup_while_the_attachment_is_pending_still_ends_the_session_the_provision_built()
 {
    let mut degraded =
        degraded_socket_member("reload-pending-unsettled", "socket-pending-member").await;
    let message =
        reload_whose_provision_fails_at(&mut degraded, ProvisionFinishFault::AtAttachmentCommit)
            .await;
    let DegradedMember {
        fixture,
        sockets,
        session,
        mut peer,
        ..
    } = degraded;
    ended_with_its_listener(&fixture, sockets.path(), &session, &mut peer, message).await;
    fixture.finish().await;
}

/// A provision that fails after its executor attachment serves, and whose
/// retirement of that attachment does not settle, leaves the session it
/// built standing: the attachment is kept, with its actor, and the prepared
/// claim was disarmed when the attachment was made. A registration reload's
/// rebuild fails at its last step, and the reload holds an error and no
/// receipt: no step of the rebuild is left to release the listener, and
/// nobody retries the retirement. The cleanup that did not settle releases
/// the listeners of the session it leaves, so the connection a wired peer
/// made meanwhile is served: the member, which trusts nobody, closes it
/// with nothing written. The member's socket stays bound.
///
/// RED: let the provision's own cleanup answer its error without releasing.
/// The listener stays bound with its accept held and the connection that
/// waited is never closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_retirement_of_a_serving_attachment_releases_the_listeners_of_the_session_it_leaves()
 {
    let mut degraded =
        degraded_socket_member("reload-serving-unsettled", "socket-serving-member").await;
    let (body, sent) =
        reload_whose_provision_fails_at(&mut degraded, ProvisionFinishFault::AfterAttachmentServes)
            .await;
    let DegradedMember {
        fixture,
        sockets,
        session,
        mut peer,
        ..
    } = degraded;

    // The connection that waited on the held listener is served.
    let written = peer.member_answer().await;
    assert!(
        written.is_empty(),
        "the member, which trusts nobody, wrote nothing back: {written:?}"
    );
    let unanswered = answer(sent).await;
    assert!(
        unanswered.is_err(),
        "a message to a rebuild that failed is not acknowledged: {unanswered:?}"
    );
    assert!(
        !fixture.transcript(&session).await.contains(&body),
        "the message is in no transcript"
    );
    // The session stands, and so does its listener.
    assert!(
        tokio::net::UnixStream::connect(member_socket(sockets.path()))
            .await
            .is_ok(),
        "the session the retirement left still listens on the member's socket"
    );
    fixture.finish().await;
}

/// An explicit Resume whose member's rebuild fails after its executor
/// attachment serves, and whose retirement of that attachment does not
/// settle once, still ends the session the rebuild built. The provision
/// answers its failure with the attachment recorded as retained, and the
/// Resume's worker retries the cleanup of what was retained at once: the
/// retry retires the attachment and ends the session's actor. The
/// connection a wired peer made meanwhile is closed with nothing written,
/// and nothing listens on the member's socket afterwards.
///
/// This row was green before a failed cleanup released anything, and it
/// stays green: the worker's own retry is the net. A retry that keeps
/// failing leaves the session standing with its listener released; no row
/// brings that about.
///
/// RED: let the worker's retry of the retained cleanup retire nothing, or
/// the retired attachment's cleanup of its actor discard nothing. The
/// session stands, and its listener, released by the provision's cleanup
/// that did not settle, stays bound: the waiting connection is closed, and
/// something still listens on the member's socket.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_explicit_resume_retries_a_failed_retirement_and_ends_the_session_its_rebuild_built() {
    let (fixture, sockets) = socket_member_fixture("resume-retirement-unsettled").await;
    let member = fixture.spawn("socket-unretired-member").await;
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
    provision_finish_test_hooks::fail(&session, ProvisionFinishFault::AfterAttachmentServes);
    provision_finish_test_hooks::fail_owned_cleanup(&session);
    let lift = {
        let handle = fixture.handle.clone();
        tokio::spawn(async move { handle.resume().await })
    };
    tokio::time::timeout(WAIT, hold.entered.wait_for(|entered| *entered))
        .await
        .expect("the Resume's rebuild reaches its bind")
        .expect("the bind hold stays armed");

    // The peer's message is handed whole to the member's socket in the hold.
    let body = token("socket-unretired");
    let sent = peer.send(&body);
    peer.envelope_handed().await;

    hold.release.send_replace(true);
    // Whatever the Resume answers for the member it could not rebuild, the
    // row judges the rebuild by its faults and at the socket.
    let _lifted = tokio::time::timeout(WAIT, lift)
        .await
        .expect("the Resume answers")
        .expect("the Resume task joins");
    provision_failed_and_its_cleanup_did_not_settle(
        &session,
        ProvisionFinishFault::AfterAttachmentServes,
    )
    .await;

    ended_with_its_listener(&fixture, sockets.path(), &session, &mut peer, (body, sent)).await;
    fixture.finish().await;
}

/// The cleanup of a provision that built no actor releases nothing. An
/// explicit Resume's rebuild of a member stands held at its bind: its
/// session is built, its listener is bound with its accept held, and the
/// member's trust rows are not back. The owned cleanup of a provision of
/// the same session that built no actor runs and answers an error. A
/// cleanup releases only the comms runtime of the actor its own provision
/// built, so the held rebuild keeps its hold: inside the hold nothing
/// serves the connection a wired peer's message waits on, and the message
/// is taken once the Resume has restored the trust rows.
///
/// The row judges inside the hold, by a bounded wait in which nothing may
/// close the waiting connection. Judged after the Resume alone it could not
/// tell: a listener released in the hold may get to the message only after
/// the trust rows are back, and take it. The wait is short against the
/// Resume's own progress bound, and a Resume that answers that it stalled
/// is joined once.
///
/// RED: let the cleanup release the comms runtime it finds by the session's
/// id. It releases the held rebuild's listener, which serves the waiting
/// connection while the member trusts nobody: the message is dropped as an
/// untrusted sender's and the connection closed inside the hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cleanup_of_a_provision_that_built_no_actor_releases_no_listener_of_its_session() {
    /// How long nothing may close the connection that waits on the held
    /// listener.
    const QUIET: Duration = Duration::from_secs(2);

    let (fixture, sockets) = socket_member_fixture("resume-foreign-cleanup").await;
    let member = fixture.spawn("socket-kept-member").await;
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
    let body = token("socket-kept");
    let sent = peer.send(&body);
    peer.envelope_handed().await;

    // The owned cleanup of a provision of the same session that built no
    // actor runs, and does not settle.
    let service: Arc<dyn MobSessionService> = fixture.service.clone();
    let cleaned = provision_finish_test_hooks::owned_cleanup_of_a_provision_that_built_no_actor(
        service, &session,
    )
    .await;
    assert!(
        cleaned.is_err(),
        "a cleanup that lost its turn boundary answers an error: {cleaned:?}"
    );

    // The held rebuild keeps its hold: nothing serves the connection that
    // waits on its listener.
    let served = tokio::time::timeout(QUIET, peer.answers.recv()).await;
    assert!(
        served.is_err(),
        "the cleanup of another provision released the held rebuild's listener: the connection \
         that waited was served and closed inside the hold: {served:?}"
    );

    hold.release.send_replace(true);
    super::rebuild_rows::lifted(&fixture, lift).await;
    assert!(
        trusts(&fixture, &member, &peer.name).await,
        "the Resume restored the member's trust row for the outside peer"
    );
    let taken = answer(sent).await;
    assert!(
        taken.is_ok(),
        "a message that waited on a rebuild's held listener was not taken after the cleanup of \
         another provision of that session: {taken:?}"
    );
    assert_eq!(fixture.delivered_count(&member, &body).await, 1);
    fixture.finish().await;
}

/// Keeps the provisioned completion of the spawns of one mob from the mob
/// until it is dropped: a spawn's provision has returned, its pending slot
/// names the session it built, and the mob has not taken the result.
struct SpawnCompletionsHeld(crate::ids::MobId);

impl SpawnCompletionsHeld {
    fn of(mob: &crate::ids::MobId) -> Self {
        crate::runtime::actor::SPAWN_PROVISIONED_COMMAND_DELAYS_MS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((mob.clone(), 60_000));
        Self(mob.clone())
    }
}

impl Drop for SpawnCompletionsHeld {
    fn drop(&mut self) {
        crate::runtime::actor::SPAWN_PROVISIONED_COMMAND_DELAYS_MS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(held, _)| *held != self.0);
    }
}

/// Wait until a spawn of `fixture`'s mob whose completion is held back has
/// finished its provision on a session other than `predecessor`, and answer
/// that session.
///
/// The table of held completions is the process's: it names the session of
/// every spawn any row held back, of whichever mob, and keeps it after that
/// row has ended. The row's own successor is the held session whose live
/// actor the row's own session service has.
async fn held_successor_session(fixture: &WakeFixture, predecessor: &SessionId) -> SessionId {
    tokio::time::timeout(WAIT, async {
        loop {
            let held: Vec<SessionId> = crate::runtime::actor::SPAWN_PROVISIONED_COMPLETIONS_HELD
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .filter(|session| *session != predecessor)
                .cloned()
                .collect();
            for session in held {
                if MobSessionService::live_session_actor_registered(&*fixture.service, &session)
                    .await
                    .unwrap_or(false)
                {
                    return session;
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the successor's provision returns and its pending slot names its session")
}

/// A respawn's successor whose spawn a Stop cancels after its provision
/// returned, and whose cleanup does not settle: the Stop fails closed, the
/// cleanup is kept for a retry, and the session the spawn built stands. It
/// was built with the accept of its listeners held, and no step of the
/// spawn is left to release them: the cleanup that did not settle does, at
/// its first failure, so the connection a wired peer made meanwhile is
/// served. The Stop that is asked again cleans up and ends the session.
///
/// RED: let a pending spawn's failed cleanup keep its anchor without
/// releasing. The successor's listener stays bound with its accept held
/// until the cleanup is retried, and the connection that waited is not
/// closed before then.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_respawn_whose_cleanup_does_not_settle_releases_the_listeners_of_the_session_it_leaves()
 {
    let (fixture, sockets) = socket_member_fixture("respawn-cleanup-unsettled").await;
    let member = fixture.spawn("socket-uncleaned-member").await;
    let predecessor = fixture.session(&member).await;
    let mut peer = OutsidePeer::wired_with(&fixture, &member, sockets.path()).await;

    let completions = SpawnCompletionsHeld::of(fixture.handle.mob_id());
    crate::runtime::actor::PENDING_SPAWN_CLEANUP_FAULTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(member.clone());
    let respawn = {
        let handle = fixture.handle.clone();
        let respawned = member.clone();
        tokio::spawn(async move { handle.respawn(respawned, None).await })
    };
    let successor = held_successor_session(&fixture, &predecessor).await;
    assert_ne!(
        successor, predecessor,
        "the respawn builds its successor on a new session"
    );

    // The peer's message is handed whole to the successor's socket: its
    // listener is bound, its accept is held.
    let body = token("socket-uncleaned");
    let sent = peer.send(&body);
    peer.envelope_handed().await;

    // The Stop cancels the pending spawn; its cleanup does not settle.
    let stopped = tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the Stop answers");
    assert!(
        stopped.is_err(),
        "a Stop whose pending spawn cleanup did not settle does not answer Ok"
    );
    assert!(
        crate::runtime::actor::PENDING_SPAWN_CLEANUP_FAULTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "the Stop ran the pending spawn's cleanup, which did not settle"
    );

    // The connection that waited on the held listener is served.
    let written = peer.member_answer().await;
    assert!(
        written.is_empty(),
        "the successor, which trusts nobody, wrote nothing back: {written:?}"
    );
    let unanswered = answer(sent).await;
    assert!(
        unanswered.is_err(),
        "a message to a successor whose spawn was cancelled is not acknowledged: {unanswered:?}"
    );

    // The Stop that is asked again cleans up: the session ends, and its
    // listener with it.
    drop(completions);
    let _respawned = tokio::time::timeout(WAIT, respawn)
        .await
        .expect("the cancelled respawn answers")
        .expect("the respawn task joins");
    tokio::time::timeout(WAIT, fixture.handle.stop())
        .await
        .expect("the Stop that is asked again answers")
        .expect("the Stop that is asked again cleans the pending spawn up");
    refusal(&member_socket(sockets.path())).await;
    fixture.finish().await;
}

/// A registration reload whose construction step ends without its result
/// leaves the session that step built standing, and releases its listeners.
/// The step's provision builds the member's session with the accept of its
/// listeners held and returns; the step then ends before it reports that
/// build (the test seam panics there), so the reload's work never took the
/// listeners and no later step of the reload runs. The step's declared
/// commit for that end releases the listeners of the member's session,
/// found by the member's ref, before the mob fail-stops. The connection a
/// wired peer made meanwhile is served: the member, which trusts nobody,
/// closes it with nothing written. The member's socket stays bound.
///
/// RED: let that commit end the reload without the release. The listener
/// stays bound with its accept held and the connection that waited is never
/// closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reload_whose_construction_step_ends_without_its_result_releases_the_listeners_of_the_session_it_built()
 {
    let mut degraded = degraded_socket_member("reload-step-unsettled", "socket-step-member").await;
    let session = degraded.session.clone();
    let mut hold = provision_finish_test_hooks::hold_before_bind(&session);
    crate::runtime::actor::reload_revival::end_construction_without_result_for_test(
        session.clone(),
    );
    let reload = {
        let handle = degraded.fixture.handle.clone();
        let reloaded = degraded.member.clone();
        tokio::spawn(async move { handle.reload_member_registration(&reloaded).await })
    };
    tokio::time::timeout(WAIT, hold.entered.wait_for(|entered| *entered))
        .await
        .expect("the reload's rebuild reaches its bind")
        .expect("the bind hold stays armed");

    // The peer's message is handed whole to the member's socket in the hold.
    let body = token("socket-step");
    let sent = degraded.peer.send(&body);
    degraded.peer.envelope_handed().await;

    hold.release.send_replace(true);
    // The reload answers for the registration it discarded, whatever became
    // of the rebuild; the row judges the rebuild by its seam and at the
    // socket.
    let _reloaded = tokio::time::timeout(WAIT, reload)
        .await
        .expect("the reload answers")
        .expect("the reload task joins");
    tokio::time::timeout(WAIT, async {
        while crate::runtime::actor::reload_revival::construction_without_result_armed_for_test(
            &session,
        ) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the reload's construction step built the session and ended without its result");
    let DegradedMember {
        fixture,
        sockets,
        mut peer,
        ..
    } = degraded;

    // The connection that waited on the held listener is served.
    let written = peer.member_answer().await;
    assert!(
        written.is_empty(),
        "the member, which trusts nobody, wrote nothing back: {written:?}"
    );
    let unanswered = answer(sent).await;
    assert!(
        unanswered.is_err(),
        "a message to a rebuild that did not finish is not acknowledged: {unanswered:?}"
    );
    assert!(
        !fixture.transcript(&session).await.contains(&body),
        "the message is in no transcript"
    );
    // The session stands, and so does its listener.
    assert!(
        tokio::net::UnixStream::connect(member_socket(sockets.path()))
            .await
            .is_ok(),
        "the session the step left still listens on the member's socket"
    );
    fixture.finish().await;
}

/// What the rows that run a spawn's two cleanups do not show of their
/// release, read from the shipped text: the spawn's task disposes through
/// the disposal function at both of its uses, and a pending spawn's cleanup
/// releases at its first failure only, before it keeps its anchor for a
/// retry.
///
/// This is a source row: it reads the shipped text and runs none of it.
/// Each of the two cleanups has a row that runs it: a pending spawn's
/// through a cancelled respawn, the disposal through the function itself.
#[test]
fn a_spawns_cleanup_that_does_not_settle_releases_at_both_uses_and_at_its_first_failure_only() {
    use crate::runtime::tests::fail_stop_cause::{function_body, shipped_code};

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
    let release = "release_listeners_left_by_unsettled_cleanup(";

    let actor = shipped("actor.rs");
    let body_of = |signature: &str| {
        let body = function_body(&actor, signature)
            .unwrap_or_else(|| panic!("actor.rs has no shipped `{signature}`"));
        &actor[body]
    };

    // The disposal of a spawn result nobody takes, and its two uses in the
    // spawn's task.
    let disposal = body_of("async fn dispose_unsettled_provision(");
    assert!(
        disposal.contains(release),
        "a disposal whose retire did not settle releases the listeners of the session it leaves"
    );
    assert_eq!(
        actor.matches("Self::dispose_unsettled_provision(").count(),
        2,
        "the spawn's task disposes through this function at its capability check and when the \
         actor is gone"
    );

    // A pending spawn's cleanup: the first failure only. The text is read
    // without its white space: the formatter breaks these chains over lines.
    let anchored: String = body_of("async fn cleanup_or_retain_pending_spawn_anchor(")
        .split_whitespace()
        .collect();
    let first_failure = anchored
        .find("if!self.pending_spawn_cleanup_anchors.contains_key(&anchor.spawn_ticket){")
        .expect("the anchor's cleanup tells its first failure from a retry's");
    let released = anchored
        .find(release)
        .expect("a pending spawn's failed cleanup releases");
    let retained = anchored
        .find(".insert(anchor.spawn_ticket,anchor.clone());")
        .expect("a pending spawn's failed cleanup keeps its anchor");
    assert!(
        first_failure < released && released < retained,
        "the release is made at the first failure, before the anchor is kept"
    );
}
