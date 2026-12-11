//! Rows of the idle scan on the runtime-backed fixture: a mob over a session
//! service with a real runtime adapter and real comms runtimes.
//!
//! The scene of every row: a running mob with two turn-driven members that
//! are wired to each other and hosted here. A member's turn is a real
//! runtime turn the fixture can hold, and a peer message from one member to
//! the other travels the real inbox, the runtime's drain and the runtime.

use super::*;
use crate::runtime::actor::idle_scan::test_seam;
use crate::runtime::idle_marks::HandoverSite;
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
        Self::seated(handle, service, tag).await
    }

    /// [`Self::two_wired_members`] on a mob and a service the row made.
    async fn seated(
        handle: MobHandle,
        service: Arc<RuntimeBackedRealCommsSessionService>,
        tag: &str,
    ) -> Self {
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

/// Whether `observed` is the unknown the scan gives when a non-waiting read
/// of a member was not available on an attempt: it names
/// `member_work_unvalidated`, and beside it only `unstable` and the causes
/// in `also` (the ones the row itself set up). The scan does not repeat
/// such an attempt, so an observation a row expected idle can end with this
/// answer: it is a correct one, and never idle.
fn unknown_for_an_unavailable_read(
    observed: &MobIdleObservation,
    also: &[MobUnknownCause],
) -> bool {
    let causes = causes_of(observed);
    causes.contains(&MobUnknownCause::MemberWorkUnvalidated)
        && causes.iter().all(|cause| {
            matches!(
                cause,
                MobUnknownCause::MemberWorkUnvalidated | MobUnknownCause::Unstable
            ) || also.contains(cause)
        })
}

/// A direct observation a row expects idle, read as the typed answer it is.
/// Idle is the expected answer. The unknown of an unavailable member read
/// ([`unknown_for_an_unavailable_read`]), or of evidence that moved under
/// every attempt (`unstable` alone), is a correct answer too: the row then
/// asks again within the step bound, and every answer on the way must be
/// one of those. Any other answer fails the row with the answer it got.
/// When the scan repeats is the scan's own: nothing here changes it.
async fn idle_on_a_direct_ask(
    handle: &MobHandle,
    what: &str,
    also: &[MobUnknownCause],
) -> MobIdleObservation {
    let waited = tokio::time::timeout(STEP, async {
        loop {
            let observed = handle.observe_idle().await.expect("observe");
            if observed.standing() == MobStanding::Idle {
                break observed;
            }
            let moved_only = causes_of(&observed) == [MobUnknownCause::Unstable];
            assert!(
                moved_only || unknown_for_an_unavailable_read(&observed, also),
                "{what}: expected idle, or unknown for evidence that moved or a member read \
                 that was not available: {observed:?}"
            );
            eprintln!("ROW {what}: a conservative unknown on the way to idle: {observed:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let Ok(observed) = waited else {
        panic!(
            "{what}: the mob did not stand idle: {:?}",
            handle.observe_idle().await
        );
    };
    observed
}

/// A direct observation a row expects unknown for `cause` alone, read as
/// the typed answer it is. The scan repeats an attempt only while what
/// stands between its answer and idle is something a repeat can cure, and
/// an attempt that carries `cause` is not one of those. So where evidence
/// moved between the two passes of that attempt the answer names `unstable`
/// beside `cause`, and where a member's read was not available it is the
/// unknown of [`unknown_for_an_unavailable_read`] with `cause` in it. Both
/// are correct answers: the row then asks again within the step bound, and
/// every answer on the way must be one of those. Any other answer fails the
/// row with the answer it got. When the scan repeats is the scan's own:
/// nothing here changes it.
async fn unknown_on_a_direct_ask(
    handle: &MobHandle,
    what: &str,
    cause: MobUnknownCause,
) -> MobIdleObservation {
    let waited = tokio::time::timeout(STEP, async {
        loop {
            let observed = handle.observe_idle().await.expect("observe");
            let causes = causes_of(&observed);
            if causes == [cause] {
                break observed;
            }
            let named = causes.contains(&cause);
            let moved_beside = causes
                .iter()
                .all(|other| *other == cause || *other == MobUnknownCause::Unstable);
            assert!(
                named && (moved_beside || unknown_for_an_unavailable_read(&observed, &[cause])),
                "{what}: expected unknown for {cause:?} alone, or beside it evidence that moved \
                 or a member read that was not available: {observed:?}"
            );
            eprintln!(
                "ROW {what}: a conservative unknown on the way to {cause:?} alone: {observed:?}"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let Ok(observed) = waited else {
        panic!(
            "{what}: the mob did not stand unknown for {cause:?} alone: {:?}",
            handle.observe_idle().await
        );
    };
    observed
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

/// ROW 3, CASE ONE: UNKNOWN `unstable` WHEN THE EVIDENCE MOVES BETWEEN THE
/// TWO SAMPLES, AND THE REPEAT WHEN IT IS OWED. A hook between the scan's
/// two passes takes one of the mob's own work guards and settles it at
/// once: the guard's total moves under the attempt and nothing is open at
/// either end. No member and no lock of the runtime is touched, so every
/// member read stays as it is at rest. When the hook fires on every attempt
/// the mob stands unknown and names exactly `unstable`, never idle; when it
/// fires only on the first attempt the repeat of the scan reads idle.
#[tokio::test]
async fn a_guard_taken_between_the_scans_two_passes_stands_unknown_unstable() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("unstable").await;
    scene.observed_idle().await;
    let mob_id = scene.handle.mob_id().clone();
    let attempts = Arc::new(AtomicUsize::new(0));

    // On every attempt.
    {
        let guards = scene.handle.work_guards.clone();
        let hook_attempts = Arc::clone(&attempts);
        let _hook = test_seam::between_passes(&mob_id, move |_attempt| {
            hook_attempts.fetch_add(1, Ordering::SeqCst);
            guards.take("row_guard_between_passes").settle();
            Box::pin(async {})
        });
        let moved = scene.handle.observe_idle().await.expect("observe");
        eprintln!("ROW 3 case one, a guard on every attempt: {moved:?}");
        assert!(
            !matches!(moved.standing(), MobStanding::Idle),
            "a mob whose evidence moved under the scan never stands idle: {moved:?}"
        );
        // The typed answer decides what else holds. Unknown with `unstable`
        // alone: every attempt found the evidence moving, so the scan was
        // repeated to its bound. Unknown that also names an unavailable
        // member read: that attempt is not repeated, so the scan stopped at
        // it.
        let made = attempts.load(Ordering::SeqCst);
        if causes_of(&moved) == [MobUnknownCause::Unstable] {
            assert_eq!(
                made,
                crate::runtime::actor::idle_scan::IDLE_SCAN_ATTEMPTS,
                "the scan was repeated to its bound: {moved:?}"
            );
        } else {
            assert!(
                unknown_for_an_unavailable_read(&moved, &[]),
                "unknown with `unstable` alone, or for a member read that was not \
                 available: {moved:?}"
            );
            eprintln!(
                "ROW 3 case one, every attempt: CONSERVATIVE BRANCH, the repeat to the bound \
                 was not shown on this run"
            );
            assert!(
                (1..=crate::runtime::actor::idle_scan::IDLE_SCAN_ATTEMPTS).contains(&made),
                "attempts {made}: {moved:?}"
            );
        }
        assert!(moved.accounted.is_none(), "{moved:?}");
        assert!(moved.is_idle(), "the released read is unchanged: {moved:?}");
    }

    // Only on the first attempt: the repeat reads idle.
    attempts.store(0, Ordering::SeqCst);
    {
        let guards = scene.handle.work_guards.clone();
        let hook_attempts = Arc::clone(&attempts);
        let _hook = test_seam::between_passes(&mob_id, move |attempt| {
            hook_attempts.fetch_add(1, Ordering::SeqCst);
            if attempt == 1 {
                guards.take("row_guard_between_passes").settle();
            }
            Box::pin(async {})
        });
        let repeated = scene.handle.observe_idle().await.expect("observe");
        eprintln!("ROW 3 case one, a guard on the first attempt only: {repeated:?}");
        // Idle: the first attempt found the guard's total moved and the one
        // repeat read idle. Otherwise the only correct answer is the unknown
        // of a member read that was not available on an attempt, which the
        // scan does not repeat.
        let made = attempts.load(Ordering::SeqCst);
        if repeated.standing() == MobStanding::Idle {
            assert_eq!(made, 2, "one repeat was enough: {repeated:?}");
        } else {
            assert!(
                unknown_for_an_unavailable_read(&repeated, &[]),
                "the repeat reads idle, or unknown for a member read that was not \
                 available: {repeated:?}"
            );
            eprintln!(
                "ROW 3 case one, first attempt only: CONSERVATIVE BRANCH, \"one repeat was \
                 enough\" was not shown on this run"
            );
            assert!(
                (1..=crate::runtime::actor::idle_scan::IDLE_SCAN_ATTEMPTS).contains(&made),
                "attempts {made}: {repeated:?}"
            );
        }
    }
}

/// ROW 3, CASE TWO: UNKNOWN AFTER ONE ATTEMPT WHEN A MEMBER'S READ IS
/// UNAVAILABLE. Between the passes of the first attempt the runtime's map
/// of sessions is taken for writing and held until the observation has
/// answered: the runtime's non-waiting read then answers unavailable for
/// every member, so the second pass validates no member's work. As the scan
/// is built that attempt is not repeated: the mob stands unknown after it,
/// with `member_work_unvalidated` for both members and `unstable` (each
/// member's second sample has no runtime reading), and never idle. Once the
/// hold has ended the next observation reads idle. The hold's start and end
/// are awaited, not timed: the hook reports that the scan is between its
/// passes and waits until the hold stands, and the hold ends when the call
/// that made it returns.
#[tokio::test]
async fn an_unavailable_member_read_stands_unknown_after_one_attempt() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("unavail").await;
    scene.observed_idle().await;
    let mob_id = scene.handle.mob_id().clone();
    let attempts = Arc::new(AtomicUsize::new(0));
    let (between_tx, between_rx) = tokio::sync::oneshot::channel::<()>();
    let (stands_tx, stands_rx) = tokio::sync::oneshot::channel::<()>();
    let between_tx = Arc::new(std::sync::Mutex::new(Some(between_tx)));
    let stands_rx = Arc::new(std::sync::Mutex::new(Some(stands_rx)));

    let unknown = {
        let hook_attempts = Arc::clone(&attempts);
        let _hook = test_seam::between_passes(&mob_id, move |_attempt| {
            hook_attempts.fetch_add(1, Ordering::SeqCst);
            // Only the first attempt finds both ends to take.
            let between = between_tx
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            let stands = stands_rx
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            Box::pin(async move {
                if let (Some(between), Some(stands)) = (between, stands) {
                    let _ = between.send(());
                    let _ = stands.await;
                }
            })
        });
        let machine = Arc::clone(&scene.service.runtime_adapter);
        let observation = scene.handle.observe_idle();
        tokio::pin!(observation);
        // The bound stands around the whole of it, the taking of the map
        // included: a step that waited for the map would fail here.
        tokio::time::timeout(STEP, async {
            tokio::select! {
                biased;
                reached = between_rx => {
                    reached.expect("the hook reports that the scan is between its passes");
                }
                early = &mut observation => {
                    panic!("the observation answered before its scan reached the hook: {early:?}")
                }
            }
            machine
                .test_with_session_map_write_held(async {
                    let _ = stands_tx.send(());
                    (&mut observation).await
                })
                .await
        })
        .await
        .expect("the observation answers under the hold: no step of the scan waits for the map")
        .expect("observe")
    };
    eprintln!(
        "ROW 3 case two, the session map write-held from between the passes: attempts {}, the answer: {unknown:?}",
        attempts.load(Ordering::SeqCst)
    );
    assert_eq!(
        attempts.load(Ordering::SeqCst),
        1,
        "one attempt: as the scan is built an unavailable member read is not repeated"
    );
    assert!(
        !matches!(unknown.standing(), MobStanding::Idle),
        "a mob whose member reads were unavailable never stands idle: {unknown:?}"
    );
    assert_eq!(
        unknown.unread.member_work_unvalidated, 2,
        "both members' reads were unavailable in the second pass: {unknown:?}"
    );
    assert!(
        unknown.unread.unstable,
        "each member's second sample has no runtime reading: {unknown:?}"
    );
    let mut rest = unknown.unread;
    rest.unstable = false;
    rest.member_work_unvalidated = 0;
    assert!(rest.is_none(), "no other cause stands: {unknown:?}");
    assert!(unknown.accounted.is_none(), "{unknown:?}");
    assert!(
        unknown.is_idle(),
        "the released read is unchanged: {unknown:?}"
    );

    // The hold ended when the call that made it returned.
    let after = idle_on_a_direct_ask(&scene.handle, "after the hold ended", &[]).await;
    eprintln!("ROW 3 case two, after the hold ended: {after:?}");
    assert_eq!(
        after.standing(),
        MobStanding::Idle,
        "the hold left nothing behind: {after:?}"
    );
}

/// ROW 3, THE REAL TURN: NEVER IDLE WHILE A MEMBER'S TURN RUNS BETWEEN THE
/// TWO SAMPLES. A hook between the scan's two passes runs one real turn of
/// a member to its end, on every attempt. Whatever the reads around that
/// turn answer, the mob does not stand idle. The row asserts that, and that
/// the hook's turn ran; the count of attempts and the causes are exact in
/// the two cases above, whose movers leave every member read as it is.
#[tokio::test]
async fn a_real_turn_between_the_scans_two_passes_never_stands_idle() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("turn").await;
    scene.observed_idle().await;
    let mob_id = scene.handle.mob_id().clone();
    let failed = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let attempts = Arc::new(AtomicUsize::new(0));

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
    eprintln!(
        "ROW 3 the real turn, a turn on every attempt: attempts {}, the answer: {moved:?}",
        attempts.load(Ordering::SeqCst)
    );
    assert!(
        attempts.load(Ordering::SeqCst) >= 1,
        "the hook ran: the scan reached the place between its passes"
    );
    assert!(
        failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "the hook's turn ran to its end: {failed:?}"
    );
    assert!(
        !matches!(moved.standing(), MobStanding::Idle),
        "a mob whose evidence moved under the scan never stands idle: {moved:?}"
    );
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
    let answered = idle_on_a_direct_ask(&scene.handle, "the exits read answers again", &[]).await;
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
    let cleared = idle_on_a_direct_ask(&scene.handle, "the unbound exit has cleared", &[]).await;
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
/// The released read does not hold the guard: with a guard open it says
/// idle. The idle close counts the open guards itself (its rows are in
/// `admission_close`) and reads nothing of a lost one, which never falls:
/// it closes a mob whose standing is unknown for lost work. (A mob with no
/// member: the subject is the actor's own accounting.)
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
        "the released read does not hold the guard: {open:?}"
    );
    assert!(open.busy.is_idle(), "{open:?}");

    guard.settle();
    let settled = idle_on_a_direct_ask(&handle, "the guard has settled", &[]).await;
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

    // The idle close reads the open guards, not the lost ones: it closes a
    // mob whose typed standing is unknown for lost work.
    assert_eq!(
        handle.close_if_idle().await.expect("close if idle"),
        crate::CloseIfIdleOutcome::Closed,
        "a lost guard does not keep an idle close from closing"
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
    let finished = idle_on_a_direct_ask(&handle, "the unbound exit has finished", &[]).await;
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
    let answered = idle_on_a_direct_ask(&handle, "the exits read answers again", &[]).await;
    assert_eq!(answered.standing(), MobStanding::Idle, "{answered:?}");
}

/// THE OPERATIONS ADAPTER'S BINDINGS ARE TAKEN BY A TRY. A holder of the
/// bindings' lock can read an operations registry under it, and the scan
/// does not wait for another caller's read, so it never waits for that
/// lock. With the lock held by another thread the observation answers at
/// once, and what it says of the members' operations is that they were not
/// validated: `member_work_unvalidated`, never idle. With the lock free
/// again the cause is gone.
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
            // An observation whose member read was not available on an
            // attempt, or whose every attempt found its passes differing,
            // does not stand idle though its scan hands out the adapter.
            // Wait for the settled state this step asserts: a scan that
            // handed out the adapter and stood idle. An adapter handed out
            // with an observation that did not stand idle is dropped, and
            // the next round asks again.
            if let Some(adapter) = test_seam::take_ops_adapter(&mob_id)
                && observed.standing() == MobStanding::Idle
            {
                break (adapter, observed);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a scan of the running mob hands out its adapter and stands idle");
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
    let after = idle_on_a_direct_ask(&scene.handle, "the bindings are free again", &[]).await;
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
    // The inbox's own evidence: its snapshot, taken between the passes
    // right after the item went in, through the object the scan reads.
    let inbox_between_passes = Arc::new(std::sync::Mutex::new(None::<String>));
    let hook_inbox = Arc::clone(&inbox_between_passes);
    let hook = test_seam::between_passes(&mob_id, move |attempt| {
        let read: Arc<dyn CoreCommsRuntime> = comms.clone();
        let hook_inbox = Arc::clone(&hook_inbox);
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
        Box::pin(async move {
            if attempt == 1 {
                let snapshot = read
                    .peer_ingress_queue_snapshot()
                    .await
                    .map(|inbox| (inbox.total_count, inbox.outstanding_claim.is_some()));
                *hook_inbox
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(format!("{snapshot:?}"));
            }
        })
    });
    let observed = scene.handle.observe_idle().await.expect("observe");
    drop(hook);
    eprintln!("ROW an item is in a member's inbox: {observed:?} (inject: {injected:?})");
    let inbox_read = inbox_between_passes
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    eprintln!("ROW the inbox's snapshot between the passes: {inbox_read:?}");
    assert_eq!(
        inbox_read.as_deref(),
        Some("Ok((1, false))"),
        "the inbox itself shows one item queued and no claim when pass two reads it"
    );
    assert_eq!(
        observed.accounted.member_work, 1,
        "the member's inbox item is accounted for as its work, and only that member: \
         {observed:?}"
    );
    // The item went in between the passes, so the member's inbox counters
    // moved: the attempt is unstable too, and nothing else is unread.
    let mut beside_unstable = observed.unread;
    beside_unstable.unstable = false;
    assert!(beside_unstable.is_none(), "{observed:?}");
    assert!(
        observed.busy.is_idle(),
        "the released counts do not know the item: {observed:?}"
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
    let restored =
        idle_on_a_direct_ask(&scene.handle, "the drain serves the runtime again", &[]).await;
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
            // An attempt whose read of a member was not available, or whose
            // two passes differ, names a second cause beside this one for
            // that observation. Wait for the settled state this row
            // asserts: the seated member is the only unknown, and the
            // released read answers idle.
            observed.unread.owned_mob_members_unread == 1
                && observed.accounted.is_none()
                && causes_of(observed) == [MobUnknownCause::OwnedMobMembersUnread]
                && observed.is_idle()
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

/// THE MOB'S OWN ADMISSION, THE MEMBERS ITS MEMBERS SEAT LEFT OUT. The
/// observation has a second word for a caller that may not be told of the
/// mobs below this one (`without_seated_members(0).standing()`). A member of
/// another mob is being seated under a member's session, is seated, and is
/// being retired: the mob's standing answers busy, then unknown with
/// `owned_mob_members_unread`, then busy again; the second word answers
/// idle through all three, as it does with no such member at all. Work
/// of the session's own (an operation of another kind) is busy in both
/// words, also while a member is being seated beside it.
#[tokio::test]
async fn the_second_word_leaves_out_the_members_a_session_seats_in_every_phase() {
    use meerkat_core::ops::OperationId;
    use meerkat_core::ops_lifecycle::{
        OperationKind, OperationSource, OperationSpec, OpsLifecycleRegistry,
    };

    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("seats").await;
    let at_rest = scene.observed_idle().await;
    assert_eq!(
        at_rest.without_seated_members(0).standing(),
        MobStanding::Idle,
        "{at_rest:?}"
    );
    let registry = scene
        .service
        .runtime_adapter
        .ops_lifecycle_registry(&scene.first_session)
        .await
        .expect("the first member's operations registry");
    let member_spec = |operation_id: &OperationId| {
        let other_mobs_member = SessionId::new();
        OperationSpec {
            id: operation_id.clone(),
            kind: OperationKind::MobMemberChild,
            owner_session_id: scene.first_session.clone(),
            display_name: "a member of another mob".to_string(),
            source_label: "idle-scan-row".to_string(),
            operation_source: Some(OperationSource::session_child(other_mobs_member.clone())),
            child_session_id: Some(other_mobs_member),
            expect_peer_channel: false,
        }
    };
    let words = |observed: &MobIdleObservation| {
        format!(
            "standing {} without seated members {}",
            observed.standing().as_str(),
            observed.without_seated_members(0).standing().as_str()
        )
    };

    // Being seated.
    let member = OperationId::new();
    registry
        .register_operation(member_spec(&member))
        .expect("register the other mob's member");
    let seating = scene
        .observed_when("busy by a member being seated", |observed| {
            // An observation whose two passes differ, or one that saw work
            // of the session's own in a pass, also counts one member with
            // work. Wait for the settled state this step asserts: the only
            // work is the member being seated, and the second word stands
            // idle.
            observed.accounted.member_work == 1
                && observed.accounted.member_work_seating_only == 1
                && observed.without_seated_members(0).standing() == MobStanding::Idle
        })
        .await;
    eprintln!("ROW a member being seated: {}", words(&seating));
    assert_eq!(seating.standing(), MobStanding::Busy, "{seating:?}");
    assert_eq!(seating.accounted.member_work_seating_only, 1, "{seating:?}");
    assert_eq!(
        seating.without_seated_members(0).standing(),
        MobStanding::Idle,
        "{seating:?}"
    );

    // Seated.
    registry
        .provisioning_succeeded(&member)
        .expect("the other mob's member is seated");
    let seated = scene
        .observed_when("unknown by a seated member", |observed| {
            // An attempt whose read of a member was not available, or whose
            // two passes differ, names a second cause beside this one for
            // that observation. Wait for the settled state this step
            // asserts: the seated member is the only unknown, and the
            // second word stands idle.
            observed.unread.owned_mob_members_unread == 1
                && observed.accounted.is_none()
                && causes_of(observed) == [MobUnknownCause::OwnedMobMembersUnread]
                && observed.without_seated_members(0).standing() == MobStanding::Idle
        })
        .await;
    eprintln!("ROW the member seated: {}", words(&seated));
    assert_eq!(
        causes_of(&seated),
        [MobUnknownCause::OwnedMobMembersUnread],
        "{seated:?}"
    );
    assert_eq!(
        seated.without_seated_members(0).standing(),
        MobStanding::Idle,
        "{seated:?}"
    );

    // An operation of the session's own beside a second member being
    // seated: busy in both words.
    let own_operation = OperationId::new();
    registry
        .register_operation(OperationSpec {
            id: own_operation.clone(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: scene.first_session.clone(),
            display_name: "the session's own operation".to_string(),
            source_label: "idle-scan-row".to_string(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        })
        .expect("register the session's own operation");
    let second_member = OperationId::new();
    registry
        .register_operation(member_spec(&second_member))
        .expect("register a second member");
    let own_work = scene
        .observed_when("busy by the session's own operation", |observed| {
            observed.accounted.member_work == 1
        })
        .await;
    eprintln!(
        "ROW its own operation beside a member being seated: {}",
        words(&own_work)
    );
    assert_eq!(
        own_work.accounted.member_work_seating_only, 0,
        "{own_work:?}"
    );
    assert_eq!(own_work.standing(), MobStanding::Busy, "{own_work:?}");
    assert_eq!(
        own_work.without_seated_members(0).standing(),
        MobStanding::Busy,
        "{own_work:?}"
    );
    registry
        .provisioning_succeeded(&own_operation)
        .expect("the session's own operation runs");
    registry
        .fail_operation(&own_operation, "the row ends it".to_string())
        .expect("the session's own operation ends");
    registry
        .provisioning_succeeded(&second_member)
        .expect("the second member is seated");

    // Being retired.
    registry
        .request_retire(&member)
        .expect("the other mob's member retires");
    let retiring = scene
        .observed_when("busy by a member being retired", |observed| {
            // The end of the session's own operation above wakes the
            // session, and while that short run lasts the session has work
            // of its own; an observation whose two passes straddle the
            // run's start or end is unstable. Wait for the settled state
            // this step asserts: the only work is the retiring member, and
            // the second word stands idle.
            observed.accounted.member_work == 1
                && observed.accounted.member_work_seating_only == 1
                && observed.without_seated_members(0).standing() == MobStanding::Idle
        })
        .await;
    eprintln!("ROW a member being retired: {}", words(&retiring));
    assert_eq!(retiring.standing(), MobStanding::Busy, "{retiring:?}");
    assert_eq!(
        retiring.accounted.member_work_seating_only, 1,
        "{retiring:?}"
    );
    assert_eq!(
        retiring.without_seated_members(0).standing(),
        MobStanding::Idle,
        "{retiring:?}"
    );
    registry
        .mark_retired(&member)
        .expect("the other mob's member has retired");
    registry
        .request_retire(&second_member)
        .expect("the second member retires");
    registry
        .mark_retired(&second_member)
        .expect("the second member has retired");
    let ended = scene.observed_idle().await;
    assert_eq!(
        ended.without_seated_members(0).standing(),
        MobStanding::Idle,
        "{ended:?}"
    );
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

    // The observation the row judges names the missing operation alone. One
    // taken while the retirement above is still settling can name it beside
    // `unstable` and `member_work_unvalidated`: the retirement is a terminal
    // transition in the registry a member's quiescence read waits on, and it
    // moves that member's generation between the scan's two passes. That is
    // a correct answer, never idle, and no repeat of the scan cures it (a
    // missing operation is no passing obstacle), so the row asks again.
    let observed = scene
        .observed_when(
            "unknown by the missing member operation alone",
            |observed| {
                observed.unread.member_operation_missing == 1
                    && observed.accounted.is_none()
                    && causes_of(observed) == [MobUnknownCause::MemberOperationMissing]
            },
        )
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

/// A mob on the runtime fixture with one autonomous member, spawned with no
/// initial message. `keep_alive_turns_end` sets the fixture's switch: by
/// default the fixture holds every runtime turn of a session that has a
/// keep-alive notifier until that notifier is woken; with the switch such a
/// turn ends like any other, as the product's session service ends it.
async fn mob_with_one_autonomous_member(
    name: &str,
    keep_alive_turns_end: bool,
) -> (
    MobHandle,
    Arc<RuntimeBackedRealCommsSessionService>,
    SessionId,
) {
    // Each mob of the row has its own id: the two share one process.
    let mut definition = sample_definition();
    definition.id = MobId::from(format!("{}-{name}", definition.id));
    let (handle, service) = create_test_mob_with_runtime_backed_real_comms(definition).await;
    service.set_keep_alive_turns_complete_immediately(keep_alive_turns_end);
    let session_id = handle
        .spawn_with_options(
            ProfileName::from("lead"),
            AgentIdentity::from(name),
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
    (handle, service, session_id)
}

/// AN AUTONOMOUS MEMBER. First the fixture's default: its kickoff's run is
/// held, so the kickoff is still running and the mob does NOT stand idle
/// (busy by the released count of roster transitions; the scan does not
/// run). Then, on a second mob with the fixture's switch set so that a
/// keep-alive turn ends like any other: the kickoff completes, the member's
/// read is registered and quiet, and the mob stands idle with nothing
/// accounted and nothing unread, twice.
#[tokio::test]
async fn a_mob_whose_autonomous_member_is_at_rest_stands_idle() {
    let _serial = lock_real_comms_tests();

    let (running, running_service, running_session) =
        mob_with_one_autonomous_member("scan-autonomous-running", false).await;
    let running_comms: Arc<dyn CoreCommsRuntime> = running_service
        .real_comms(&running_session)
        .await
        .expect("the member's comms runtime");
    let held = running.observe_idle().await.expect("observe");
    eprintln!(
        "ROW an autonomous member's kickoff still runs, quiescence read: {:?}",
        running_service
            .runtime_adapter
            .session_quiescence(&running_session, &running_comms)
    );
    eprintln!("ROW an autonomous member's kickoff still runs, observation: {held:?}");
    assert_eq!(held.standing(), MobStanding::Busy, "{held:?}");
    assert!(
        held.busy.roster_transitions >= 1,
        "busy by the released count of roster transitions: {held:?}"
    );
    assert!(!held.is_idle(), "{held:?}");

    let (handle, service, session_id) =
        mob_with_one_autonomous_member("scan-autonomous", true).await;
    let kickoff = handle
        .wait_for_kickoff_complete(Some(STEP))
        .await
        .map(|members| members.len());
    eprintln!("ROW an autonomous member at rest, kickoff wait: {kickoff:?}");
    assert_eq!(
        kickoff.as_ref().ok(),
        Some(&1),
        "the member's kickoff completes: {kickoff:?}"
    );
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
    // A runtime read that does not wait answers "unavailable" at once where
    // a lock it needs is write-held: a correct answer, and never "quiet".
    // The row asks again within the step bound and judges the first answer
    // that is not one of those.
    let answered = tokio::time::timeout(STEP, async {
        loop {
            let read = service
                .runtime_adapter
                .session_quiescence(&session_id, &comms);
            if !matches!(
                &read,
                meerkat_runtime::SessionQuiescenceRead::Unavailable(
                    meerkat_runtime::SessionQuiescenceUnavailable::SessionMapBusy
                        | meerkat_runtime::SessionQuiescenceUnavailable::OperationsRegistryBusy
                )
            ) {
                break read;
            }
            eprintln!("ROW an autonomous member at rest, a writer held the read: {read:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let Ok(read) = answered else {
        panic!(
            "the member's read stayed held by a writer: {:?}",
            service
                .runtime_adapter
                .session_quiescence(&session_id, &comms)
        );
    };
    eprintln!("ROW an autonomous member at rest, quiescence read: {read:?}");
    eprintln!("ROW an autonomous member at rest, observation: {last:?}");
    assert!(
        matches!(
            &read,
            meerkat_runtime::SessionQuiescenceRead::Registered(quiescence) if quiescence.is_quiet()
        ),
        "the member's read is registered and quiet: {read:?}"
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
    let again =
        idle_on_a_direct_ask(&handle, "the autonomous member at rest, asked again", &[]).await;
    eprintln!("ROW an autonomous member at rest, asked again: {again:?}");
    assert_eq!(again.standing(), MobStanding::Idle, "{again:?}");
    assert!(
        again.accounted.is_none() && again.unread.is_none(),
        "{again:?}"
    );
}

/// A HAND-OVER THE MEMBER ACCEPTS. A peer message is addressed to the
/// recipient's comms runtime object, which is marked where the mob resolves
/// the recipient's endpoint. The member accepts the message and runs its
/// turn; the scan then reads the marked object's inbox empty, the mark
/// clears, and the mob stands idle again, twice.
#[tokio::test]
async fn a_hand_over_the_member_accepts_clears_its_mark() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("accepted").await;
    scene.observed_idle().await;
    let marks = Arc::clone(&scene.handle.idle_marks);
    let marked = |session_id: &SessionId| {
        marks
            .inbox_handovers()
            .iter()
            .filter(|mark| &mark.session_id == session_id)
            .count()
    };
    assert_eq!(
        marked(&scene.first_session),
        0,
        "the marks of the wiring ended at an idle observation"
    );

    let applied = scene.first_member_prompts().await;
    scene
        .peer_message_to_first("a peer message the member accepts")
        .await;
    assert_eq!(
        marked(&scene.first_session),
        1,
        "the recipient's object is marked at the hand-over"
    );
    scene.first_member_applied(applied + 1).await;

    let cleared = scene.observed_idle().await;
    eprintln!("ROW a hand-over the member accepted, CLEARED: {cleared:?}");
    assert!(
        cleared.accounted.is_none() && cleared.unread.is_none(),
        "{cleared:?}"
    );
    assert_eq!(marked(&scene.first_session), 0, "the mark has ended");
    let again =
        idle_on_a_direct_ask(&scene.handle, "the accepted hand-over, asked again", &[]).await;
    eprintln!("ROW a hand-over the member accepted, asked again: {again:?}");
    assert_eq!(again.standing(), MobStanding::Idle, "{again:?}");
}

/// AN ITEM IN A MARKED OBJECT THAT IS NOT THE MEMBER'S CURRENT ONE, AND A
/// MARKED OBJECT THAT IS GONE. The scan reads a marked object itself. The
/// second member is marked with an object that is not the one the
/// provisioner hands out for it (the first member's own runtime, a real
/// object of the fixture): an item in that object's inbox is the second
/// member's work too, busy by two members' work where the passes alone
/// count one; once the item is taken the mark clears. Then the first member
/// is marked with an object that goes away: its inbox can no longer be
/// read, unknown with `peer_delivery_unconfirmed` alone, and it stays so
/// while the member's incarnation lives. When the member has left the
/// roster the mark is cleared and the mob stands idle again.
#[tokio::test]
async fn an_item_in_a_marked_object_is_busy_and_a_gone_object_is_unknown() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("marked").await;
    scene.observed_idle().await;
    let marks = Arc::clone(&scene.handle.idle_marks);

    let mob_id = scene.handle.mob_id().clone();

    // An earlier hand-over to the SECOND member went to this object: not
    // the one the provisioner hands out for the second member.
    let first_comms = scene
        .service
        .real_comms(&scene.first_session)
        .await
        .expect("the first member's comms runtime");
    let other_object: Arc<dyn CoreCommsRuntime> = first_comms.clone();
    marks.note_inbox_handover(
        &scene.second_session,
        &other_object,
        None,
        HandoverSite::Row,
    );
    // An item is put into that object's inbox between the passes, so that
    // it still sits there when step 6 reads the marked object.
    let hook = test_seam::between_passes(&mob_id, move |attempt| {
        if attempt == 1 {
            let injector = first_comms.event_injector();
            let _ = meerkat_core::EventInjector::inject(
                injector.as_ref(),
                ContentInput::Text("an item in the marked object's inbox".to_string()),
                meerkat_core::config::PlainEventSource::Rpc,
                HandlingMode::Queue,
                None,
            );
        }
        Box::pin(async {})
    });
    let busy = scene.handle.observe_idle().await.expect("observe");
    drop(hook);
    drop(other_object);
    eprintln!("ROW an item sits in a marked object, BUSY: {busy:?}");
    assert_eq!(busy.standing(), MobStanding::Busy, "{busy:?}");
    assert_eq!(
        busy.accounted.member_work, 2,
        "the first member by its own inbox, the second by its marked object: {busy:?}"
    );
    // The item moved the first member's inbox counters between the passes:
    // the attempt is unstable too, which changes nothing of a busy answer.
    assert_eq!(busy.unread.peer_delivery_unconfirmed, 0, "{busy:?}");
    // The item is taken and its turn ends: the marked object reads empty,
    // the mark clears and the mob stands idle.
    let taken = scene.observed_idle().await;
    eprintln!("ROW the marked object's item was taken, CLEARED: {taken:?}");
    assert!(
        marks
            .inbox_handovers()
            .iter()
            .all(|mark| mark.session_id != scene.second_session),
        "the second member's mark has ended"
    );

    // An earlier hand-over to the FIRST member went to an object that goes
    // away before any observation reads it.
    let gone: Arc<dyn CoreCommsRuntime> = Arc::new(
        meerkat_comms::CommsRuntime::inproc_only("scan-marked-object-gone")
            .expect("create a comms runtime"),
    );
    marks.note_inbox_handover(&scene.first_session, &gone, None, HandoverSite::Row);
    drop(gone);
    // The turn that took the item has ended, and its runtime may still count
    // a step of its own after that. An observation such a step falls into
    // names `unstable` beside the cause, a correct answer, and the row asks
    // again within the step bound until the cause stands alone.
    let unknown = unknown_on_a_direct_ask(
        &scene.handle,
        "a marked object is gone",
        MobUnknownCause::PeerDeliveryUnconfirmed,
    )
    .await;
    eprintln!("ROW a marked object is gone, UNKNOWN: {unknown:?}");
    assert_eq!(
        causes_of(&unknown),
        [MobUnknownCause::PeerDeliveryUnconfirmed],
        "{unknown:?}"
    );
    assert_eq!(unknown.unread.peer_delivery_unconfirmed, 1, "{unknown:?}");
    assert!(unknown.accounted.is_none(), "{unknown:?}");
    let still = unknown_on_a_direct_ask(
        &scene.handle,
        "the gone object, asked again",
        MobUnknownCause::PeerDeliveryUnconfirmed,
    )
    .await;
    assert_eq!(
        causes_of(&still),
        [MobUnknownCause::PeerDeliveryUnconfirmed],
        "it stands while the member's incarnation lives: {still:?}"
    );

    // The member's incarnation ends: it leaves the roster.
    scene
        .handle
        .retire(scene.first.clone())
        .await
        .expect("retire the first member");
    let ended = scene.observed_idle().await;
    eprintln!("ROW the marked member left the roster, CLEARED: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
    assert!(
        marks
            .inbox_handovers()
            .iter()
            .all(|mark| mark.session_id != scene.first_session),
        "the mark of a member that left the roster is cleared"
    );
}

/// THE MARKS OF A MOB'S LAST MEMBER END WITH ITS RETIREMENT. The scan ends a
/// mark of a session that is off the roster only by asking the runtime
/// through a comms object: the marked one, or a member's hosted here. A mob
/// whose last member was retired hosts no member, and that member's own
/// object is gone with its session: nothing is left to ask through. (A
/// delegation's mob after its one helper was retired is such a mob.)
///
/// What ends those marks is the mob's own fact: the terminal of the
/// retirement, which archived the session. The second member is retired
/// first. The first, now the last, is marked twice (a hand-over to an
/// object that is gone, and an aborted task): unknown while it is seated.
/// Once it is retired the mob reads idle and holds no mark of its session.
///
/// THE LIMIT, in the same row: a mark of a session this mob's retirement
/// did not archive, whose object is gone, still stands in the mob that
/// hosts no member: unknown with `peer_delivery_unconfirmed`, never idle.
#[tokio::test]
async fn the_marks_of_a_mobs_last_member_end_when_its_retirement_archived_its_session() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("last-member").await;
    scene.observed_idle().await;
    let marks = Arc::clone(&scene.handle.idle_marks);

    retire_to_terminal(&scene.handle, &scene.second)
        .await
        .expect("retire the second member");
    scene.observed_idle().await;

    let gone: Arc<dyn CoreCommsRuntime> = Arc::new(
        meerkat_comms::CommsRuntime::inproc_only("scan-last-member-object-gone")
            .expect("create a comms runtime"),
    );
    marks.note_inbox_handover(&scene.first_session, &gone, None, HandoverSite::Row);
    drop(gone);
    marks.note_aborted_task(&scene.first, &scene.first_session);
    let seated = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW the last member is marked and seated, UNKNOWN: {seated:?}");
    assert!(
        causes_of(&seated).contains(&MobUnknownCause::PeerDeliveryUnconfirmed),
        "{seated:?}"
    );

    // The last member is retired: its session is archived, and the mob
    // hosts no member through which the runtime could be asked.
    retire_to_terminal(&scene.handle, &scene.first)
        .await
        .expect("retire the last member");
    let mut ended = scene.handle.observe_idle().await.expect("observe");
    eprintln!(
        "ROW the last member retired, the first observation: {:?}",
        ended.standing()
    );
    // The retirement's terminal ends the marks; the scan reads that on a
    // later observation. The wait has the file's step bound, as its other
    // waits do.
    let deadline = tokio::time::Instant::now() + STEP;
    while ended.standing() != MobStanding::Idle && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
        ended = scene.handle.observe_idle().await.expect("observe");
    }
    eprintln!(
        "ROW the last member retired, the last observation: {:?}",
        ended.standing()
    );
    assert_eq!(
        ended.standing(),
        MobStanding::Idle,
        "the retired member's marks ended with its retirement: {ended:?}"
    );
    assert!(
        marks
            .inbox_handovers()
            .iter()
            .all(|mark| mark.session_id != scene.first_session),
        "no hand-over mark of the retired member's session is left"
    );
    assert!(
        !marks
            .snapshot()
            .aborted_task_sessions
            .contains(&scene.first_session),
        "no aborted-task mark of the retired member's session is left"
    );

    // The limit: a session this mob's retirement did not archive.
    let stranger = SessionId::new();
    let gone: Arc<dyn CoreCommsRuntime> = Arc::new(
        meerkat_comms::CommsRuntime::inproc_only("scan-stranger-object-gone")
            .expect("create a comms runtime"),
    );
    marks.note_inbox_handover(&stranger, &gone, None, HandoverSite::Row);
    drop(gone);
    let unknown = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW a mark of a session the mob did not archive, UNKNOWN: {unknown:?}");
    assert_eq!(
        causes_of(&unknown),
        [MobUnknownCause::PeerDeliveryUnconfirmed],
        "nothing to ask through, and no retirement of this mob archived it: {unknown:?}"
    );
}

/// A HAND-OVER RAISED BESIDE THE SCAN'S READ OF ITS MARKS. Work that is not
/// the actor's own step (a delegation that seats and wires a helper, for
/// one) takes a work guard, marks the object it is about to hand an item
/// to, and then sends. Here that happens after the scan's last reading of
/// the guards and before it reads the marks: the row takes a guard, marks
/// an object that is not the second member's current one, and the scan
/// reads that object empty, the item not yet sent. The guard is the mob's
/// work, so that observation stands busy, and the mark stands: its item is
/// still to come. The item is then put into the object and the guard
/// settled: the next observation reads the marked object and stands busy
/// by the second member's work. An empty read beside a guard must end no
/// mark, or the item would sit in an object that no mark names and no
/// member read reads.
#[tokio::test]
async fn a_hand_over_raised_beside_the_scans_read_of_its_marks_keeps_its_mark() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("beside").await;
    scene.observed_idle().await;
    let marks = Arc::clone(&scene.handle.idle_marks);
    let mob_id = scene.handle.mob_id().clone();

    // An object that is not the one the provisioner hands out for the
    // second member, and that no session drains.
    let raw = Arc::new(
        meerkat_comms::CommsRuntime::inproc_only("scan-raised-beside-the-read")
            .expect("create a comms runtime"),
    );
    // An inbox admits an item only with the generated peer-ingress
    // authority of a runtime session: the object gets a real one, as a
    // session's own comms runtime has, and nothing drains it.
    let (_peer_comms, finalizer) = meerkat_runtime::test_peer_comms_handle_and_runtime_finalizer();
    finalizer
        .install_on(raw.as_ref())
        .expect("the object takes the generated peer-ingress authority");
    let object: Arc<dyn CoreCommsRuntime> = raw.clone();
    let held: Arc<std::sync::Mutex<Option<crate::runtime::work_guard::WorkGuard>>> =
        Arc::new(std::sync::Mutex::new(None));
    let hook = {
        let guards = scene.handle.work_guards.clone();
        let marks = Arc::clone(&marks);
        let object = Arc::clone(&object);
        let session = scene.second_session.clone();
        let held = Arc::clone(&held);
        test_seam::before_marks(&mob_id, move |attempt| {
            if attempt == 1 {
                // The guard first, then the mark, as every such site does;
                // the item is sent only after the observation has answered.
                *held
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) =
                    Some(guards.take("row_hand_over"));
                marks.note_inbox_handover(&session, &object, None, HandoverSite::Row);
            }
            Box::pin(async {})
        })
    };
    let beside = scene.handle.observe_idle().await.expect("observe");
    drop(hook);
    eprintln!("ROW a guard and a mark taken beside the read of the marks: {beside:?}");
    assert_eq!(
        beside.standing(),
        MobStanding::Busy,
        "a guard taken beside the read is the mob's work: {beside:?}"
    );
    assert!(
        marks
            .inbox_handovers()
            .iter()
            .any(|mark| mark.session_id == scene.second_session),
        "the mark stands: the empty read came before its item"
    );

    // The item is sent, and the work ends.
    let injector = raw.event_injector();
    let injected = meerkat_core::EventInjector::inject(
        injector.as_ref(),
        ContentInput::Text("the item the mark was raised for".to_string()),
        meerkat_core::config::PlainEventSource::Rpc,
        HandlingMode::Queue,
        None,
    );
    let inbox = object
        .peer_ingress_queue_snapshot()
        .await
        .map(|inbox| (inbox.total_count, inbox.outstanding_claim.is_some()));
    eprintln!("ROW the item is sent: {injected:?}; the marked object's inbox: {inbox:?}");
    assert!(injected.is_ok(), "the item was admitted: {injected:?}");
    assert_eq!(
        inbox.ok(),
        Some((1, false)),
        "the item sits in the marked object's inbox"
    );
    let guard = held
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .expect("the hook took the guard");
    guard.settle();

    let after = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW the item sits in the marked object: {after:?}");
    assert_eq!(
        after.standing(),
        MobStanding::Busy,
        "the item in the marked object is the second member's work: {after:?}"
    );
    assert_eq!(after.accounted.member_work, 1, "{after:?}");
}

/// A GUARD TAKEN AND ENDED BESIDE EVERY ATTEMPT'S READ OF THE MARKS. Work
/// that takes a guard and ends it between an attempt's second reading and
/// its read of the marks moves the guard's total with nothing open at
/// either end. Such an attempt is unstable and is repeated; here every
/// attempt meets one, so the attempts run out. The observation answers
/// unknown with `unstable` alone, never idle, and the mark raised beside
/// the first read, whose object reads empty, has ended in no attempt. With
/// no such work beside it, the next observation ends the mark and stands
/// idle.
#[tokio::test]
async fn a_guard_beside_every_attempts_read_of_the_marks_answers_unstable_never_idle() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("beside-all").await;
    scene.observed_idle().await;
    let marks = Arc::clone(&scene.handle.idle_marks);
    let mob_id = scene.handle.mob_id().clone();
    let object: Arc<dyn CoreCommsRuntime> = Arc::new(
        meerkat_comms::CommsRuntime::inproc_only("scan-guard-beside-every-attempt")
            .expect("create a comms runtime"),
    );
    let attempts = Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
    let hook = {
        let guards = scene.handle.work_guards.clone();
        let marks = Arc::clone(&marks);
        let object = Arc::clone(&object);
        let session = scene.second_session.clone();
        let attempts = Arc::clone(&attempts);
        test_seam::before_marks(&mob_id, move |attempt| {
            attempts
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(attempt);
            // A guard, the mark under it (once), and the guard's end: all
            // before this attempt reads its marks.
            let guard = guards.take("row_hand_over");
            if attempt == 1 {
                marks.note_inbox_handover(&session, &object, None, HandoverSite::Row);
            }
            guard.settle();
            Box::pin(async {})
        })
    };
    let beside = scene.handle.observe_idle().await.expect("observe");
    drop(hook);
    let attempts = attempts
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    eprintln!(
        "ROW a guard taken and ended beside every attempt's read of the marks: attempts \
         {attempts:?}; the answer: {beside:?}"
    );
    assert!(
        matches!(beside.standing(), MobStanding::Unknown(_)),
        "never idle, and nothing was open to count as busy: {beside:?}"
    );
    if attempts == [1, 2, 3] {
        assert_eq!(
            causes_of(&beside),
            [MobUnknownCause::Unstable],
            "the attempts ran out on the moved total alone: {beside:?}"
        );
    } else {
        // A member read that was not available ends the attempts early:
        // the scan does not repeat such an attempt. A correct unknown too.
        assert!(
            unknown_for_an_unavailable_read(&beside, &[]),
            "{attempts:?} {beside:?}"
        );
    }
    assert!(
        marks
            .inbox_handovers()
            .iter()
            .any(|mark| mark.session_id == scene.second_session),
        "no attempt ended the mark raised beside its read"
    );

    let after = idle_on_a_direct_ask(
        &scene.handle,
        "the mark's object reads empty beside no guard",
        &[],
    )
    .await;
    eprintln!("ROW with no guard beside the read the mark ends: {after:?}");
    assert!(
        marks
            .inbox_handovers()
            .iter()
            .all(|mark| mark.session_id != scene.second_session),
        "the mark has ended"
    );
}

/// A CANCELLED FLOW RUN NAMES THE MEMBERS IT DROVE. Two members; a flow run
/// dispatches a turn to one of them (the other's role is not the step's)
/// and the turn is held, so the run's cancel passes its grace and the actor
/// aborts the run's task. What that task started is unaccounted for the
/// member it dispatched to, and for no other: unknown with
/// `aborted_task_left_work` alone, counted once. When that member has
/// retired the mob stands idle with the other member still seated.
#[tokio::test]
async fn a_cancelled_flow_run_marks_the_member_it_dispatched_to_and_no_other() {
    let _serial = lock_real_comms_tests();
    let definition =
        with_cancel_grace_timeout(sample_definition_with_single_step_flow(60_000, 8), 25);
    let (handle, service) = create_test_mob_with_runtime_backed_real_comms(definition).await;
    let driven = AgentIdentity::from("scan-flow-driven");
    let other = AgentIdentity::from("scan-flow-other");
    for (profile, identity) in [("worker", &driven), ("lead", &other)] {
        handle
            .spawn_with_options(
                ProfileName::from(profile),
                identity.clone(),
                None,
                Some(crate::MobRuntimeMode::TurnDriven),
                None,
            )
            .await
            .expect("spawn a turn-driven member");
    }
    handle
        .wait_for_ready(Some(STEP))
        .await
        .expect("the members settle ready");
    let quiet = observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    assert!(quiet.unread.is_none(), "{quiet:?}");

    // The run's one turn, on the driven member, is held.
    service.set_block_runtime_turns(true);
    let started = service.runtime_turn_started.notified();
    tokio::pin!(started);
    started.as_mut().enable();
    let run_id = handle
        .run_flow(FlowId::from("demo"), serde_json::json!({}))
        .await
        .expect("run the flow");
    tokio::time::timeout(STEP, started)
        .await
        .expect("the run's turn starts on the driven member and is held");

    // The cancel passes its grace: the actor aborts the run's task.
    handle
        .cancel_flow(run_id.clone())
        .await
        .expect("cancel the flow");
    let terminal = wait_for_run_terminal(&handle, &run_id, STEP).await;
    assert_eq!(terminal.status, MobRunStatus::Canceled);
    service.set_block_runtime_turns(false);
    service.release_runtime_turns();

    let marked = observed_on(&handle, "unknown by the aborted run alone", |observed| {
        // The held turn is released just above. An attempt whose read of a
        // member was not available, or whose two passes differ, names a
        // second cause beside this one for that observation. Wait for the
        // settled state this step asserts: the aborted run's mark is the
        // only unknown. How many members it marks stays an assertion.
        observed.unread.aborted_task_left_work > 0
            && observed.accounted.is_none()
            && causes_of(observed) == [MobUnknownCause::AbortedTaskLeftWork]
    })
    .await;
    eprintln!("ROW a flow run's task was aborted past its grace: {marked:?}");
    assert_eq!(
        causes_of(&marked),
        [MobUnknownCause::AbortedTaskLeftWork],
        "{marked:?}"
    );
    assert_eq!(
        marked.unread.aborted_task_left_work, 1,
        "the member the run dispatched to, and no other: {marked:?}"
    );

    handle
        .retire(driven.clone())
        .await
        .expect("retire the member the run dispatched to");
    let ended = observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    eprintln!("ROW the member the run dispatched to has retired: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
    assert!(
        handle
            .get_member(&other)
            .await
            .expect("read the other member")
            .is_some(),
        "the other member is still seated"
    );
}

/// THE SCAN ITSELF READS A MEMBER'S UNFINISHED RUN. The released counts read
/// the members' accepted work before the scan runs, so a run the scan alone
/// can read is one that starts after them: between the scan's two passes an
/// input is accepted straight at the runtime for a member's session, behind
/// the mob, and the fixture holds its turn. The released counts of that
/// observation are idle and the released read is true; the scan's second
/// pass reads the run and the mob stands busy by `member_work`. Once the
/// turn has ended the mob stands idle.
#[tokio::test]
async fn a_run_that_starts_between_the_passes_is_busy_by_the_scans_own_read() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("behind").await;
    scene.observed_idle().await;
    let applied = scene.first_member_prompts().await;
    let mob_id = scene.handle.mob_id().clone();
    let failed = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let completion = Arc::new(std::sync::Mutex::new(None));

    let hook = {
        let service = Arc::clone(&scene.service);
        let session_id = scene.first_session.clone();
        let failed = Arc::clone(&failed);
        let completion = Arc::clone(&completion);
        test_seam::between_passes(&mob_id, move |attempt| {
            let service = Arc::clone(&service);
            let session_id = session_id.clone();
            let failed = Arc::clone(&failed);
            let completion = Arc::clone(&completion);
            Box::pin(async move {
                if attempt != 1 {
                    return;
                }
                let fail = |what: String| {
                    failed
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(what);
                };
                service.set_block_runtime_turns(true);
                let started = service.runtime_turn_started.notified();
                tokio::pin!(started);
                started.as_mut().enable();
                let input = meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
                    "a turn accepted at the runtime between the scan's two passes",
                    None,
                ));
                match service
                    .runtime_adapter
                    .accept_input_with_completion(&session_id, input)
                    .await
                {
                    Ok((_, Some(handle))) => {
                        *completion
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
                    }
                    Ok((outcome, None)) => {
                        fail(format!("the input registered no completion: {outcome:?}"));
                        return;
                    }
                    Err(error) => {
                        fail(format!("the runtime refused the input: {error}"));
                        return;
                    }
                }
                if tokio::time::timeout(STEP, started).await.is_err() {
                    fail("the turn between the passes did not start".to_string());
                }
            })
        })
    };
    let held = scene.handle.observe_idle().await.expect("observe");
    drop(hook);
    eprintln!("ROW a run started between the passes, HELD: {held:?}");
    assert!(
        failed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty(),
        "the hook's turn started and is held: {failed:?}"
    );
    assert!(
        held.busy.is_idle() && held.is_idle(),
        "the released counts were read before the run began: {held:?}"
    );
    assert_eq!(held.standing(), MobStanding::Busy, "{held:?}");
    assert_eq!(
        held.accounted.member_work, 1,
        "the scan's own read of the member counts its run: {held:?}"
    );

    scene.service.set_block_runtime_turns(false);
    scene.service.release_runtime_turns();
    let completion = completion
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .expect("the hook kept the turn's completion");
    let outcome = tokio::time::timeout(STEP, completion.wait())
        .await
        .expect("the released turn ends");
    assert!(
        outcome.is_ok(),
        "the turn's completion resolves: {:?}",
        outcome.as_ref().err()
    );
    scene.first_member_applied(applied + 1).await;
    let ended = scene.observed_idle().await;
    eprintln!("ROW the run that started between the passes has ended: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
}

/// AN ITEM THAT REACHES A MEMBER'S INBOX BETWEEN THE TWO PASSES. Between the
/// scan's two passes an item is put into a member's own inbox, the door a
/// peer message's delivery ends in (the hook cannot send through the mob:
/// its actor is inside the scan), with the fixture holding runtime turns so
/// that the item stays work whichever step has it. No mark is involved. The
/// second pass reads it: busy by one member's work, never idle. Once the
/// item's turn has ended the mob stands idle.
#[tokio::test]
async fn an_item_that_reaches_a_members_inbox_between_the_passes_is_busy() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("between").await;
    scene.observed_idle().await;
    let applied = scene.first_member_prompts().await;
    let mob_id = scene.handle.mob_id().clone();
    let first_comms = scene
        .service
        .real_comms(&scene.first_session)
        .await
        .expect("the first member's comms runtime");
    assert!(
        scene
            .handle
            .idle_marks
            .inbox_handovers()
            .iter()
            .all(|mark| mark.session_id != scene.first_session),
        "no hand-over mark stands for the member"
    );

    scene.service.set_block_runtime_turns(true);
    let hook = test_seam::between_passes(&mob_id, move |attempt| {
        if attempt == 1 {
            let injector = first_comms.event_injector();
            let _ = meerkat_core::EventInjector::inject(
                injector.as_ref(),
                ContentInput::Text("an item that arrives between the passes".to_string()),
                meerkat_core::config::PlainEventSource::Rpc,
                HandlingMode::Queue,
                None,
            );
        }
        Box::pin(async {})
    });
    let busy = scene.handle.observe_idle().await.expect("observe");
    drop(hook);
    eprintln!("ROW an item arrived between the passes, BUSY: {busy:?}");
    assert!(
        busy.busy.is_idle(),
        "the released counts were read before the item arrived: {busy:?}"
    );
    assert_eq!(busy.standing(), MobStanding::Busy, "{busy:?}");
    assert_eq!(busy.accounted.member_work, 1, "{busy:?}");

    scene.service.set_block_runtime_turns(false);
    scene.service.release_runtime_turns();
    scene.first_member_applied(applied + 1).await;
    let ended = scene.observed_idle().await;
    eprintln!("ROW the item that arrived between the passes was taken: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
}

/// THE MARKS OF A SESSION NO MEMBER READ COVERS ARE DECIDED BY THE RUNTIME,
/// ASKED WITHOUT WAITING. Three marks are raised for a session the runtime
/// does not hold and no roster member names (an aborted task, a previous
/// attachment's cleanup under a real registration, requeued inputs): the
/// scan asks the runtime through a member hosted here, the runtime holds no
/// registration of that session, the three marks end and the mob stands
/// idle at once. The same cleanup mark for a member's own session under its
/// current registration stands: unknown with `previous_attachment_cleanup`
/// alone, asked twice. When that member has retired its session has no
/// registration left, the mark ends by the runtime's answer through the
/// other member, and the mob stands idle.
#[tokio::test]
async fn the_marks_of_a_session_no_member_read_covers_end_by_the_runtimes_answer() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("probe").await;
    scene.observed_idle().await;
    let marks = Arc::clone(&scene.handle.idle_marks);
    let first_comms: Arc<dyn CoreCommsRuntime> = scene
        .service
        .real_comms(&scene.first_session)
        .await
        .expect("the first member's comms runtime");
    let read = scene
        .service
        .runtime_adapter
        .session_quiescence(&scene.first_session, &first_comms);
    let meerkat_runtime::SessionQuiescenceRead::Registered(read) = read else {
        panic!("the first member's session reads registered: {read:?}");
    };
    let current = read.registration.clone();

    let stranger = SessionId::new();
    marks.note_aborted_task(&AgentIdentity::from("scan-probe-stranger"), &stranger);
    marks.note_previous_attachment_cleanup(&stranger, current.clone());
    marks.note_inputs_requeued(&stranger);
    let asked = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW three marks of a session the runtime does not hold: {asked:?}");
    assert_eq!(
        asked.standing(),
        MobStanding::Idle,
        "the runtime holds no registration of the session: the marks end: {asked:?}"
    );
    let after = marks.snapshot();
    assert!(
        after.aborted_task_sessions.is_empty()
            && after.previous_attachment_cleanup.is_empty()
            && after.inputs_requeued.is_empty(),
        "the three marks are cleared"
    );

    marks.note_previous_attachment_cleanup(&scene.first_session, current);
    for ask in ["first", "second"] {
        let stands = scene.handle.observe_idle().await.expect("observe");
        eprintln!("ROW a cleanup mark under the current registration, {ask} ask: {stands:?}");
        assert_eq!(
            causes_of(&stands),
            [MobUnknownCause::PreviousAttachmentCleanup],
            "{stands:?}"
        );
        assert_eq!(stands.unread.previous_attachment_cleanup, 1, "{stands:?}");
        assert!(stands.accounted.is_none(), "{stands:?}");
    }

    scene
        .handle
        .retire(scene.first.clone())
        .await
        .expect("retire the first member");
    let ended = scene.observed_idle().await;
    eprintln!("ROW the marked member retired, the runtime answered: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
    assert!(
        marks.snapshot().previous_attachment_cleanup.is_empty(),
        "the mark of a session with no registration left is cleared"
    );
}

/// WHERE THE RUNTIME CANNOT BE ASKED, A MARK STANDS. A mob with no member
/// hosted here has no comms runtime to ask the runtime through. Marks for a
/// session no roster member names stand there: the mob stands unknown with
/// those causes, asked twice, and never idle. A limit of the scan, said in
/// its text: it is not cured here.
#[tokio::test]
async fn a_mark_stands_where_the_runtime_cannot_be_asked_about_its_session() {
    let _serial = lock_real_comms_tests();
    let (handle, _service) = mob_with_no_member().await;
    let stranger = SessionId::new();
    handle
        .idle_marks
        .note_aborted_task(&AgentIdentity::from("scan-unasked-stranger"), &stranger);
    handle.idle_marks.note_inputs_requeued(&stranger);
    for ask in ["first", "second"] {
        let stands = handle.observe_idle().await.expect("observe");
        eprintln!("ROW marks where the runtime cannot be asked, {ask} ask: {stands:?}");
        let causes = causes_of(&stands);
        assert_eq!(causes.len(), 2, "{stands:?}");
        assert!(
            causes.contains(&MobUnknownCause::AbortedTaskLeftWork)
                && causes.contains(&MobUnknownCause::InputsOwedToNoRegistration),
            "{stands:?}"
        );
        assert!(stands.accounted.is_none(), "{stands:?}");
    }
}

/// THE NOTICES OF A RETIREMENT ARE MARKED WHERE THE RETIREMENT RESOLVES ITS
/// PEERS. A retirement resolves the retiring member's wired peers itself,
/// off the actor, and addresses its notices to the objects it found there.
/// That resolution raises the peer's mark (the row reads the site's own
/// count, since the unwire of the same retirement may mark the same object
/// through its resolver, and a session and object carry one mark). The
/// peer's object is marked when the retirement has returned; once the
/// notice has been taken the mark ends and the mob stands idle.
#[tokio::test]
async fn a_retirement_marks_the_peers_its_notices_are_addressed_to() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("retire-notice").await;
    scene.observed_idle().await;
    let marks = Arc::clone(&scene.handle.idle_marks);
    let marked = |session_id: &SessionId| {
        marks
            .inbox_handovers()
            .iter()
            .filter(|mark| &mark.session_id == session_id)
            .count()
    };
    assert_eq!(
        marked(&scene.second_session),
        0,
        "the marks of the wiring ended at an idle observation"
    );
    let notices_before = marks.raised_at(HandoverSite::RetirementNotices);
    let unwire_before = marks.raised_at(HandoverSite::RetiringUnwireEndpoint);

    scene
        .handle
        .retire(scene.first.clone())
        .await
        .expect("retire the first member");
    let notices = marks.raised_at(HandoverSite::RetirementNotices) - notices_before;
    let unwire = marks.raised_at(HandoverSite::RetiringUnwireEndpoint) - unwire_before;
    eprintln!(
        "ROW a retirement's marks: its own resolution raised {notices}, the unwire's resolver \
         raised {unwire}, marks standing for the peer: {}",
        marked(&scene.second_session)
    );
    assert!(
        notices >= 1,
        "the retirement's own resolution of the wired peer raised its mark"
    );
    assert_eq!(
        marked(&scene.second_session),
        1,
        "the peer's object is marked, once, whichever site raised it first"
    );

    let ended = scene.observed_idle().await;
    eprintln!("ROW the retirement's notice was taken: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
    assert_eq!(marked(&scene.second_session), 0, "the mark has ended");
}

/// Wait, within the step bound, until `site` has raised more marks on
/// `handle`'s actor than `before`.
async fn raised_since(handle: &MobHandle, site: HandoverSite, before: usize) -> usize {
    let marks = Arc::clone(&handle.idle_marks);
    let waited = tokio::time::timeout(STEP, async {
        loop {
            let raised = marks.raised_at(site);
            if raised > before {
                break raised - before;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let Ok(raised) = waited else {
        panic!("{site:?} raised no mark: {:?}", handle.observe_idle().await);
    };
    raised
}

fn marks_of(handle: &MobHandle, session_id: &SessionId) -> usize {
    handle
        .idle_marks
        .inbox_handovers()
        .iter()
        .filter(|mark| &mark.session_id == session_id)
        .count()
}

/// THE WIRING'S NOTICES ARE MARKED AT THE WIRE. Two members are wired and
/// no observation has run yet: the resolver of a hosted member's endpoint
/// has raised a mark for each of them, and each member's object carries
/// one. The first idle observation ends both.
#[tokio::test]
async fn a_wire_marks_both_members_inboxes() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("wire-marks").await;
    let raised = scene
        .handle
        .idle_marks
        .raised_at(HandoverSite::WiringEndpoint);
    eprintln!(
        "ROW a wire's marks: the endpoint resolver raised {raised}, standing for the first \
         member {}, for the second {}",
        marks_of(&scene.handle, &scene.first_session),
        marks_of(&scene.handle, &scene.second_session)
    );
    assert!(raised >= 2, "the wire resolved both members' endpoints");
    assert_eq!(marks_of(&scene.handle, &scene.first_session), 1);
    assert_eq!(marks_of(&scene.handle, &scene.second_session), 1);
    scene.observed_idle().await;
    assert_eq!(marks_of(&scene.handle, &scene.first_session), 0);
    assert_eq!(marks_of(&scene.handle, &scene.second_session), 0);
}

/// A TURN SUBMITTED TO AN AUTONOMOUS MEMBER IS INJECTED INTO A MARKED
/// OBJECT. The member is at rest (the fixture's switch lets a keep-alive
/// turn end). A turn submitted to it is handed over as an injected event:
/// the direct turn's site raises the member's mark, and once the event has
/// been taken and its turn has ended the mark ends and the mob stands idle.
#[tokio::test]
async fn a_turn_submitted_to_an_autonomous_member_marks_its_inbox() {
    let _serial = lock_real_comms_tests();
    let name = "scan-direct-turn";
    let (handle, _service, session_id) = mob_with_one_autonomous_member(name, true).await;
    handle
        .wait_for_kickoff_complete(Some(STEP))
        .await
        .expect("the member's kickoff completes");
    observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    assert_eq!(marks_of(&handle, &session_id), 0);
    let before = handle.idle_marks.raised_at(HandoverSite::DirectTurn);

    let entry = handle
        .get_member(&AgentIdentity::from(name))
        .await
        .expect("read the member")
        .expect("the member's roster entry");
    handle
        .submit_work(
            entry.agent_runtime_id.clone(),
            entry.fence_token,
            WorkRef::new(),
            WorkSpec::new(
                "a turn submitted to the autonomous member".to_string(),
                WorkOrigin::Internal,
            ),
        )
        .await
        .expect("the member's turn is admitted");
    let raised = raised_since(&handle, HandoverSite::DirectTurn, before).await;
    eprintln!("ROW a direct turn's marks: the site raised {raised}");

    let ended = observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    eprintln!("ROW the direct turn has ended: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
    assert_eq!(marks_of(&handle, &session_id), 0, "the mark has ended");
}

/// AN ORCHESTRATOR LIFECYCLE NOTIFICATION IS INJECTED INTO A MARKED OBJECT.
/// The notification has one caller in the crate, a command of the tests;
/// the row drives it for an autonomous orchestrator at rest. Its site
/// raises the orchestrator's mark before the injection is spawned; once
/// the event has been taken the mark ends and the mob stands idle.
#[tokio::test]
async fn an_orchestrator_lifecycle_notice_marks_the_orchestrators_inbox() {
    let _serial = lock_real_comms_tests();
    let (handle, _service, session_id) =
        mob_with_one_autonomous_member("scan-lifecycle-notice", true).await;
    handle
        .wait_for_kickoff_complete(Some(STEP))
        .await
        .expect("the member's kickoff completes");
    observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    assert_eq!(marks_of(&handle, &session_id), 0);
    let before = handle
        .idle_marks
        .raised_at(HandoverSite::OrchestratorLifecycle);

    handle
        .debug_lifecycle_notification_burst(1, "a lifecycle notice")
        .await
        .expect("the notification is handed over");
    let raised = handle
        .idle_marks
        .raised_at(HandoverSite::OrchestratorLifecycle)
        - before;
    eprintln!("ROW a lifecycle notice's marks: the site raised {raised}");
    assert!(
        raised >= 1,
        "the site marks before it hands the injection to its task"
    );

    let ended = observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    eprintln!("ROW the lifecycle notice was taken: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
    assert_eq!(marks_of(&handle, &session_id), 0, "the mark has ended");
}

/// A RESUME'S NOTIFICATION TO AN AUTONOMOUS ORCHESTRATOR IS INJECTED INTO A
/// MARKED OBJECT. The mob is stopped and resumed: the resume's own step
/// injects its notification into the orchestrator's inbox and its site
/// raises the orchestrator's mark. Once the resume has settled and the
/// event has been taken the mark ends and the mob stands idle.
#[tokio::test]
async fn a_resume_notification_marks_the_orchestrators_inbox() {
    let _serial = lock_real_comms_tests();
    let (handle, _service, session_id) =
        mob_with_one_autonomous_member("scan-resume-notice", true).await;
    handle
        .wait_for_kickoff_complete(Some(STEP))
        .await
        .expect("the member's kickoff completes");
    observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    let before = handle
        .idle_marks
        .raised_at(HandoverSite::ResumeNotification);

    handle.stop().await.expect("stop the mob");
    handle.resume().await.expect("resume the mob");
    let raised = raised_since(&handle, HandoverSite::ResumeNotification, before).await;
    eprintln!("ROW a resume notification's marks: the site raised {raised}");

    let ended = observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    eprintln!("ROW the resume's notification was taken: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
    assert_eq!(marks_of(&handle, &session_id), 0, "the mark has ended");
}

/// A FLOW STEP ON AN AUTONOMOUS MEMBER IS INJECTED INTO A MARKED OBJECT. A
/// flow run dispatches its one step to an autonomous member: the step is
/// handed over as an injected event and the flow step's site raises the
/// member's mark. The run is then cancelled; once it has ended and the
/// member has retired the mob stands idle with no mark left.
#[tokio::test]
async fn a_flow_step_on_an_autonomous_member_marks_its_inbox() {
    let _serial = lock_real_comms_tests();
    let mut definition =
        with_cancel_grace_timeout(sample_definition_with_single_step_flow(60_000, 8), 25);
    definition.id = MobId::from(format!("{}-scan-flow-step", definition.id));
    let (handle, service) = create_test_mob_with_runtime_backed_real_comms(definition).await;
    service.set_keep_alive_turns_complete_immediately(true);
    let driven = AgentIdentity::from("scan-flow-step-driven");
    let session_id = handle
        .spawn_with_options(
            ProfileName::from("worker"),
            driven.clone(),
            None,
            Some(crate::MobRuntimeMode::AutonomousHost),
            None,
        )
        .await
        .expect("spawn an autonomous member")
        .bridge_session_id()
        .expect("a member hosted here has a session")
        .clone();
    // A second member hosted here stays: the scan asks the runtime about
    // the retired member's session through it.
    handle
        .spawn_with_options(
            ProfileName::from("lead"),
            AgentIdentity::from("scan-flow-step-other"),
            None,
            Some(crate::MobRuntimeMode::TurnDriven),
            None,
        )
        .await
        .expect("spawn a turn-driven member");
    handle
        .wait_for_ready(Some(STEP))
        .await
        .expect("the member settles ready");
    handle
        .wait_for_kickoff_complete(Some(STEP))
        .await
        .expect("the member's kickoff completes");
    observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    assert_eq!(marks_of(&handle, &session_id), 0);
    let before = handle.idle_marks.raised_at(HandoverSite::FlowStep);

    let run_id = handle
        .run_flow(FlowId::from("demo"), serde_json::json!({}))
        .await
        .expect("run the flow");
    let raised = raised_since(&handle, HandoverSite::FlowStep, before).await;
    eprintln!("ROW a flow step's marks: the site raised {raised}");

    let cancelled = handle.cancel_flow(run_id.clone()).await;
    let terminal = wait_for_run_terminal(&handle, &run_id, STEP).await;
    eprintln!(
        "ROW the flow run after its step was handed over: cancel {cancelled:?}, terminal {:?}",
        terminal.status
    );
    handle
        .retire(driven.clone())
        .await
        .expect("retire the member the run dispatched to");
    let ended = observed_on(&handle, "idle", |observed| {
        observed.standing() == MobStanding::Idle
    })
    .await;
    eprintln!("ROW the flow's member has retired: {ended:?}");
    assert!(
        ended.accounted.is_none() && ended.unread.is_none(),
        "{ended:?}"
    );
    assert_eq!(marks_of(&handle, &session_id), 0, "no mark is left");
}

/// THE FIRST "NOT REGISTERED" ENDS NO HAND-OVER MARK. A hand-over mark for a
/// session no member read covers, whose object is live and empty and which
/// the runtime does not hold. The runtime's answer for such a session is
/// one sample taken after the two passes, so the first one ends nothing:
/// the attempt that reads it keeps the mark and the scan repeats; the next
/// attempt reads the members again in both passes, reads "not registered"
/// again, and ends the mark. Between the passes of each attempt the row
/// reads what stands for that session: the mark stands in the first
/// attempt and still in the second.
#[tokio::test]
async fn the_first_not_registered_read_ends_no_hand_over_mark() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("unreg").await;
    scene.observed_idle().await;
    let mob_id = scene.handle.mob_id().clone();
    let marks = Arc::clone(&scene.handle.idle_marks);
    let stranger = SessionId::new();
    let object: Arc<dyn CoreCommsRuntime> = Arc::new(
        meerkat_comms::CommsRuntime::inproc_only("scan-unregistered-marked-object")
            .expect("create a comms runtime"),
    );
    marks.note_inbox_handover(&stranger, &object, None, HandoverSite::Row);

    let standing = Arc::new(std::sync::Mutex::new(Vec::<(usize, usize)>::new()));
    let asked = {
        let hook_marks = Arc::clone(&marks);
        let session_id = stranger.clone();
        let seen = Arc::clone(&standing);
        let _hook = test_seam::between_passes(&mob_id, move |attempt| {
            let stands = hook_marks
                .inbox_handovers()
                .iter()
                .filter(|mark| mark.session_id == session_id)
                .count();
            seen.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((attempt, stands));
            Box::pin(async {})
        });
        scene.handle.observe_idle().await.expect("observe")
    };
    let standing = standing
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    eprintln!(
        "ROW a hand-over mark of a session the runtime does not hold: (attempt, marks standing between its passes) {standing:?}; the answer: {asked:?}"
    );
    assert_eq!(
        standing.first(),
        Some(&(1, 1)),
        "the first attempt finds the mark standing"
    );
    if asked.standing() == MobStanding::Idle {
        assert_eq!(
            standing,
            [(1, 1), (2, 1)],
            "the first not-registered read ends nothing: a second attempt runs, finds the \
             mark, and its not-registered read ends it"
        );
    } else {
        // A member read was not available on an attempt: the observation
        // ended there, unknown, with the mark still standing. One whose
        // reads are all available ends it.
        assert!(
            unknown_for_an_unavailable_read(&asked, &[MobUnknownCause::PeerDeliveryUnconfirmed]),
            "{asked:?}"
        );
        eprintln!(
            "ROW a hand-over mark of a session the runtime does not hold: CONSERVATIVE BRANCH, \
             the second not-registered read was not shown on this run"
        );
        idle_on_a_direct_ask(
            &scene.handle,
            "the mark of a session the runtime does not hold",
            &[MobUnknownCause::PeerDeliveryUnconfirmed],
        )
        .await;
    }
    assert_eq!(marks_of(&scene.handle, &stranger), 0, "no mark is left");
}

/// THE FIRST ENDING ANSWER ENDS NO SESSION MARK. The three marks of a
/// session (an aborted task's, a previous attachment's cleanup, requeued
/// inputs) for a session no member read covers and the runtime does not
/// hold. As for a hand-over mark, the runtime's answer for such a session
/// is one sample taken after the two passes, so the first one ends
/// nothing: the scan repeats, and the next attempt, which reads the same
/// answer again, ends the three. Between the passes of each attempt the
/// row counts the three marks: three in the first attempt and still three
/// in the second.
#[tokio::test]
async fn the_first_ending_answer_ends_no_session_mark() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("ending").await;
    scene.observed_idle().await;
    let mob_id = scene.handle.mob_id().clone();
    let marks = Arc::clone(&scene.handle.idle_marks);
    let first_comms: Arc<dyn CoreCommsRuntime> = scene
        .service
        .real_comms(&scene.first_session)
        .await
        .expect("the first member's comms runtime");
    let read = scene
        .service
        .runtime_adapter
        .session_quiescence(&scene.first_session, &first_comms);
    let meerkat_runtime::SessionQuiescenceRead::Registered(read) = read else {
        panic!("the first member's session reads registered: {read:?}");
    };

    let stranger = SessionId::new();
    marks.note_aborted_task(&AgentIdentity::from("scan-ending-stranger"), &stranger);
    marks.note_previous_attachment_cleanup(&stranger, read.registration);
    marks.note_inputs_requeued(&stranger);

    let standing = Arc::new(std::sync::Mutex::new(Vec::<(usize, usize)>::new()));
    let asked = {
        let hook_marks = Arc::clone(&marks);
        let session_id = stranger.clone();
        let seen = Arc::clone(&standing);
        let _hook = test_seam::between_passes(&mob_id, move |attempt| {
            let noted = hook_marks.snapshot();
            let stands = usize::from(noted.aborted_task_sessions.contains(&session_id))
                + usize::from(noted.previous_attachment_cleanup.contains_key(&session_id))
                + usize::from(noted.inputs_requeued.contains(&session_id));
            seen.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((attempt, stands));
            Box::pin(async {})
        });
        scene.handle.observe_idle().await.expect("observe")
    };
    let standing = standing
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    eprintln!(
        "ROW three session marks of a session the runtime does not hold: (attempt, marks standing between its passes) {standing:?}; the answer: {asked:?}"
    );
    assert_eq!(
        standing.first(),
        Some(&(1, 3)),
        "the first attempt finds the three marks standing"
    );
    let the_marks = [
        MobUnknownCause::AbortedTaskLeftWork,
        MobUnknownCause::PreviousAttachmentCleanup,
        MobUnknownCause::InputsOwedToNoRegistration,
    ];
    if asked.standing() == MobStanding::Idle {
        assert_eq!(
            standing,
            [(1, 3), (2, 3)],
            "the first ending answer ends nothing: a second attempt runs, finds the three \
             marks, and its ending answer ends them"
        );
    } else {
        // A member read was not available on an attempt: the observation
        // ended there, unknown, with the marks still standing. One whose
        // reads are all available ends them.
        assert!(
            unknown_for_an_unavailable_read(&asked, &the_marks),
            "{asked:?}"
        );
        eprintln!(
            "ROW three session marks of a session the runtime does not hold: CONSERVATIVE \
             BRANCH, the second ending answer was not shown on this run"
        );
        idle_on_a_direct_ask(
            &scene.handle,
            "three marks of a session the runtime does not hold",
            &the_marks,
        )
        .await;
    }
    let after = marks.snapshot();
    assert!(
        after.aborted_task_sessions.is_empty()
            && after.previous_attachment_cleanup.is_empty()
            && after.inputs_requeued.is_empty(),
        "the three marks are cleared"
    );
}

/// One observation of the scene's mob, with the marks of `session_id` that
/// stand between the passes of each of its attempts: its hand-over marks
/// and its requeued-inputs mark, counted together.
async fn observed_counting_marks(
    scene: &Scene,
    session_id: &SessionId,
) -> (Vec<(usize, usize)>, MobIdleObservation) {
    let standing = Arc::new(std::sync::Mutex::new(Vec::<(usize, usize)>::new()));
    let asked = {
        let hook_marks = Arc::clone(&scene.handle.idle_marks);
        let session_id = session_id.clone();
        let seen = Arc::clone(&standing);
        let _hook = test_seam::between_passes(scene.handle.mob_id(), move |attempt| {
            let handed_over = hook_marks
                .inbox_handovers()
                .iter()
                .filter(|mark| mark.session_id == session_id)
                .count();
            let requeued = usize::from(hook_marks.snapshot().inputs_requeued.contains(&session_id));
            seen.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((attempt, handed_over + requeued));
            Box::pin(async {})
        });
        scene.handle.observe_idle().await.expect("observe")
    };
    let standing = standing
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    (standing, asked)
}

/// A FIRST ENDING READ IS FORGOTTEN WHEN THE NEXT OBSERVATION BEGINS. A
/// hand-over mark and a requeued-inputs mark for a session no member read
/// covers and the runtime does not hold; beside them, for the first
/// observation only, a cleanup mark under the first member's current
/// registration, which stands. The first observation makes one attempt: it
/// reads the two ending answers for the first time, the cleanup mark keeps
/// it from repeating, and it answers unknown with the three causes while
/// both marks stand. The row then lifts its cleanup mark. The second
/// observation starts over: what the first one read is no read before for
/// it, so its first attempt ends nothing, it repeats, and its second
/// attempt, which reads the same answers again, ends both marks. Between
/// the passes of each attempt the row counts the two marks.
#[tokio::test]
async fn a_first_ending_read_is_forgotten_when_the_next_observation_begins() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("forgot").await;
    scene.observed_idle().await;
    let marks = Arc::clone(&scene.handle.idle_marks);
    let first_comms: Arc<dyn CoreCommsRuntime> = scene
        .service
        .real_comms(&scene.first_session)
        .await
        .expect("the first member's comms runtime");
    let read = scene
        .service
        .runtime_adapter
        .session_quiescence(&scene.first_session, &first_comms);
    let meerkat_runtime::SessionQuiescenceRead::Registered(read) = read else {
        panic!("the first member's session reads registered: {read:?}");
    };

    let stranger = SessionId::new();
    let object: Arc<dyn CoreCommsRuntime> = Arc::new(
        meerkat_comms::CommsRuntime::inproc_only("scan-forgotten-read-marked-object")
            .expect("create a comms runtime"),
    );
    marks.note_inbox_handover(&stranger, &object, None, HandoverSite::Row);
    marks.note_inputs_requeued(&stranger);
    // The other cause of the first observation: a cleanup mark that stands.
    marks.note_previous_attachment_cleanup(&scene.first_session, read.registration);

    let (first, unknown) = observed_counting_marks(&scene, &stranger).await;
    eprintln!(
        "ROW the first observation, another cause beside two first ending reads: (attempt, marks standing between its passes) {first:?}; the answer: {unknown:?}"
    );
    assert_eq!(
        first,
        [(1, 2)],
        "another cause stands beside the first reads: the first observation does not repeat"
    );
    assert!(
        matches!(unknown.standing(), MobStanding::Unknown(_)),
        "{unknown:?}"
    );
    assert_eq!(unknown.unread.previous_attachment_cleanup, 1, "{unknown:?}");
    assert_eq!(unknown.unread.peer_delivery_unconfirmed, 1, "{unknown:?}");
    assert_eq!(
        unknown.unread.inputs_owed_to_no_registration, 1,
        "{unknown:?}"
    );
    assert!(unknown.accounted.is_none(), "{unknown:?}");
    assert_eq!(
        marks_of(&scene.handle, &stranger),
        1,
        "the hand-over mark stands after its first read"
    );
    assert!(
        marks.snapshot().inputs_requeued.contains(&stranger),
        "the requeued-inputs mark stands after its first read"
    );

    // The row lifts its own obstacle: nothing else changes between the two
    // observations.
    marks.lift_previous_attachment_cleanup(&scene.first_session);

    let (second, idle) = observed_counting_marks(&scene, &stranger).await;
    eprintln!(
        "ROW the second observation, the other cause lifted: (attempt, marks standing between its passes) {second:?}; the answer: {idle:?}"
    );
    assert_eq!(
        second.first(),
        Some(&(1, 2)),
        "what the first observation read is no read before for the second: its first \
         attempt finds both marks standing"
    );
    let the_marks = [
        MobUnknownCause::PeerDeliveryUnconfirmed,
        MobUnknownCause::InputsOwedToNoRegistration,
    ];
    if idle.standing() == MobStanding::Idle {
        assert_eq!(
            second,
            [(1, 2), (2, 2)],
            "its first attempt ends nothing, and a second attempt runs, finds both marks, \
             and its ending read ends them"
        );
    } else {
        // A member read was not available on an attempt: the observation
        // ended there, unknown, with both marks standing. One whose reads
        // are all available ends them.
        assert!(
            unknown_for_an_unavailable_read(&idle, &the_marks),
            "{idle:?}"
        );
        eprintln!(
            "ROW the second observation: CONSERVATIVE BRANCH, the second ending read was not \
             shown on this run"
        );
        idle_on_a_direct_ask(
            &scene.handle,
            "two marks after a forgotten first read",
            &the_marks,
        )
        .await;
    }
    assert_eq!(
        marks_of(&scene.handle, &stranger),
        0,
        "no hand-over mark is left"
    );
    assert!(
        marks.snapshot().inputs_requeued.is_empty(),
        "the requeued-inputs mark is cleared"
    );
}

/// A MEMBER PLACED ON ANOTHER HOST KEEPS A QUIET MOB UNKNOWN. The machine
/// records a placement for a roster member: it runs on a host, and its work
/// is not read from here. Beside two members hosted here and at rest the
/// mob then stands unknown and names `members_placed` with the count,
/// never idle. With the placed member's roster entry gone the mob stands
/// idle again.
#[tokio::test]
async fn a_member_placed_on_another_host_keeps_a_quiet_mob_unknown() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("placed").await;
    scene.observed_idle().await;

    // `member-a`, a worker the machine records on `host-a`, and its roster
    // entry.
    seed_operator_execution_residency(&scene.handle, "placed-member-session").await;
    let placed = AgentIdentity::from("member-a");
    let original = scene.handle.roster.read().await.snapshot();
    {
        let mut entry = original
            .get(&scene.first)
            .cloned()
            .expect("the first member's roster entry");
        entry.agent_identity = placed.clone();
        entry.agent_runtime_id = AgentRuntimeId::new(placed.clone(), Generation::new(0));
        entry.member_ref = crate::event::MemberRef::from_bridge_session_id(SessionId::new());
        let entries = original.list_all().cloned().chain(std::iter::once(entry));
        *scene.handle.roster.write().await =
            super::super::roster_authority::RosterAuthority::from_roster(
                crate::roster::Roster::from_projected_entries(entries),
            );
    }
    assert!(
        scene
            .handle
            .machine_state_watch_rx
            .borrow()
            .member_placement
            .contains_key(&crate::machines::mob_machine::AgentIdentity::from_domain(
                &placed
            )),
        "control: the member is placed"
    );

    let observed = observed_on(&scene.handle, "unknown by its placed member", |observed| {
        observed.standing() != MobStanding::Busy
    })
    .await;
    eprintln!("ROW a mob with a member placed on another host: {observed:?}");
    assert_ne!(
        observed.standing(),
        MobStanding::Idle,
        "a mob with a placed member never stands idle: {observed:?}"
    );
    assert_eq!(observed.unread.members_placed, 1, "{observed:?}");
    assert!(
        causes_of(&observed).contains(&MobUnknownCause::MembersPlaced),
        "{observed:?}"
    );

    *scene.handle.roster.write().await =
        super::super::roster_authority::RosterAuthority::from_roster(original);
    let restored = scene.observed_idle().await;
    eprintln!("ROW the placed member's roster entry gone: {restored:?}");
}

/// A MOB WITH A DORMANT MEMBER, DECIDED BY WHAT THE MACHINE SHOWS. The
/// second member's runtime registration is unregistered from outside the
/// mob and released to it, so the machine holds that member Dormant:
/// seated, and not materialized in this process.
///
/// Whether such a mob may stand idle is decided on the machine's own facts
/// and nowhere else. A wake that is OWED is boot work the machine holds:
/// the mob stands busy and the scan does not run. A wake IN FLIGHT holds
/// the member Waking, not Dormant: it is asked like any member. Only a
/// member the machine holds Dormant, with no boot work owed, is read from
/// that fact and not asked: it is counted under no cause, and the answer
/// is made of what was read of the other member and of what the store
/// says of the dormant member's session (durable work there is accounted
/// work, and a store that does not answer keeps the mob unknown; this
/// fixture's runtime has no store, which holds nothing durable).
///
/// So this row waits for the mob to stand idle and then holds the answer
/// to the machine: nothing accounted, nothing unread, no work the machine
/// holds (so no wake owed), and the member still Dormant when it is read
/// again after the answer. The row prints the answer. It drives no wake.
#[tokio::test]
async fn a_dormant_member_with_no_wake_owed_is_read_from_the_machine_and_not_asked() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("dormant").await;
    scene.observed_idle().await;

    unregister_runtime_session_until_complete(
        scene.service.runtime_adapter.as_ref(),
        &scene.second_session,
    )
    .await
    .expect("the second member's session unregisters");
    let key = crate::machines::mob_machine::AgentIdentity::from_domain(&scene.second);
    let dormant = crate::machines::mob_machine::MemberMaterializationPhase::Dormant;
    let mut machine = scene.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        STEP,
        machine.wait_for(|state| state.member_materialization.get(&key) == Some(&dormant)),
    )
    .await
    .expect("the released registration demotes the member in time")
    .expect("the machine state stays published");

    // In this file's form for a mob at rest: asked until it stands idle.
    // What the release left behind drains on the actor's own loop, and an
    // answer on the way that is busy, or unknown for a read that was not
    // available on that attempt, is a correct one.
    let at_rest = scene.observed_idle().await;
    eprintln!("ROW a mob with a dormant member, at rest: {at_rest:?}");
    assert!(at_rest.accounted.is_none(), "{at_rest:?}");
    assert!(
        at_rest.unread.is_none(),
        "the dormant member is counted under no cause: {at_rest:?}"
    );
    assert!(
        at_rest.machine_held.is_none(),
        "the machine holds no work: no wake is owed: {at_rest:?}"
    );
    assert!(
        scene
            .handle
            .machine_state_watch_rx
            .borrow()
            .member_materialization
            .get(&key)
            == Some(&dormant),
        "the member is still dormant at the answer"
    );
}

/// A scene on a runtime over `runtime_store` whose second member the
/// machine holds Dormant: its runtime registration was unregistered from
/// outside the mob and released to it. Before that the mob stood idle with
/// both members hosted here.
async fn scene_with_a_dormant_member(
    runtime_store: Arc<dyn meerkat_runtime::RuntimeStore>,
    tag: &str,
) -> (Scene, crate::machines::mob_machine::AgentIdentity) {
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let runtime_adapter = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(runtime_store, blob_store)
            .expect("construct runtime authority"),
    );
    let service = Arc::new(RuntimeBackedRealCommsSessionService::with_runtime_adapter(
        runtime_adapter,
    ));
    let handle = MobBuilder::new(sample_definition(), MobStorage::in_memory())
        .with_session_service(service.clone())
        .allow_ephemeral_sessions(true)
        .create()
        .await
        .expect("create mob");
    let scene = Scene::seated(handle, service, tag).await;
    scene.observed_idle().await;

    unregister_runtime_session_until_complete(
        scene.service.runtime_adapter.as_ref(),
        &scene.second_session,
    )
    .await
    .expect("the second member's session unregisters");
    let key = crate::machines::mob_machine::AgentIdentity::from_domain(&scene.second);
    let mut machine = scene.handle.machine_state_watch_rx.clone();
    tokio::time::timeout(
        STEP,
        machine.wait_for(|state| {
            state.member_materialization.get(&key)
                == Some(&crate::machines::mob_machine::MemberMaterializationPhase::Dormant)
        }),
    )
    .await
    .expect("the released registration demotes the member in time")
    .expect("the machine state stays published");
    (scene, key)
}

/// Whether the machine holds `key` Dormant at this instant.
fn held_dormant(scene: &Scene, key: &crate::machines::mob_machine::AgentIdentity) -> bool {
    scene
        .handle
        .machine_state_watch_rx
        .borrow()
        .member_materialization
        .get(key)
        == Some(&crate::machines::mob_machine::MemberMaterializationPhase::Dormant)
}

/// A DORMANT MEMBER WHOSE SESSION HOLDS DURABLE WORK KEEPS THE MOB FROM
/// STANDING IDLE. On a runtime with a store, the machine holds the second
/// member Dormant. THE TWIN FIRST: with nothing durable in the store for
/// that member's session the mob stands idle. A delivery is then submitted
/// to the store for the session's runtime, behind the mob: the machine
/// records no boot work for it, so nothing but the store shows it. The scan
/// does not ask a dormant member; it reads the store for its session, as
/// for any session the runtime does not hold. The pending delivery is
/// durable work of that member: the very next observation is not idle, the
/// mob stands busy by `durable_unregistered_work`, and the member is still
/// Dormant. Without the store read for a dormant member this row is red.
///
/// No twin of this row asks through the surface: the surface's rig arms a
/// delivery owner over the same store, which would claim the parked
/// delivery, so a row there would race it.
#[tokio::test]
async fn a_dormant_member_whose_session_holds_durable_work_never_stands_idle() {
    let _serial = lock_real_comms_tests();
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
        Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
    let (scene, key) =
        scene_with_a_dormant_member(Arc::clone(&runtime_store), "dormant-work").await;
    let quiet = scene.observed_idle().await;
    eprintln!("ROW a dormant member on a runtime with a store, nothing durable: {quiet:?}");
    assert!(held_dormant(&scene, &key), "the member is dormant");

    meerkat_runtime::RuntimeDeliveryInbox::new(Arc::clone(&runtime_store))
        .submit(
            &meerkat_runtime::LogicalRuntimeId::for_session(&scene.second_session),
            meerkat_runtime::RuntimeDeliverySubmission::new(
                meerkat_runtime::RuntimeDeliveryId::new("dormant-member-delivery")
                    .expect("a delivery id"),
                meerkat_runtime::RuntimeDeliveryKind::JobTerminal,
                "dormant-member-job",
                1,
                "dormant-member-interaction",
                b"payload".to_vec(),
            )
            .expect("a delivery submission"),
        )
        .await
        .expect("submit a delivery for the dormant member's session");

    let held = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW a dormant member whose session holds a pending delivery: {held:?}");
    assert_ne!(
        held.standing(),
        MobStanding::Idle,
        "a mob whose dormant member's session holds durable work never stands idle: {held:?}"
    );
    assert_eq!(
        held.accounted.durable_unregistered_work, 1,
        "the store's answer for the dormant member's session is accounted work: {held:?}"
    );
    assert_eq!(held.standing(), MobStanding::Busy, "{held:?}");
    assert!(
        held.machine_held.is_none(),
        "the machine records no boot work for it: only the store shows it: {held:?}"
    );
    assert!(
        held_dormant(&scene, &key),
        "the member is still dormant at the answer"
    );
}

/// A DORMANT MEMBER WHOSE STORE DOES NOT ANSWER KEEPS THE MOB UNKNOWN. The
/// same scene over a store double. Whether the dormant member's session
/// holds durable work is two reads of the store. While the store answers
/// both, the mob stands idle. While it does not support one (the read of
/// the delivery authority), or fails the other (the scan of the runtimes
/// that hold recovery work), that cannot be said: the mob stands unknown
/// and names `sessions_not_readable` with the count, never idle. With the
/// store answering again it stands idle again.
#[tokio::test]
async fn a_dormant_member_whose_store_does_not_answer_keeps_the_mob_unknown() {
    let _serial = lock_real_comms_tests();
    let store = super::actor_isolation::FaultInjectingRuntimeStore::wrapping(Arc::new(
        meerkat_runtime::InMemoryRuntimeStore::new(),
    ));
    let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> = store.clone();
    let (scene, key) = scene_with_a_dormant_member(runtime_store, "dormant-unread").await;
    let not_idle = |unread: &MobIdleObservation, what: &str| {
        assert_ne!(
            unread.standing(),
            MobStanding::Idle,
            "{what}: a mob whose dormant member's store does not answer never stands idle: \
             {unread:?}"
        );
        assert_eq!(unread.unread.sessions_not_readable, 1, "{what}: {unread:?}");
        assert_eq!(
            causes_of(unread),
            [MobUnknownCause::SessionsNotReadable],
            "{what}: {unread:?}"
        );
    };

    // The double does not support the read of the delivery authority. What
    // the release left behind drains on the actor's own loop first.
    let unsupported = observed_on(&scene.handle, "settled", |observed| {
        // An attempt whose read of a member was not available, or whose
        // two passes differ, names a second cause beside this one for that
        // observation. Wait for the settled state this step asserts: the
        // unreadable session is the only unknown. An observation that
        // stands idle on the way fails the row here: the wait must not
        // pass over one. How many sessions it counts stays an assertion.
        assert_ne!(
            observed.standing(),
            MobStanding::Idle,
            "a mob whose dormant member's store does not answer never stands idle on the \
             way: {observed:?}"
        );
        causes_of(observed) == [MobUnknownCause::SessionsNotReadable]
    })
    .await;
    eprintln!("ROW a dormant member, the delivery authority read unsupported: {unsupported:?}");
    not_idle(&unsupported, "the delivery authority read unsupported");

    store.forward_delivery_authority_reads(true);
    let quiet = scene.observed_idle().await;
    eprintln!("ROW a dormant member, the store answering both reads: {quiet:?}");

    store.fail_recovery_work_reads(true);
    let failing = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW a dormant member, the recovery work read failing: {failing:?}");
    not_idle(&failing, "the recovery work read failing");
    assert!(held_dormant(&scene, &key), "the member is still dormant");

    store.fail_recovery_work_reads(false);
    scene.observed_idle().await;
}

/// Drive one live channel of `session` on the member runtime's machine,
/// through the machine's own inputs: an admitted open, the replay its
/// close detaches recorded before the close, the close, and the replay's
/// end with `outcome`. The mob is observed after the open, after the replay
/// is recorded and after the close: at each of them the channel's work is
/// not settled and the mob reads busy, never idle. While the channel is
/// open the released counts read the member as running (an open live
/// channel is a run), so the scan is not asked. From the close until the
/// replay's end the counts are idle and the scan answers: the member's
/// work is accounted, with the live channel cause beside it.
async fn live_channel_opened_and_closed(
    scene: &Scene,
    session: &SessionId,
    channel: &str,
    outcome: meerkat_runtime::meerkat_machine::dsl::LiveCloseReplayOutcome,
) {
    let machine = Arc::clone(&scene.service.runtime_adapter);
    let unsettled = |step: &'static str, channel_open: bool| {
        let handle = scene.handle.clone();
        async move {
            let direct = handle.observe_idle().await.expect("observe");
            assert_ne!(
                direct.standing(),
                MobStanding::Idle,
                "{step}: a mob with a member's live channel work unsettled never stands idle: \
                 {direct:?}"
            );
            let observed = observed_on(&handle, step, |observed| {
                if channel_open {
                    observed.busy.runs >= 1
                } else {
                    observed.busy.is_idle()
                        && observed.unread.live_channel_unread == 1
                        && observed.accounted.member_work >= 1
                }
            })
            .await;
            eprintln!("ROW a member's live channel, {step}: {observed:?}");
            assert_eq!(
                observed.standing(),
                MobStanding::Busy,
                "{step}: {observed:?}"
            );
        }
    };
    assert!(
        machine
            .__admit_live_open_for_test(session, channel)
            .await
            .expect("the machine answers the admission"),
        "the live open is admitted"
    );
    unsettled("the channel open", true).await;
    machine
        .__begin_live_close_replay_for_test(session, channel)
        .await
        .expect("the replay is recorded while the channel is bound");
    unsettled("the replay recorded, the channel still open", true).await;
    machine
        .__record_live_close_for_test(session, channel)
        .await
        .expect("the close is recorded");
    unsettled("the channel closed, its replay running", false).await;
    machine
        .__end_live_close_replay_for_test(session, channel, outcome)
        .await
        .expect("the replay's end is recorded");
}

/// A MEMBER'S LIVE CHANNEL, CLOSED AND SETTLED: THE MOB STANDS IDLE AGAIN.
/// While the channel is open, and from its close until the replay of the
/// rows the close left has ended, the member's work is counted and the live
/// channel cause stands beside it: never idle. Once that replay has ended
/// cleanly nothing a close detached is in flight or missing, and the mob
/// reads idle again with nothing unread: the cause does not outlive the
/// channel.
#[tokio::test]
async fn a_members_live_channel_closed_and_settled_lets_the_mob_stand_idle_again() {
    use meerkat_runtime::meerkat_machine::dsl::LiveCloseReplayOutcome;
    let scene = Scene::two_wired_members("live-clean").await;
    scene.observed_idle().await;

    live_channel_opened_and_closed(
        &scene,
        &scene.first_session,
        "row-live-clean",
        LiveCloseReplayOutcome::Clean,
    )
    .await;
    let settled = idle_on_a_direct_ask(&scene.handle, "after the clean close", &[]).await;
    eprintln!("ROW a member's live channel, closed and its replay ended cleanly: {settled:?}");
    assert!(settled.unread.is_none(), "{settled:?}");
    assert!(settled.accounted.is_none(), "{settled:?}");
}

/// A REPLAY THAT DID NOT END CLEANLY KEEPS THE MOB UNKNOWN. The session
/// refused a row of the closed channel, so that row is not in the
/// transcript: nothing is in flight, and the mob still does not stand idle.
/// It reads unknown with the live channel cause alone, on every ask. The
/// cause follows the channel admitted last: once another live channel is
/// admitted on the session that channel decides, and here it closes
/// cleanly, so the mob stands idle again.
#[tokio::test]
async fn a_live_close_replay_that_did_not_end_cleanly_keeps_the_mob_unknown() {
    use meerkat_runtime::meerkat_machine::dsl::LiveCloseReplayOutcome;
    let scene = Scene::two_wired_members("live-refused").await;
    scene.observed_idle().await;

    live_channel_opened_and_closed(
        &scene,
        &scene.first_session,
        "row-live-refused-row",
        LiveCloseReplayOutcome::RowsUnrecorded,
    )
    .await;
    for ask in ["the first ask", "a second ask"] {
        let direct = scene.handle.observe_idle().await.expect("observe");
        assert_ne!(direct.standing(), MobStanding::Idle, "{ask}: {direct:?}");
        let unknown = observed_on(&scene.handle, ask, |observed| {
            causes_of(observed) == [MobUnknownCause::LiveChannelUnread]
        })
        .await;
        eprintln!("ROW a live close replay that did not end cleanly, {ask}: {unknown:?}");
        assert_eq!(unknown.unread.live_channel_unread, 1, "{unknown:?}");
        assert!(
            unknown.accounted.is_none(),
            "nothing is in flight: {unknown:?}"
        );
    }

    // The fact follows the channel admitted last. Another live channel is
    // admitted and goes away with no replay begun for it (the provider's
    // own close): the earlier channel's outcome is no longer read, and
    // nothing of the later one is in flight or missing.
    let machine = Arc::clone(&scene.service.runtime_adapter);
    assert!(
        machine
            .__admit_live_open_for_test(&scene.first_session, "row-live-later-no-replay")
            .await
            .expect("the machine answers the admission"),
        "the later live open is admitted"
    );
    machine
        .__record_live_close_for_test(&scene.first_session, "row-live-later-no-replay")
        .await
        .expect("the close is recorded");
    let gone = idle_on_a_direct_ask(
        &scene.handle,
        "after a later channel went away with no replay",
        &[],
    )
    .await;
    eprintln!("ROW a later live channel gone with no replay: {gone:?}");
    assert!(gone.unread.is_none(), "{gone:?}");

    // And a channel after that one, closed with a replay that ends cleanly.
    live_channel_opened_and_closed(
        &scene,
        &scene.first_session,
        "row-live-later-clean",
        LiveCloseReplayOutcome::Clean,
    )
    .await;
    let settled = idle_on_a_direct_ask(&scene.handle, "after a later clean close", &[]).await;
    assert!(settled.unread.is_none(), "{settled:?}");
}

/// THE WAKE OF AN ADMITTED PEER WAKE ASK. The mob's responder claims an
/// admitted ask, which spends its id, and hands the member's wake to a task
/// of its own. Until that wake's command is in the actor's queue no table
/// of the actor shows it, so the wake carries a work guard of the mob,
/// taken BEFORE the claim, on the responder's side, and moved into the
/// future the task runs: the scan counts the wake as guarded work from
/// before the id is spent, polled or not, and the wake's end settles the
/// guard and loses nothing. An ask that was served before wakes nobody and
/// leaves no guard open.
#[tokio::test]
async fn the_wake_of_an_admitted_peer_wake_ask_is_guarded_work_from_before_its_claim() {
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("wake-ask").await;
    let at_rest = scene.observed_idle().await;
    assert_eq!(at_rest.standing(), MobStanding::Idle, "{at_rest:?}");
    let before = scene.handle.work_guards.reading();
    assert_eq!(before.open, 0, "nothing is guarded at rest: {before:?}");

    // The claim, where the responder spends the ask's id: it reads what the
    // scan would count at that moment.
    let guards = scene.handle.work_guards.clone();
    let mut at_the_claim = None;
    let wake = crate::runtime::upcall_responder::wake_for_claimed_ask(
        &scene.handle,
        scene.first.clone(),
        || {
            at_the_claim = Some((guards.reading(), guards.open_labels()));
            true
        },
    );
    let (claimed, open) = at_the_claim.expect("the claim ran");
    eprintln!("ROW at the claim of an admitted ask: {claimed:?}, open {open:?}");
    assert_eq!(
        (claimed.total, claimed.open, claimed.lost),
        (before.total + 1, 1, before.lost),
        "the guard is taken before the ask is claimed: {claimed:?}"
    );
    assert_eq!(open, ["peer_wake_ask_wake"]);

    // What the responder hands to its task, made here and not polled.
    let crate::runtime::upcall_responder::ClaimedAsk::Wake(wake) = wake else {
        panic!("a first claim hands the wake over");
    };
    let held = scene.handle.observe_idle().await.expect("observe");
    eprintln!("ROW the scan with that wake handed over and not run: {held:?}");
    assert_eq!(held.accounted.guarded_work, 1, "{held:?}");
    assert_eq!(held.standing(), MobStanding::Busy, "{held:?}");

    wake.await;
    let open = scene.handle.work_guards.open_labels();
    assert!(
        !open.contains(&"peer_wake_ask_wake"),
        "the wake's end settles its guard: {open:?}"
    );
    let again = scene.observed_idle().await;
    assert_eq!(again.standing(), MobStanding::Idle, "{again:?}");
    let ended = scene.handle.work_guards.reading();
    eprintln!("ROW the wake has ended: {ended:?}");
    assert_eq!(
        (ended.open, ended.lost),
        (0, before.lost),
        "the wake ended as guarded work that was settled, not lost: {ended:?}"
    );

    // The same ask handed over again: its claim answers that it was served
    // before. Nobody is woken, and the guard taken for it is settled.
    let served_before = crate::runtime::upcall_responder::wake_for_claimed_ask(
        &scene.handle,
        scene.first.clone(),
        || false,
    );
    assert!(
        matches!(
            served_before,
            crate::runtime::upcall_responder::ClaimedAsk::ServedBefore
        ),
        "an ask served before hands no wake over"
    );
    let after = scene.handle.work_guards.reading();
    eprintln!("ROW an ask served before was refused its wake: {after:?}");
    assert_eq!(
        (after.total, after.open, after.lost),
        (ended.total + 1, 0, before.lost),
        "its guard was taken and settled, and nothing is lost: {after:?}"
    );
}

/// ASK, THEN CLOSE. An admitted peer wake ask was claimed, which spent its
/// id, and its wake is not in the actor's queue yet. An idle close asked
/// in that window counts the wake's guard with the runs: it answers busy
/// by that count and closes nothing, so the wake's command is admitted
/// when it comes. Once the wake has ended the same close closes.
#[tokio::test]
async fn an_idle_close_does_not_close_under_a_claimed_peer_wake_ask() {
    use crate::runtime::upcall_responder::{ClaimedAsk, wake_for_claimed_ask};
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("wake-ask-then-close").await;
    let at_rest = scene.observed_idle().await;
    assert_eq!(at_rest.standing(), MobStanding::Idle, "{at_rest:?}");

    let ClaimedAsk::Wake(wake) = wake_for_claimed_ask(&scene.handle, scene.first.clone(), || true)
    else {
        panic!("a first claim on an open mob hands the wake over");
    };
    let refused = scene.handle.close_if_idle().await.expect("close if idle");
    eprintln!("ROW an idle close between an ask's claim and its wake: {refused:?}");
    assert_eq!(
        refused,
        crate::CloseIfIdleOutcome::Busy(crate::MobBusy {
            runs: 1,
            ..crate::MobBusy::default()
        }),
        "a claimed ask whose wake is not queued yet keeps an idle close from closing"
    );
    assert!(
        scene.handle.admission_closed().borrow().is_none(),
        "a refused idle close closes nothing"
    );

    // The wake's command comes to a mob whose admission is open.
    wake.await;
    assert!(
        scene.handle.admission_closed().borrow().is_none(),
        "the wake was not closed under"
    );
    let again = scene.observed_idle().await;
    assert_eq!(again.standing(), MobStanding::Idle, "{again:?}");
    let closed = scene.handle.close_if_idle().await.expect("close if idle");
    eprintln!("ROW the same close once the wake has ended: {closed:?}");
    assert_eq!(closed, crate::CloseIfIdleOutcome::Closed);
}

/// CLOSE, THEN ASK. The mob closed idle. An admitted peer wake ask that
/// comes after the close takes its guard, finds admission closed and
/// claims nothing: its id stays unspent (the sender may ask again), no
/// wake is handed over, and the guard is settled, not lost.
#[tokio::test]
async fn a_peer_wake_ask_after_an_idle_close_claims_nothing() {
    use crate::runtime::upcall_responder::{ClaimedAsk, wake_for_claimed_ask};
    let _serial = lock_real_comms_tests();
    let scene = Scene::two_wired_members("close-then-wake-ask").await;
    let at_rest = scene.observed_idle().await;
    assert_eq!(at_rest.standing(), MobStanding::Idle, "{at_rest:?}");
    let before = scene.handle.work_guards.reading();
    assert_eq!(
        scene.handle.close_if_idle().await.expect("close if idle"),
        crate::CloseIfIdleOutcome::Closed
    );

    let mut claims = 0;
    let answered = wake_for_claimed_ask(&scene.handle, scene.first.clone(), || {
        claims += 1;
        true
    });
    let not_served = matches!(answered, ClaimedAsk::AdmissionClosed);
    drop(answered);
    let after = scene.handle.work_guards.reading();
    eprintln!(
        "ROW an ask after the idle close: not served {not_served}, claims {claims}, guards {after:?}"
    );
    assert!(
        not_served,
        "an ask that finds admission closed is not served"
    );
    assert_eq!(claims, 0, "the ask's id is not spent on a closed mob");
    assert_eq!(
        (after.total, after.open, after.lost),
        (before.total + 1, 0, before.lost),
        "its guard was taken and settled, and nothing is lost: {after:?}"
    );
}
