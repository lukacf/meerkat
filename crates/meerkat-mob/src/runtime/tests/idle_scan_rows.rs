//! Rows of the idle scan on the runtime-backed fixture: a mob over a session
//! service with a real runtime adapter and real comms runtimes.
//!
//! The scene of every row: a running mob with two turn-driven members that
//! are wired to each other and hosted here. A member's turn is a real
//! runtime turn the fixture can hold, and a peer message from one member to
//! the other travels the real inbox, the runtime's drain and the runtime.

use super::*;
use crate::runtime::actor::idle_scan::test_seam;
use crate::{MobIdleObservation, MobStanding, MobUnknownCause};

/// Bound for steps that must happen promptly; it only turns a hang into a
/// failure.
const STEP: Duration = Duration::from_secs(10);

struct Scene {
    handle: MobHandle,
    service: Arc<RuntimeBackedRealCommsSessionService>,
    first: AgentIdentity,
    second: AgentIdentity,
    first_session: SessionId,
    second_session: SessionId,
}

impl Scene {
    /// Two wired turn-driven members hosted here, both ready.
    async fn two_wired_members(tag: &str) -> Self {
        let (handle, service) =
            create_test_mob_with_runtime_backed_real_comms(sample_definition()).await;
        let first = AgentIdentity::from(format!("scan-{tag}-first").as_str());
        let second = AgentIdentity::from(format!("scan-{tag}-second").as_str());
        let mut sessions = Vec::new();
        for identity in [&first, &second] {
            let session = handle
                .spawn_with_options(
                    ProfileName::from("lead"),
                    identity.clone(),
                    None,
                    Some(crate::MobRuntimeMode::TurnDriven),
                    None,
                )
                .await
                .expect("spawn a turn-driven member")
                .bridge_session_id()
                .expect("a member hosted here has a session")
                .clone();
            sessions.push(session);
        }
        handle
            .wire(first.clone(), second.clone())
            .await
            .expect("wire the two members");
        handle
            .wait_for_ready(Some(STEP))
            .await
            .expect("the members settle ready");
        let second_session = sessions.pop().expect("second session");
        let first_session = sessions.pop().expect("first session");
        Self {
            handle,
            service,
            first,
            second,
            first_session,
            second_session,
        }
    }

    async fn first_member_prompts(&self) -> usize {
        self.service
            .applied_runtime_prompts(&self.first_session)
            .await
            .len()
    }

    /// The second member sends the first a peer message: it travels the
    /// first member's real inbox and the runtime's drain, and the first
    /// member's runtime runs a turn on it.
    async fn peer_message_to_first(&self, text: &str) {
        tokio::time::timeout(
            STEP,
            self.handle.send_peer_message(
                self.second.clone(),
                self.first.clone(),
                text.to_string(),
                HandlingMode::Queue,
            ),
        )
        .await
        .expect("the peer message is answered promptly")
        .expect("the peer message is delivered");
    }

    /// Admit one turn of the first member, as the fixture's rows start one.
    async fn start_first_member_turn(&self, text: &str) {
        let entry = self
            .handle
            .get_member(&self.first)
            .await
            .expect("read the member")
            .expect("the member's roster entry");
        self.handle
            .submit_work(
                entry.agent_runtime_id.clone(),
                entry.fence_token,
                WorkRef::new(),
                WorkSpec::new(text.to_string(), WorkOrigin::Internal),
            )
            .await
            .expect("the member's turn is admitted");
    }

    /// Wait until the first member's runtime has applied `count` prompts.
    async fn first_member_applied(&self, count: usize) {
        let waited = tokio::time::timeout(STEP, async {
            while self.first_member_prompts().await < count {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        assert!(
            waited.is_ok(),
            "the member's runtime turn was not applied: {:?}",
            self.handle.observe_idle().await
        );
    }

    /// Observe until the standing satisfies `settled`, within the step
    /// bound: what a turn leaves behind (a task not yet joined, a guard not
    /// yet settled) reads busy until the actor has taken it back.
    async fn observed(
        &self,
        what: &str,
        settled: impl Fn(&MobStanding) -> bool,
    ) -> MobIdleObservation {
        let waited = tokio::time::timeout(STEP, async {
            loop {
                let observed = self.handle.observe_idle().await.expect("observe");
                if settled(&observed.standing()) {
                    break observed;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let Ok(observed) = waited else {
            panic!(
                "the mob did not stand {what}: {:?}",
                self.handle.observe_idle().await
            );
        };
        observed
    }

    async fn observed_idle(&self) -> MobIdleObservation {
        self.observed("idle", |standing| matches!(standing, MobStanding::Idle))
            .await
    }
}

fn causes_of(observed: &MobIdleObservation) -> Vec<MobUnknownCause> {
    match observed.standing() {
        MobStanding::Unknown(unread) => unread.causes().collect(),
        _ => Vec::new(),
    }
}

/// Observe `handle` until the observation satisfies `settled`, within the
/// step bound.
async fn observed_on(
    handle: &MobHandle,
    what: &str,
    settled: impl Fn(&MobIdleObservation) -> bool,
) -> MobIdleObservation {
    let waited = tokio::time::timeout(STEP, async {
        loop {
            let observed = handle.observe_idle().await.expect("observe");
            if settled(&observed) {
                break observed;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let Ok(observed) = waited else {
        panic!(
            "the mob did not read {what}: {:?}",
            handle.observe_idle().await
        );
    };
    observed
}

/// A running mob on the runtime fixture with no member, standing idle: the
/// scene of the rows whose subject is the actor's own accounting.
async fn mob_with_no_member() -> (MobHandle, Arc<RuntimeBackedRealCommsSessionService>) {
    let (handle, service) =
        create_test_mob_with_runtime_backed_real_comms(sample_definition()).await;
    let quiet = observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    assert!(
        quiet.accounted.is_none() && quiet.unread.is_none(),
        "{quiet:?}"
    );
    (handle, service)
}

/// ROW 1, STABLE IDLE AFTER REAL WORK. One of two wired members runs a real
/// runtime turn to its end, started by a peer message from the other. Once
/// every return is handled the mob stands idle, with nothing accounted and
/// nothing unread; asked again it stands idle again; the released read is
/// true as before; and an idle close then closes it.
#[tokio::test]
async fn a_mob_whose_member_finished_a_real_turn_stands_idle() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("idle").await;
    let applied = scene.first_member_prompts().await;
    scene
        .peer_message_to_first("a peer message that starts one real turn")
        .await;
    scene.first_member_applied(applied + 1).await;

    // What the runtime's quiescence read says of each member once the turn
    // has ended, as the scan reads it.
    tokio::time::sleep(Duration::from_millis(200)).await;
    for (member, session_id) in [
        (&scene.first, &scene.first_session),
        (&scene.second, &scene.second_session),
    ] {
        let comms: Arc<dyn CoreCommsRuntime> = scene
            .service
            .real_comms(session_id)
            .await
            .expect("the member's comms runtime");
        eprintln!(
            "ROW 1 quiescence read of {member}: {:?}",
            scene
                .service
                .runtime_adapter
                .session_quiescence(session_id, &comms)
        );
    }

    let observed = scene.observed_idle().await;
    eprintln!("ROW 1 first observation: {observed:?}");
    assert_eq!(
        observed.standing().as_str(),
        "idle",
        "a running mob whose member's turn has ended stands idle: {observed:?}"
    );
    assert_eq!(observed.standing(), MobStanding::Idle, "{observed:?}");
    assert!(observed.accounted.is_none(), "{observed:?}");
    assert!(observed.unread.is_none(), "{observed:?}");
    assert!(
        observed.is_idle(),
        "the released read is true as before: {observed:?}"
    );

    let again = scene.handle.observe_idle().await.expect("observe again");
    eprintln!("ROW 1 second observation: {again:?}");
    assert_eq!(
        again.standing(),
        MobStanding::Idle,
        "asked again, the quiet mob stands idle again: {again:?}"
    );

    assert_eq!(
        scene.handle.close_if_idle().await.expect("close if idle"),
        crate::CloseIfIdleOutcome::Closed,
        "a mob that stands idle is one an idle close closes"
    );
}

/// ROW 2, BUSY WHILE THE MEMBER WORKS. With the member's runtime turn held
/// the mob stands busy, by the released count of runs (the member's session
/// holds accepted work); once the turn is released and has ended it stands
/// idle.
#[tokio::test]
async fn a_mob_whose_member_runs_a_held_turn_stands_busy_until_it_ends() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("busy").await;
    scene.observed_idle().await;
    let applied = scene.first_member_prompts().await;

    scene.service.set_block_runtime_turns(true);
    let started = scene.service.runtime_turn_started.notified();
    tokio::pin!(started);
    started.as_mut().enable();
    scene
        .start_first_member_turn("a turn the fixture holds")
        .await;
    tokio::time::timeout(STEP, started)
        .await
        .expect("the member's runtime turn starts and is held");

    let held = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW 2 while the turn is held: {held:?}");
    assert_eq!(held.standing(), MobStanding::Busy, "{held:?}");
    assert!(
        held.busy.runs >= 1,
        "busy by the released count of runs: the member's session holds accepted work: {held:?}"
    );
    assert!(!held.is_idle(), "{held:?}");

    scene.service.set_block_runtime_turns(false);
    scene.service.release_runtime_turns();
    scene.first_member_applied(applied + 1).await;
    let ended = scene.observed_idle().await;
    eprintln!("ROW 2 after the turn ended: {ended:?}");
    assert_eq!(ended.standing(), MobStanding::Idle, "{ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
}

/// What row 3's hook does between the scan's two passes: one real runtime
/// turn of the first member, from its admission to its end, and then a wait
/// until that member reads quiet again. The member's generation moves and
/// nothing is left in flight. Runs without the mob's actor, which is inside
/// its scan.
async fn run_one_turn_between_passes(
    service: Arc<RuntimeBackedRealCommsSessionService>,
    session_id: SessionId,
    failed: Arc<std::sync::Mutex<Vec<String>>>,
) {
    let fail = |what: String| {
        failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(what);
    };
    let input = meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
        "a turn between the scan's two passes",
        None,
    ));
    let completion = match service
        .runtime_adapter
        .accept_input_with_completion(&session_id, input)
        .await
    {
        Ok((_, Some(completion))) => completion,
        Ok((outcome, None)) => {
            fail(format!("the input registered no completion: {outcome:?}"));
            return;
        }
        Err(error) => {
            fail(format!("the runtime refused the input: {error}"));
            return;
        }
    };
    if tokio::time::timeout(STEP, completion.wait()).await.is_err() {
        fail("the turn between the passes did not end".to_string());
        return;
    }
    let Some(comms) = service.real_comms(&session_id).await else {
        fail("the member has no comms runtime".to_string());
        return;
    };
    let comms: Arc<dyn CoreCommsRuntime> = comms;
    let quiet = tokio::time::timeout(STEP, async {
        loop {
            let read = service
                .runtime_adapter
                .session_quiescence(&session_id, &comms);
            if matches!(
                &read,
                meerkat_runtime::SessionQuiescenceRead::Registered(quiescence)
                    if quiescence.is_quiet()
            ) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    if quiet.is_err() {
        fail(format!(
            "the member did not read quiet again: {:?}",
            service
                .runtime_adapter
                .session_quiescence(&session_id, &comms)
        ));
    }
}

/// ROW 3, UNKNOWN `unstable` WHEN A TRANSFER HAPPENS BETWEEN THE TWO
/// SAMPLES. A hook between the scan's two passes runs one real turn of a
/// member to its end. When it fires on every attempt the mob stands unknown
/// and names exactly `unstable`, never idle; when it fires only on the first
/// attempt the repeat of the scan reads idle.
#[tokio::test]
async fn a_transfer_between_the_scans_two_passes_stands_unknown_unstable() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("unstable").await;
    scene.observed_idle().await;
    let mob_id = scene.handle.mob_id().clone();
    let failed = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let attempts = Arc::new(AtomicUsize::new(0));

    // On every attempt.
    {
        let service = Arc::clone(&scene.service);
        let session_id = scene.first_session.clone();
        let hook_failed = Arc::clone(&failed);
        let hook_attempts = Arc::clone(&attempts);
        let _hook = test_seam::between_passes(&mob_id, move |_attempt| {
            hook_attempts.fetch_add(1, Ordering::SeqCst);
            Box::pin(run_one_turn_between_passes(
                Arc::clone(&service),
                session_id.clone(),
                Arc::clone(&hook_failed),
            ))
        });
        let moved = scene.handle.observe_idle().await.expect("observe");
        eprintln!("ROW 3 a transfer on every attempt: {moved:?}");
        assert!(
            failed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "the hook's turn ran to its end: {failed:?}"
        );
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            crate::runtime::actor::idle_scan::IDLE_SCAN_ATTEMPTS,
            "the scan was repeated to its bound"
        );
        assert!(
            !matches!(moved.standing(), MobStanding::Idle),
            "a mob whose evidence moved under the scan never stands idle: {moved:?}"
        );
        assert_eq!(
            causes_of(&moved),
            [MobUnknownCause::Unstable],
            "the mob stands unknown and names exactly `unstable`: {moved:?}"
        );
        assert!(moved.accounted.is_none(), "{moved:?}");
        assert!(moved.is_idle(), "the released read is unchanged: {moved:?}");
    }

    // Only on the first attempt: the repeat reads idle.
    attempts.store(0, Ordering::SeqCst);
    {
        let service = Arc::clone(&scene.service);
        let session_id = scene.first_session.clone();
        let hook_failed = Arc::clone(&failed);
        let hook_attempts = Arc::clone(&attempts);
        let _hook = test_seam::between_passes(&mob_id, move |attempt| {
            hook_attempts.fetch_add(1, Ordering::SeqCst);
            if attempt == 1 {
                Box::pin(run_one_turn_between_passes(
                    Arc::clone(&service),
                    session_id.clone(),
                    Arc::clone(&hook_failed),
                ))
            } else {
                Box::pin(async {})
            }
        });
        let repeated = scene.handle.observe_idle().await.expect("observe");
        eprintln!("ROW 3 a transfer on the first attempt only: {repeated:?}");
        assert!(
            failed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_empty(),
            "the hook's turn ran to its end: {failed:?}"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 2, "one repeat was enough");
        assert_eq!(
            repeated.standing(),
            MobStanding::Idle,
            "the repeat of the scan reads idle: {repeated:?}"
        );
    }
}

/// ROW 4, UNKNOWN WHEN A READ IS MISSING. While the session service cannot
/// say which removed session actors are still exiting, the quiet mob stands
/// unknown and names exactly `session_exit_unread`; once the service
/// answers again it stands idle.
#[tokio::test]
async fn a_service_that_cannot_answer_the_exits_read_stands_unknown() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("exits").await;
    scene.observed_idle().await;

    scene.service.set_removed_actor_exits_unanswered(true);
    let unanswered = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW 4 the exits read is missing: {unanswered:?}");
    assert_eq!(
        causes_of(&unanswered),
        [MobUnknownCause::SessionExitUnread],
        "the mob stands unknown and names exactly `session_exit_unread`: {unanswered:?}"
    );
    assert!(unanswered.accounted.is_none(), "{unanswered:?}");
    assert!(
        unanswered.is_idle(),
        "the released read is unchanged: {unanswered:?}"
    );

    scene.service.set_removed_actor_exits_unanswered(false);
    let answered = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW 4 the exits read answers again: {answered:?}");
    assert_eq!(answered.standing(), MobStanding::Idle, "{answered:?}");
    let _ = &scene.second_session;
}

impl Scene {
    /// Observe until the observation satisfies `settled`, within the step
    /// bound.
    async fn observed_when(
        &self,
        what: &str,
        settled: impl Fn(&MobIdleObservation) -> bool,
    ) -> MobIdleObservation {
        let waited = tokio::time::timeout(STEP, async {
            loop {
                let observed = self.handle.observe_idle().await.expect("observe");
                if settled(&observed) {
                    break observed;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        let Ok(observed) = waited else {
            panic!(
                "the mob did not read {what}: {:?}",
                self.handle.observe_idle().await
            );
        };
        observed
    }
}

/// IDLE AGAIN AFTER A RETIRED MEMBER. A removed session actor that is still
/// exiting is work until it has exited: while the exit of a retired
/// member's session is held the mob stands busy by that exit, and once it
/// has finished the mob stands idle again. A pending exit under a session
/// this actor never bound cannot be told from another mob's: unknown, with
/// `session_exit_unread` and its count, until it has finished.
#[tokio::test]
async fn a_retired_members_pending_exit_is_busy_and_an_unbound_one_is_unknown() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("retired").await;
    // The scan has seen the second member's session on the roster.
    scene.observed_idle().await;

    scene.service.hold_removed_actor_exit(&scene.second_session);
    scene
        .handle
        .retire(scene.second.clone())
        .await
        .expect("retire the second member");
    let exiting = scene
        .observed_when("busy by the retired member's pending exit", |observed| {
            observed.accounted.session_exits_pending == 1
                && observed.busy.is_idle()
                && observed.machine_held.is_none()
        })
        .await;
    eprintln!("ROW a retired member's exit is held: {exiting:?}");
    assert_eq!(exiting.standing(), MobStanding::Busy, "{exiting:?}");
    assert_eq!(exiting.unread.exits_pending_unbound, 0, "{exiting:?}");
    assert!(
        exiting.is_idle(),
        "the released read does not know the exit: {exiting:?}"
    );

    scene
        .service
        .release_removed_actor_exit(&scene.second_session);
    let exited = scene.observed_idle().await;
    eprintln!("ROW the retired member's exit has finished: {exited:?}");
    assert!(
        exited.accounted.is_none() && exited.unread.is_none(),
        "{exited:?}"
    );

    // An exit under a session this actor never bound.
    let foreign = SessionId::new();
    scene.service.hold_removed_actor_exit(&foreign);
    let unbound = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW an exit this actor never bound is pending: {unbound:?}");
    assert_eq!(
        causes_of(&unbound),
        [MobUnknownCause::SessionExitUnread],
        "{unbound:?}"
    );
    assert_eq!(unbound.unread.exits_pending_unbound, 1, "{unbound:?}");
    assert_eq!(unbound.accounted.session_exits_pending, 0, "{unbound:?}");
    scene.service.release_removed_actor_exit(&foreign);
    let cleared = scene.handle.observe_idle().await.expect("observe");
    assert_eq!(cleared.standing(), MobStanding::Idle, "{cleared:?}");
}

/// A QUEUED ACTOR COMMAND BEHIND THE OBSERVATION. A command that entered
/// the actor's queue while the observation ran is work the actor has not
/// looked at: the observation is not idle, by the count of queued commands.
/// (A mob with no member: the subject is the actor's own queue.)
#[tokio::test]
async fn a_command_queued_behind_the_observation_is_not_idle() {
    let _serial = lock_real_comms_tests();
    let (handle, _service) = mob_with_no_member().await;
    let mob_id = handle.mob_id().clone();

    let queued_once = Arc::new(AtomicBool::new(false));
    let hook_handle = handle.clone();
    let hook_queued = Arc::clone(&queued_once);
    let hook = test_seam::between_passes(&mob_id, move |_attempt| {
        let handle = hook_handle.clone();
        let first = !hook_queued.swap(true, Ordering::SeqCst);
        Box::pin(async move {
            if !first {
                return;
            }
            // Another caller's command (a second observation), sent while
            // the actor is inside its scan: it waits in the actor's queue.
            let sender = handle.clone();
            tokio::spawn(async move {
                let _ = sender.observe_idle().await;
            });
            let deadline = std::time::Instant::now() + STEP;
            while handle.command_tx.capacity() == handle.command_tx.max_capacity()
                && std::time::Instant::now() < deadline
            {
                tokio::task::yield_now().await;
            }
        })
    });
    let observed = handle.observe_idle().await.expect("observe");
    drop(hook);
    eprintln!("ROW a command is queued behind the observation: {observed:?}");
    assert!(
        observed.accounted.queued_commands >= 1,
        "the queued command is accounted for: {observed:?}"
    );
    assert_eq!(observed.standing(), MobStanding::Busy, "{observed:?}");
    assert!(
        observed.is_idle(),
        "the released read does not count it: {observed:?}"
    );
    let after = observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    assert_eq!(after.accounted.queued_commands, 0, "{after:?}");
}

/// A WORK TASK. A task of the actor's work set counts from its spawn: held
/// before its body starts, the mob stands busy by the count of work tasks;
/// released, ended and joined, the mob stands idle. (That a task which is
/// running, or has ended and is not joined yet, still counts is pinned by
/// the rows of the task sets themselves: from outside the actor the join
/// cannot be told from the task's end.)
#[tokio::test]
async fn a_held_work_task_is_busy_until_it_is_joined() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("worktask").await;
    scene.observed_idle().await;
    let mob_id = scene.handle.mob_id().clone();

    let mut hold = crate::runtime::actor_task_sets::test_hold::hold_work_task(
        &mob_id,
        "settle_member_retained_run",
    );
    let caller = scene.handle.clone();
    let member = scene.first.clone();
    let settling = tokio::spawn(async move { caller.settle_member_retained_run(&member).await });
    tokio::time::timeout(STEP, hold.wait_spawned(1))
        .await
        .expect("the actor spawns the work task");

    let held = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW a work task is held before it starts: {held:?}");
    assert_eq!(held.accounted.work_tasks, 1, "{held:?}");
    assert_eq!(held.standing(), MobStanding::Busy, "{held:?}");
    assert!(
        held.is_idle(),
        "the released read does not count it: {held:?}"
    );

    hold.release();
    let _ = tokio::time::timeout(STEP, settling)
        .await
        .expect("the released task answers its caller");
    let joined = scene.observed_idle().await;
    eprintln!("ROW the work task has ended and is joined: {joined:?}");
    assert_eq!(joined.accounted.work_tasks, 0, "{joined:?}");
}

/// THE WORK GUARD. A guard taken and not yet settled is work that left its
/// caller: busy by the count of guarded work, whether or not anything has
/// polled the work. Settled: idle. A mob-owned guard dropped unsettled is
/// work lost from view: unknown with `detached_work_lost`, and it stays so.
/// The idle close reads none of it: with a guard open the released read
/// says idle, and an idle close would close. (A mob with no member: the
/// subject is the actor's own accounting.)
#[tokio::test]
async fn an_open_work_guard_is_busy_and_a_lost_one_is_unknown() {
    let _serial = lock_real_comms_tests();
    let (handle, _service) = mob_with_no_member().await;

    // Taken, and nothing polls it.
    let guard = handle.work_guards.take("row_guard");
    let open = handle.observe_idle().await.expect("observe");
    eprintln!("ROW a work guard is open: {open:?}");
    assert_eq!(open.accounted.guarded_work, 1, "{open:?}");
    assert_eq!(open.standing(), MobStanding::Busy, "{open:?}");
    assert!(
        open.is_idle(),
        "the released read, on which the idle close is decided, does not read the guard: \
         {open:?}"
    );
    assert!(open.busy.is_idle(), "{open:?}");

    guard.settle();
    let settled = handle.observe_idle().await.expect("observe");
    assert_eq!(settled.standing(), MobStanding::Idle, "{settled:?}");

    // A mob-owned guard dropped unsettled.
    drop(handle.work_guards.take("row_lost_guard"));
    let lost = handle.observe_idle().await.expect("observe");
    eprintln!("ROW a mob-owned work guard was lost: {lost:?}");
    assert_eq!(
        causes_of(&lost),
        [MobUnknownCause::DetachedWorkLost],
        "{lost:?}"
    );
    assert!(lost.accounted.is_none(), "{lost:?}");
    let still = handle.observe_idle().await.expect("observe");
    assert_eq!(
        causes_of(&still),
        [MobUnknownCause::DetachedWorkLost],
        "lost work stays lost: {still:?}"
    );

    // The idle close decides on the released read alone: it closes a mob
    // whose typed standing is unknown.
    assert_eq!(
        handle.close_if_idle().await.expect("close if idle"),
        crate::CloseIfIdleOutcome::Closed,
        "the idle close does not read the new evidence"
    );
}

/// THE REMOVED SESSION ACTORS, ON A MOB WITH NO MEMBER. A pending exit under
/// a session this actor never bound cannot be told from another mob's:
/// unknown with `session_exit_unread` and its count, idle once the exit has
/// finished. A service that cannot answer the read is never read as
/// "nothing pending": unknown with `session_exit_unread` and no count, idle
/// once it answers again.
#[tokio::test]
async fn an_exit_this_actor_never_bound_and_an_unanswered_read_are_unknown() {
    let _serial = lock_real_comms_tests();
    let (handle, service) = mob_with_no_member().await;

    let foreign = SessionId::new();
    service.hold_removed_actor_exit(&foreign);
    let unbound = handle.observe_idle().await.expect("observe");
    eprintln!("ROW an exit this actor never bound is pending: {unbound:?}");
    assert_eq!(
        causes_of(&unbound),
        [MobUnknownCause::SessionExitUnread],
        "{unbound:?}"
    );
    assert_eq!(unbound.unread.exits_pending_unbound, 1, "{unbound:?}");
    assert!(unbound.accounted.is_none(), "{unbound:?}");
    assert!(
        unbound.is_idle(),
        "the released read does not know the exit: {unbound:?}"
    );
    service.release_removed_actor_exit(&foreign);
    let finished = handle.observe_idle().await.expect("observe");
    assert_eq!(finished.standing(), MobStanding::Idle, "{finished:?}");

    service.set_removed_actor_exits_unanswered(true);
    let unanswered = handle.observe_idle().await.expect("observe");
    eprintln!("ROW the service cannot answer the exits read: {unanswered:?}");
    assert_eq!(
        causes_of(&unanswered),
        [MobUnknownCause::SessionExitUnread],
        "{unanswered:?}"
    );
    assert_eq!(unanswered.unread.exits_pending_unbound, 0, "{unanswered:?}");
    service.set_removed_actor_exits_unanswered(false);
    let answered = handle.observe_idle().await.expect("observe");
    assert_eq!(answered.standing(), MobStanding::Idle, "{answered:?}");
}

/// THE OPERATIONS ADAPTER'S BINDINGS ARE TAKEN BY A TRY. Holders of the
/// bindings' lock call the operations registry under it, and such a call can
/// wait behind a store write, so the scan never waits for that lock. With
/// the lock held by another thread the observation answers at once, and what
/// it says of the members' operations is that they were not validated:
/// `member_work_unvalidated`, never idle. With the lock free again the
/// cause is gone.
#[tokio::test]
async fn the_scan_does_not_wait_for_the_operations_adapters_bindings() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("bindings").await;
    scene.observed_idle().await;
    let mob_id = scene.handle.mob_id().clone();

    // A scan of the mob hands out its actor's adapter.
    let (adapter, before) = tokio::time::timeout(STEP, async {
        loop {
            test_seam::ask_ops_adapter(&mob_id);
            let observed = scene.handle.observe_idle().await.expect("observe");
            if let Some(adapter) = test_seam::take_ops_adapter(&mob_id) {
                break (adapter, observed);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a scan of the running mob hands out its adapter");
    assert_eq!(before.standing(), MobStanding::Idle, "{before:?}");

    // Another thread holds the bindings' lock, as a holder that calls the
    // registry under it does. It lets go by itself well after the step
    // bound, so a scan that waited for the lock would answer late, not hang.
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        adapter.hold_bindings_for_test(|| {
            let _ = held_tx.send(());
            let _ = release_rx.recv_timeout(STEP * 3);
        });
    });
    held_rx.recv().expect("the holder holds the bindings' lock");

    let asked = std::time::Instant::now();
    let observed = tokio::time::timeout(STEP, scene.handle.observe_idle())
        .await
        .expect("the observation does not wait for the bindings' lock")
        .expect("observe");
    let took = asked.elapsed();
    eprintln!("ROW the bindings' lock is held: answered in {took:?}: {observed:?}");
    assert!(
        took < STEP,
        "the observation answered within the step bound: {took:?}"
    );
    assert_eq!(
        observed.unread.member_work_unvalidated, 1,
        "the members' operations were not matched: {observed:?}"
    );
    assert_eq!(
        causes_of(&observed),
        [MobUnknownCause::MemberWorkUnvalidated],
        "unknown, by that cause alone: {observed:?}"
    );
    assert!(observed.accounted.is_none(), "{observed:?}");

    release_tx.send(()).expect("release the holder");
    holder.join().expect("the holder ends");
    let after = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW the bindings' lock is free again: {after:?}");
    assert_eq!(after.standing(), MobStanding::Idle, "{after:?}");
}

/// AN INBOX WITH AN ITEM. An item in a member's inbox that the runtime has
/// not taken yet is that member's work: busy by the count of members with
/// work. The item is put into the inbox between the scan's two passes, so
/// the second pass reads it before the member's drain has run.
#[tokio::test]
async fn an_item_in_a_members_inbox_is_busy() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("inbox").await;
    scene.observed_idle().await;
    let mob_id = scene.handle.mob_id().clone();
    let comms = scene
        .service
        .real_comms(&scene.first_session)
        .await
        .expect("the first member's comms runtime");

    let injected = Arc::new(std::sync::Mutex::new(None::<String>));
    let hook_injected = Arc::clone(&injected);
    let hook = test_seam::between_passes(&mob_id, move |attempt| {
        if attempt == 1 {
            let injector = comms.event_injector();
            let outcome = meerkat_core::EventInjector::inject(
                injector.as_ref(),
                ContentInput::Text("an event in the member's inbox".to_string()),
                meerkat_core::config::PlainEventSource::Rpc,
                HandlingMode::Queue,
                None,
            );
            *hook_injected
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(format!("{outcome:?}"));
        }
        Box::pin(async {})
    });
    let observed = scene.handle.observe_idle().await.expect("observe");
    drop(hook);
    eprintln!("ROW an item is in a member's inbox: {observed:?} (inject: {injected:?})");
    assert!(
        observed.accounted.member_work >= 1,
        "the member's inbox item is accounted for as its work: {observed:?}"
    );
    assert_eq!(observed.standing(), MobStanding::Busy, "{observed:?}");
    // The member's drain takes the item, the runtime runs it, and the mob
    // is idle again.
    scene.observed_idle().await;
}

/// A DRAIN SLOT THAT DOES NOT HOLD THE MEMBER'S RUNTIME. When the session
/// service hands out another comms runtime for a member than the one its
/// session's drain task serves, the drain's marker says nothing about the
/// inbox that was read: unknown with `member_inbox_unread`, never idle.
#[tokio::test]
async fn a_member_whose_drain_serves_another_runtime_is_unknown() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("drain").await;
    scene.observed_idle().await;

    let other = Arc::new(
        meerkat_comms::CommsRuntime::inproc_only("scan-drain-another-runtime")
            .expect("create another comms runtime"),
    );
    let served = scene
        .service
        .sessions
        .write()
        .await
        .insert(scene.first_session.clone(), other)
        .expect("the member's own comms runtime");
    let observed = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW a member's drain serves another runtime: {observed:?}");
    assert_eq!(
        causes_of(&observed),
        [MobUnknownCause::MemberInboxUnread],
        "{observed:?}"
    );
    assert_eq!(observed.unread.member_inbox_unread, 1, "{observed:?}");

    scene
        .service
        .sessions
        .write()
        .await
        .insert(scene.first_session.clone(), served);
    let restored = scene.handle.observe_idle().await.expect("observe");
    assert_eq!(restored.standing(), MobStanding::Idle, "{restored:?}");
}

/// A MEMBER OF ANOTHER MOB SEATED UNDER A MEMBER'S SESSION. A member of this
/// mob may own a mob of its own: that mob's members are seated as standing
/// operations in this member's session. They are no members of this mob, and
/// this observation does not read their work: unknown with
/// `owned_mob_members_unread` and the count, never idle, until the operation
/// has ended. The fixture seats the other mob's member where a mob seats
/// one: an operation of the member kind, running, in the registry of the
/// first member's session, whose child is no member of this mob.
#[tokio::test]
async fn a_member_of_another_mob_seated_under_a_members_session_is_unknown() {
    use meerkat_core::ops::OperationId;
    use meerkat_core::ops_lifecycle::{
        OperationKind, OperationSource, OperationSpec, OpsLifecycleRegistry,
    };

    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("owned").await;
    scene.observed_idle().await;
    let registry = scene
        .service
        .runtime_adapter
        .ops_lifecycle_registry(&scene.first_session)
        .await
        .expect("the first member's operations registry");

    let other_mobs_member = SessionId::new();
    let operation_id = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: operation_id.clone(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: scene.first_session.clone(),
            display_name: "a member of another mob".to_string(),
            source_label: "idle-scan-row".to_string(),
            operation_source: Some(OperationSource::session_child(other_mobs_member.clone())),
            child_session_id: Some(other_mobs_member),
            expect_peer_channel: false,
        })
        .expect("register the other mob's member");
    registry
        .provisioning_succeeded(&operation_id)
        .expect("the other mob's member is seated");

    let observed = scene
        .observed_when("unknown by another mob's member", |observed| {
            observed.unread.owned_mob_members_unread == 1 && observed.accounted.is_none()
        })
        .await;
    eprintln!("ROW another mob's member is seated under a member's session: {observed:?}");
    assert_eq!(
        causes_of(&observed),
        [MobUnknownCause::OwnedMobMembersUnread],
        "{observed:?}"
    );
    assert!(
        observed.is_idle(),
        "the released read does not know it: {observed:?}"
    );

    registry
        .request_retire(&operation_id)
        .expect("the other mob's member retires");
    registry
        .mark_retired(&operation_id)
        .expect("the other mob's member has retired");
    let ended = scene.observed_idle().await;
    assert_eq!(ended.unread.owned_mob_members_unread, 0, "{ended:?}");
}

/// A SEATED MEMBER WHOSE OPERATION ENDED BEHIND THE MOB'S BACK. The mob
/// holds the member as seated; the registry of the session that owns the
/// member's operation no longer holds it as running or in flight: unknown
/// with `member_operation_missing` and the count, never idle. The fixture
/// ends the second member's own operation directly in the registry that
/// holds it, with no command to the mob.
#[tokio::test]
async fn a_seated_member_whose_operation_ended_behind_the_mob_is_unknown() {
    use meerkat_core::ops_lifecycle::{
        OperationKind, OperationSource, OperationStatus, OpsLifecycleRegistry,
    };

    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("missing").await;
    scene.observed_idle().await;

    // The registry that holds the second member's standing operation: the
    // one of the session that owns it.
    let member = OperationSource::session_child(scene.second_session.clone());
    let mut held = None;
    for owner in [&scene.first_session, &scene.second_session] {
        let Some(registry) = scene
            .service
            .runtime_adapter
            .ops_lifecycle_registry(owner)
            .await
        else {
            continue;
        };
        let operations = registry.list_operations().expect("list operations");
        eprintln!("ROW operations in the registry of {owner}: {operations:?}");
        if let Some(operation) = operations.into_iter().find(|operation| {
            operation.kind == OperationKind::MobMemberChild
                && operation.status == OperationStatus::Running
                && operation.operation_source.as_ref() == Some(&member)
        }) {
            held = Some((owner.clone(), registry, operation.id));
        }
    }
    let (owner, registry, operation_id) =
        held.expect("the second member's standing operation is in a member's registry");
    eprintln!("ROW the second member's operation {operation_id} is owned by {owner}");

    registry
        .request_retire(&operation_id)
        .expect("end the member's operation: retiring");
    registry
        .mark_retired(&operation_id)
        .expect("end the member's operation: retired");

    let observed = scene
        .observed_when("unknown by the missing member operation", |observed| {
            observed.unread.member_operation_missing == 1 && observed.accounted.is_none()
        })
        .await;
    eprintln!("ROW a seated member's operation ended behind the mob: {observed:?}");
    assert_eq!(
        causes_of(&observed),
        [MobUnknownCause::MemberOperationMissing],
        "{observed:?}"
    );
    let still = scene.handle.observe_idle().await.expect("observe");
    assert_ne!(still.standing(), MobStanding::Idle, "{still:?}");
}

/// AN AUTONOMOUS MEMBER AT REST. A member that runs on its own loop is the
/// other kind of member: the row prints what the runtime's quiescence read
/// says of it once its start has settled, and asks whether its mob stands
/// idle.
#[tokio::test]
async fn a_mob_whose_autonomous_member_is_at_rest_stands_idle() {
    let _serial = lock_real_comms_tests();
    let (handle, service) =
        create_test_mob_with_runtime_backed_real_comms(sample_definition()).await;
    let identity = AgentIdentity::from("scan-autonomous");
    let session_id = handle
        .spawn_with_options(
            ProfileName::from("lead"),
            identity.clone(),
            None,
            Some(crate::MobRuntimeMode::AutonomousHost),
            None,
        )
        .await
        .expect("spawn an autonomous member")
        .bridge_session_id()
        .expect("a member hosted here has a session")
        .clone();
    handle
        .wait_for_ready(Some(STEP))
        .await
        .expect("the member settles ready");

    let comms: Arc<dyn CoreCommsRuntime> = service
        .real_comms(&session_id)
        .await
        .expect("the member's comms runtime");
    let mut last = None;
    let waited = tokio::time::timeout(STEP, async {
        loop {
            let observed = handle.observe_idle().await.expect("observe");
            let idle = observed.standing() == MobStanding::Idle;
            last = Some(observed);
            if idle {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    eprintln!(
        "ROW an autonomous member at rest, quiescence read of {identity}: {:?}",
        service
            .runtime_adapter
            .session_quiescence(&session_id, &comms)
    );
    eprintln!("ROW an autonomous member at rest, last observation: {last:?}");
    let kickoff = handle
        .wait_for_kickoff_complete(Some(Duration::from_secs(2)))
        .await
        .map(|members| members.len());
    eprintln!(
        "ROW an autonomous member at rest, kickoff wait: {kickoff:?}; prompts its runtime \
         applied: {}",
        service.applied_runtime_prompts(&session_id).await.len()
    );
    assert!(
        waited.is_ok(),
        "a mob whose autonomous member is at rest stands idle: {last:?}"
    );
    let observed = last.expect("an observation");
    assert!(
        observed.accounted.is_none() && observed.unread.is_none(),
        "{observed:?}"
    );
}
