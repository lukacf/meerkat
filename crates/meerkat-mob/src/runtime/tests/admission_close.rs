//! D67: public ownership of a running mob and the Closing admission state.
//! An idle close is decided on the actor's serialized admission path, so a
//! racing command is either admitted first (the close answers Busy) or
//! refused after it, never both; the actor's own clones never keep a mob
//! open, and a retained public handle does.

use super::*;
use crate::runtime::actor::spawn_preparation::SpawnPreparationTestGate;
use crate::runtime::admission_close::{CloseIfIdleOutcome, MobAdmissionCloseReason};

/// Bound for test steps that must happen promptly; it only turns a hang into
/// a failure.
const STEP: Duration = Duration::from_secs(10);

/// A turn-driven worker: it has no kickoff turn, so once seated it leaves
/// the mob idle. (An autonomous member's unresolved kickoff is work in
/// flight and keeps the mob busy.)
fn worker_spec(name: &str) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new(ProfileName::from("worker"), AgentIdentity::from(name));
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec
}

fn assert_admission_closed(error: MobError, expected: MobAdmissionCloseReason) {
    match error {
        MobError::AdmissionClosed { reason, .. } => assert_eq!(reason, expected),
        other => panic!("expected AdmissionClosed ({expected}), got {other}"),
    }
}

/// Hold the named member's spawn preparation until a permit is added.
fn hold_spawn(identity: &str) -> Arc<tokio::sync::Semaphore> {
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    arm_spawn_preparation_gate_for_test(
        &AgentIdentity::from(identity),
        SpawnPreparationTestGate {
            entered: None,
            release: Some(Arc::clone(&release)),
            settled: None,
        },
    );
    release
}

/// [`hold_spawn`], also reporting when the named member's preparation has
/// entered the hold: the spawn is then admitted work in flight.
fn hold_spawn_entered(
    identity: &str,
) -> (
    Arc<tokio::sync::Semaphore>,
    tokio::sync::mpsc::UnboundedReceiver<AgentIdentity>,
) {
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let (entered_tx, entered) = tokio::sync::mpsc::unbounded_channel();
    arm_spawn_preparation_gate_for_test(
        &AgentIdentity::from(identity),
        SpawnPreparationTestGate {
            entered: Some(entered_tx),
            release: Some(Arc::clone(&release)),
            settled: None,
        },
    );
    (release, entered)
}

/// Wait until the held spawn's preparation has entered its hold.
async fn spawn_entered(entered: &mut tokio::sync::mpsc::UnboundedReceiver<AgentIdentity>) {
    tokio::time::timeout(STEP, entered.recv())
        .await
        .expect("the spawn preparation enters its hold promptly")
        .expect("spawn preparation gate");
}

async fn enqueue_spawn(
    handle: &MobHandle,
    identity: &str,
) -> oneshot::Receiver<Result<crate::runtime::MemberSpawnReceipt, MobError>> {
    handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::Spawn {
            spec: Box::new(worker_spec(identity)),
            spawn_source: super::handle::SpawnSource::Consumer,
            owner_bridge_session_id: None,
            ops_registry: None,
            held: None,
            reply_tx,
        })
        .await
        .expect("enqueue spawn")
}

async fn enqueue_close_if_idle(
    handle: &MobHandle,
) -> oneshot::Receiver<Result<CloseIfIdleOutcome, MobError>> {
    handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::CloseIfIdle { reply_tx })
        .await
        .expect("enqueue close")
}

async fn reply<T>(reply: oneshot::Receiver<Result<T, MobError>>) -> Result<T, MobError> {
    tokio::time::timeout(STEP, reply)
        .await
        .expect("the actor answers promptly")
        .expect("reply channel")
}

/// One actor round trip, letting commands queued before it run. The owner
/// release is a separate wake branch, so a round trip does not prove when the
/// release was observed; the assertions that follow hold either way.
async fn actor_round_trip(handle: &MobHandle) {
    let phase = handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::QueryPhase { reply_tx })
        .await
        .expect("enqueue phase query");
    reply(phase).await.expect("phase query");
}

async fn await_closed(handle: &MobHandle) -> MobAdmissionCloseReason {
    let mut closed = handle.admission_closed();
    let waited = tokio::time::timeout(STEP, closed.wait_for(Option::is_some))
        .await
        .map(|closed| closed.map(|reason| *reason));
    match waited {
        Ok(Ok(Some(reason))) => reason,
        _ => {
            // Report what kept it open: a busy snapshot, or `None` when the
            // mob is idle and the owner release itself never arrived.
            let busy = handle
                .close_admission(MobAdmissionCloseReason::StandDown)
                .await;
            panic!("admission did not close; busy snapshot: {busy:?}");
        }
    }
}

/// Wait until no work guard of the mob is open. An idle close counts an
/// open guard, and a reconciler started with a first-scan guard holds it
/// until its first scan has found nothing owed. Prints the labels it
/// waited for.
async fn work_guards_settled(handle: &MobHandle) {
    let mut waited_for = handle.work_guards.open_labels();
    let deadline = Instant::now() + STEP;
    while handle.work_guards.open() != 0 {
        for label in handle.work_guards.open_labels() {
            if !waited_for.contains(&label) {
                waited_for.push(label);
            }
        }
        assert!(
            Instant::now() < deadline,
            "work guards stayed open: {:?}",
            handle.work_guards.open_labels()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    eprintln!("ROW waited for the work guards: {waited_for:?}");
}

/// An idle close that its row pins as `Closed`, asked once no work guard of
/// the mob is open.
///
/// The owner tasks of a spawn and of a retire hold a work guard to their
/// end and do not run on the row's thread. A close asked as soon as the
/// call has answered can therefore find a guard of the row's own spawn
/// still open and answer `Busy`, which is the designed answer and not what
/// the row is about. The row waits for the guards first. If the close then
/// answers anything but `Closed`, the failure names the work guards open
/// before the close and after its answer, so that it says what kept the
/// mob busy.
async fn closed_idle_once_guards_settled(handle: &MobHandle, what: &str) {
    work_guards_settled(handle).await;
    let before = handle.work_guards.open_labels();
    let outcome = handle.close_if_idle().await.expect("close if idle");
    let after = handle.work_guards.open_labels();
    eprintln!("ROW {what}: {outcome:?}");
    assert_eq!(
        outcome,
        CloseIfIdleOutcome::Closed,
        "{what}; work guards open before the close: {before:?}, after its answer: {after:?}"
    );
}

/// A retired member's last execution observation is not work in flight: a
/// status read that saw an open run, then the member's retirement, leaves the
/// mob idle, so an idle close closes.
#[tokio::test]
async fn idle_close_ignores_a_retired_members_last_observed_work() {
    let (handle, service) = create_test_mob(with_unique_mob_id(
        sample_definition(),
        "d67-retired-observed-work",
    ))
    .await;
    let member = AgentIdentity::from("d67-retired-observed-work");
    handle
        .spawn_spec(worker_spec("d67-retired-observed-work"))
        .await
        .expect("spawn worker");
    // The status read observes an open run: one unit of in-flight work.
    service.set_execution_snapshots(std::iter::repeat_n(test_member_execution_snapshot(1, 0), 4));
    let progress = handle
        .member_status(&member)
        .await
        .expect("member status")
        .progress
        .expect("a local member's status carries progress");
    assert_eq!(progress.in_flight_work, 1);
    service.set_execution_snapshots(std::iter::empty());

    handle.retire(member).await.expect("retire worker");
    closed_idle_once_guards_settled(
        &handle,
        "a retired member's last observed work must not keep the mob busy",
    )
    .await;
}

#[tokio::test]
async fn idle_close_closes_admission_and_refuses_later_mutation() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    assert!(handle.admission_closed().borrow().is_none());

    assert_eq!(
        handle.close_if_idle().await.expect("close if idle"),
        CloseIfIdleOutcome::Closed
    );
    assert_eq!(
        *handle.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::IdleClose)
    );
    assert_admission_closed(
        handle
            .spawn_spec(worker_spec("d67-idle-late"))
            .await
            .expect_err("a spawn after the close is refused"),
        MobAdmissionCloseReason::IdleClose,
    );
    assert_eq!(
        handle.close_if_idle().await.expect("second close"),
        CloseIfIdleOutcome::AlreadyClosed(MobAdmissionCloseReason::IdleClose)
    );
    // A later unconditional close keeps the first reason.
    assert_eq!(
        handle
            .close_admission(MobAdmissionCloseReason::StandDown)
            .await
            .expect("close admission"),
        None
    );
    assert_eq!(
        *handle.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::IdleClose)
    );
    // Reads and the ordinary Stop stay admitted on a closed mob.
    assert!(
        handle
            .get_member(&AgentIdentity::from("d67-idle-late"))
            .await
            .expect("read")
            .is_none()
    );
    handle
        .stop()
        .await
        .expect("Stop is unchanged on a closed mob");
}

/// An idle close whose caller is gone when the actor reaches it closes
/// nothing: nobody would read the answer, and the caller has already taken
/// the missing answer for "not closed". The mob stays open and admits work;
/// a later idle close whose caller waits is decided as before.
#[tokio::test]
async fn an_idle_close_whose_caller_is_gone_closes_nothing() {
    let (handle, _service) = create_test_mob(with_unique_mob_id(
        sample_definition(),
        "d67-abandoned-close",
    ))
    .await;
    // Queued, and abandoned before the actor reaches it: on this test's
    // single thread the actor runs only once the test waits.
    drop(enqueue_close_if_idle(&handle).await);
    actor_round_trip(&handle).await;
    assert!(
        handle.admission_closed().borrow().is_none(),
        "an idle close nobody waits for closed the mob: {:?}",
        *handle.admission_closed().borrow()
    );
    handle
        .spawn_spec(worker_spec("d67-abandoned-close"))
        .await
        .expect("the mob still admits work");

    closed_idle_once_guards_settled(
        &handle,
        "an idle close whose caller waits is decided as before",
    )
    .await;
    handle.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn admission_racing_the_close_is_admitted_or_refused_never_both() {
    // Spawn first in mailbox order: admitted, so the close finds it in flight
    // and leaves it alone.
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let release = hold_spawn("d67-race-first");
    let spawn = enqueue_spawn(&handle, "d67-race-first").await;
    let close = enqueue_close_if_idle(&handle).await;
    match reply(close).await.expect("close answers") {
        CloseIfIdleOutcome::Busy(busy) => assert!(busy.roster_transitions > 0, "{busy:?}"),
        other => panic!("an admitted spawn keeps the mob busy, got {other:?}"),
    }
    release.add_permits(1);
    reply(spawn).await.expect("the admitted spawn completes");
    assert!(handle.admission_closed().borrow().is_none());
    assert!(
        handle
            .get_member(&AgentIdentity::from("d67-race-first"))
            .await
            .expect("read")
            .is_some()
    );
    handle.shutdown().await.expect("shutdown");

    // Close first: the mob closes and the spawn behind it is refused.
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let close = enqueue_close_if_idle(&handle).await;
    let spawn = enqueue_spawn(&handle, "d67-race-second").await;
    assert_eq!(
        reply(close).await.expect("close answers"),
        CloseIfIdleOutcome::Closed
    );
    assert_admission_closed(
        reply(spawn)
            .await
            .expect_err("the spawn after the close is refused"),
        MobAdmissionCloseReason::IdleClose,
    );
    assert!(
        handle
            .get_member(&AgentIdentity::from("d67-race-second"))
            .await
            .expect("read")
            .is_none()
    );
    handle.shutdown().await.expect("shutdown");

    // Truly concurrent callers: whichever wins, the two answers agree.
    for round in 0..16 {
        let (handle, _service) = create_test_mob(sample_definition()).await;
        let name = format!("d67-race-{round}");
        let (spawned, closed) = tokio::join!(
            handle.spawn_spec(worker_spec(&name)),
            handle.close_if_idle()
        );
        let closed = closed.expect("close answers");
        let present = handle
            .get_member(&AgentIdentity::from(name.as_str()))
            .await
            .expect("read")
            .is_some();
        match spawned {
            Ok(_) => {
                assert!(
                    present,
                    "round {round}: an admitted spawn seated its member"
                );
                assert!(
                    matches!(
                        closed,
                        CloseIfIdleOutcome::Busy(_) | CloseIfIdleOutcome::Closed
                    ),
                    "round {round}: {closed:?}"
                );
            }
            Err(error) => {
                assert_admission_closed(error, MobAdmissionCloseReason::IdleClose);
                assert_eq!(closed, CloseIfIdleOutcome::Closed, "round {round}");
                assert!(!present, "round {round}: a refused spawn seated nothing");
            }
        }
        handle.shutdown().await.expect("shutdown");
    }
}

#[tokio::test]
async fn internal_clones_do_not_keep_an_idle_mob_open() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let observer = handle.observer();
    let read = handle.read_handle();
    assert!(handle.is_public_owner());
    assert!(!observer.is_public_owner());

    // The actor's flow executor, event pumps and recovery drivers still hold
    // their clones; only the public owner goes away.
    drop(handle);
    assert_eq!(
        await_closed(&observer).await,
        MobAdmissionCloseReason::LastOwnerReleased
    );
    assert_admission_closed(
        observer
            .spawn_spec(worker_spec("d67-released-late"))
            .await
            .expect_err("a spawn after the release is refused"),
        MobAdmissionCloseReason::LastOwnerReleased,
    );
    drop(read);
    observer
        .stop()
        .await
        .expect("the observer can still tear the mob down");
}

#[tokio::test]
async fn a_retained_public_handle_keeps_the_mob_open() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let retained = handle.clone();
    let observer = handle.observer();
    drop(handle);
    actor_round_trip(&observer).await;
    actor_round_trip(&observer).await;
    assert!(
        observer.admission_closed().borrow().is_none(),
        "a retained public clone keeps admission open"
    );
    retained
        .spawn_spec(worker_spec("d67-retained"))
        .await
        .expect("the retained owner still admits work");

    drop(retained);
    assert_eq!(
        await_closed(&observer).await,
        MobAdmissionCloseReason::LastOwnerReleased
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_released_busy_mob_closes_once_its_admitted_work_drains() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let observer = handle.observer();
    let (release, mut entered) = hold_spawn_entered("d67-drain");
    let spawn = enqueue_spawn(&handle, "d67-drain").await;
    // The spawn is admitted and in flight before the last owner leaves.
    spawn_entered(&mut entered).await;
    drop(handle);
    // Non-owning observers keep status reads queued for the rest of the
    // test: later traffic must not postpone the release decision forever.
    let reading = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let readers = (0..4)
        .map(|_| {
            let reader = observer.observer();
            let reading = Arc::clone(&reading);
            tokio::spawn(async move {
                while reading.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = reader.status().await;
                }
            })
        })
        .collect::<Vec<_>>();
    actor_round_trip(&observer).await;
    actor_round_trip(&observer).await;
    assert!(
        observer.admission_closed().borrow().is_none(),
        "admitted work in flight keeps the released mob open"
    );

    release.add_permits(1);
    reply(spawn).await.expect("the admitted spawn completes");
    assert_eq!(
        await_closed(&observer).await,
        MobAdmissionCloseReason::LastOwnerReleased
    );
    reading.store(false, std::sync::atomic::Ordering::SeqCst);
    for reader in readers {
        reader.await.expect("status reader");
    }
    assert!(
        observer
            .get_member(&AgentIdentity::from("d67-drain"))
            .await
            .expect("read")
            .is_some(),
        "closing never undoes admitted work"
    );
}

/// AN OPEN WORK GUARD KEEPS AN IDLE CLOSE FROM CLOSING. Guarded work left
/// its caller and no table of the actor holds it, so the four counts of the
/// released read do not show it. The idle close counts the open guards
/// with the runs: it answers busy by that count, closes nothing, and the
/// mob still admits work. Once the guard has settled the same close closes.
#[tokio::test]
async fn an_open_work_guard_keeps_an_idle_close_from_closing() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    work_guards_settled(&handle).await;
    let guard = handle.work_guards.take("row_guard_beside_an_idle_close");
    let observed = handle.observe_idle().await.expect("observe");
    assert!(
        observed.busy.is_idle(),
        "the released counts do not hold the guard: {observed:?}"
    );

    let refused = handle.close_if_idle().await.expect("close if idle");
    eprintln!("ROW an idle close beside an open work guard: {refused:?}");
    assert_eq!(
        refused,
        CloseIfIdleOutcome::Busy(crate::MobBusy {
            runs: 1,
            ..crate::MobBusy::default()
        }),
        "an open work guard keeps an idle close from closing"
    );
    assert!(
        handle.admission_closed().borrow().is_none(),
        "a refused idle close closes nothing"
    );
    handle
        .spawn_spec(worker_spec("d67-beside-a-guard"))
        .await
        .expect("the mob still admits work");

    guard.settle();
    closed_idle_once_guards_settled(&handle, "the same close once the guard has settled").await;
}

/// AN OPEN WORK GUARD KEEPS A LAST-OWNER RELEASE FROM CLOSING, AND ITS END
/// CLOSES THE MOB. The last public owner leaves while a guard is open: the
/// latched release is decided busy and admission stays open. No command
/// tells the actor that a guard has settled: while a release is latched
/// the end of a guard wakes the actor's loop, which decides the release
/// again. The row sends nothing after the guard settles and measures that
/// the close did not wait for the actor's host status tick.
#[tokio::test]
async fn an_open_work_guard_keeps_a_last_owner_release_from_closing() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    work_guards_settled(&handle).await;
    let observer = handle.observer();
    let guard = handle.work_guards.take("row_guard_beside_a_release");
    drop(handle);
    actor_round_trip(&observer).await;
    actor_round_trip(&observer).await;
    let mut closed = observer.admission_closed();
    let closed_meanwhile =
        tokio::time::timeout(Duration::from_millis(500), closed.wait_for(Option::is_some))
            .await
            .is_ok();
    eprintln!("ROW a release beside an open work guard, closed meanwhile: {closed_meanwhile}");
    assert!(
        !closed_meanwhile,
        "an open work guard keeps the released mob open"
    );
    drop(closed);

    let settled_at = Instant::now();
    guard.settle();
    assert_eq!(
        await_closed(&observer).await,
        MobAdmissionCloseReason::LastOwnerReleased
    );
    let waited = settled_at.elapsed();
    eprintln!("ROW the released mob closed {waited:?} after its guard settled, with no command");
    assert!(
        waited < crate::runtime::handle::HOST_STATUS_POLL_INTERVAL / 2,
        "the close waited {waited:?}: for a status tick, not for the guard's end"
    );
}

/// The label of the remote turn reconciler's work guard.
const RECONCILER_GUARD: &str = "remote_turn_intent_reconciler";

/// A mob that was created, shut down and resumed over the same stores,
/// which hold no remote turn row.
async fn resumed_test_mob(label: &str) -> MobHandle {
    let storage = MobStorage::in_memory();
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    let created = MobBuilder::new(
        with_unique_mob_id(sample_definition(), label),
        storage.clone(),
    )
    .with_session_service(service)
    .create()
    .await
    .expect("create mob");
    created.shutdown().await.expect("stop the first runtime");
    let resumed_service = Arc::new(MockSessionService::new());
    let _ = resumed_service.enable_runtime_adapter();
    MobBuilder::for_resume(storage)
        .with_session_service(resumed_service)
        .resume()
        .await
        .expect("resume the mob")
}

/// A MOB THAT WAS JUST CREATED HOLDS NO WORK GUARD. It has no remote turn
/// rows to recover, so its reconciler takes no guard before its first scan
/// and an idle close closes it at once.
#[tokio::test]
async fn a_created_mob_holds_no_work_guard_and_closes_idle_at_once() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let reading = handle.work_guards.reading();
    let taken = handle.work_guards.taken_labels();
    eprintln!("ROW the work guards of a mob just created: {reading:?}, taken: {taken:?}");
    assert!(
        !taken.contains(&RECONCILER_GUARD),
        "a create takes no first-scan guard: {taken:?}"
    );
    assert_eq!(
        (reading.open, reading.lost),
        (0, 0),
        "a mob just created holds no work guard: {:?}",
        handle.work_guards.open_labels()
    );
    assert_eq!(
        handle.close_if_idle().await.expect("close if idle"),
        CloseIfIdleOutcome::Closed
    );
}

/// A RESUMED MOB THAT RECOVERED NO REMOTE TURN HOLDS NO WORK GUARD. Its
/// stores hold no remote turn row, so its start recovered none, its
/// reconciler takes no guard before its first scan and an idle close closes
/// it at once: a host can unload a mob it has just loaded.
#[tokio::test]
async fn a_resumed_mob_that_recovered_no_remote_turn_holds_no_work_guard_and_closes_idle_at_once() {
    let handle = resumed_test_mob("d67-resumed-no-remote-turn").await;
    let reading = handle.work_guards.reading();
    let taken = handle.work_guards.taken_labels();
    eprintln!("ROW the work guards of a mob just resumed: {reading:?}, taken: {taken:?}");
    assert!(
        !taken.contains(&RECONCILER_GUARD),
        "a resume that recovered no remote turn takes no first-scan guard: {taken:?}"
    );
    assert_eq!(
        (reading.open, reading.lost),
        (0, 0),
        "a mob just resumed holds no work guard: {:?}",
        handle.work_guards.open_labels()
    );
    assert_eq!(
        handle.close_if_idle().await.expect("close if idle"),
        CloseIfIdleOutcome::Closed
    );
}

/// THE FIRST-SCAN GUARD IS TAKEN ONLY BY A START THAT RECOVERED REMOTE
/// TURNS. The builder decides it on the two values its start is handed: the
/// runs the recovery left to the reconciler and the private turns still
/// owed. Both empty (a create, or a resume whose stores held no such row):
/// no guard. Either one not empty: the guard.
#[cfg(feature = "runtime-adapter")]
#[test]
fn the_first_scan_guard_is_taken_only_by_a_start_that_recovered_remote_turns() {
    use crate::runtime::remote_turn_reconciler::start_recovered_remote_turns;
    let run_id = RunId::new();
    let owed = placed_turn_intent(
        &MobId::from("d67-recovered"),
        &run_id,
        &crate::ids::StepId::from("step"),
    )
    .obligation;
    let no_runs = BTreeSet::new();
    let one_run = BTreeSet::from([run_id]);
    assert!(!start_recovered_remote_turns(&no_runs, &[]));
    assert!(start_recovered_remote_turns(&one_run, &[]));
    assert!(start_recovered_remote_turns(
        &no_runs,
        std::slice::from_ref(&owed)
    ));
    assert!(start_recovered_remote_turns(&one_run, &[owed]));
}

/// A MOB IS NOT CLOSED IDLE BEFORE THE FIRST SCAN OF A RECONCILER THAT
/// HOLDS ITS FIRST-SCAN GUARD. The reconciler of a start that recovered
/// remote turn rows is started with a work guard and holds it until its
/// first scan that finds nothing owed. An idle close decided while that
/// guard is open answers busy by it and closes nothing; once the scan has
/// run (it finds nothing here) the same close closes.
///
/// The scan runs one debounce after the loop's start, so a slow host can
/// let it run before the row's close is decided. The row tells that apart
/// from a close that ignored the guard by the counter's reading after the
/// answer: a guard still open then was open at the decision. A mob whose
/// scan ran first shows nothing and the row builds another.
#[cfg(feature = "runtime-adapter")]
#[tokio::test]
async fn an_idle_close_before_a_guarded_first_scan_answers_busy() {
    let mut shown = false;
    for attempt in 1..=10 {
        let (handle, service) = create_test_mob(with_unique_mob_id(
            sample_definition(),
            "d67-before-first-scan",
        ))
        .await;
        let driven = start_driven_remote_turn_reconciler(&handle, &service).await;
        let answer = handle.close_if_idle().await.expect("close if idle");
        let held_after = handle.work_guards.open_labels();
        eprintln!(
            "ROW attempt {attempt}, an idle close before the reconciler's first scan: {answer:?}, guards open after the answer: {held_after:?}"
        );
        if held_after.is_empty() {
            // The first scan ran before or while the close was decided:
            // this mob shows nothing either way.
            driven.task.abort();
            let _ = handle.shutdown().await;
            continue;
        }
        assert_eq!(held_after, [RECONCILER_GUARD]);
        assert_eq!(
            answer,
            CloseIfIdleOutcome::Busy(crate::MobBusy {
                runs: 1,
                ..crate::MobBusy::default()
            }),
            "the reconciler's guard was open when the close was decided"
        );
        assert!(
            handle.admission_closed().borrow().is_none(),
            "a refused idle close closes nothing"
        );

        work_guards_settled(&handle).await;
        let closed = handle.close_if_idle().await.expect("close if idle");
        eprintln!("ROW the same close after the reconciler's first scan: {closed:?}");
        assert_eq!(closed, CloseIfIdleOutcome::Closed);
        driven.task.abort();
        shown = true;
        break;
    }
    assert!(
        shown,
        "ten reconcilers scanned before the idle close was decided"
    );
}

/// A MOB RELEASED BEFORE THE FIRST SCAN OF A RECONCILER THAT HOLDS ITS
/// FIRST-SCAN GUARD CLOSES WHEN THAT SCAN ENDS. The last owner leaves
/// while the reconciler still holds its guard: the release is latched and
/// decided busy. The end of that guard wakes the actor, which decides the
/// release again and closes; the row sends nothing meanwhile and measures
/// that the close did not wait for the actor's host status tick.
///
/// A mob whose scan ran before its release was decided closes at once and
/// shows nothing: the row counts only a mob that is still open, with the
/// guard open, after the actor has seen the release.
#[cfg(feature = "runtime-adapter")]
#[tokio::test]
async fn a_mob_released_before_a_guarded_first_scan_closes_when_the_scan_ends() {
    let mut shown = false;
    for attempt in 1..=10 {
        let (handle, service) = create_test_mob(with_unique_mob_id(
            sample_definition(),
            "d67-released-before-first-scan",
        ))
        .await;
        let driven = start_driven_remote_turn_reconciler(&handle, &service).await;
        let observer = handle.observer();
        let counter = handle.work_guards.clone();
        drop(handle);
        actor_round_trip(&observer).await;
        actor_round_trip(&observer).await;
        let latched_at = Instant::now();
        // Read in this order: a guard still open after the mob was seen
        // closed was open when it closed.
        let open_after_release = observer.admission_closed().borrow().is_none();
        let held = counter.open_labels();
        eprintln!(
            "ROW attempt {attempt}, a mob released before the reconciler's first scan: still open {open_after_release}, guards open: {held:?}"
        );
        assert!(
            open_after_release || held.is_empty(),
            "the released mob closed while a work guard was open: {held:?}"
        );
        if !open_after_release || held.is_empty() {
            // The scan ran before the release was decided.
            assert_eq!(
                await_closed(&observer).await,
                MobAdmissionCloseReason::LastOwnerReleased
            );
            driven.task.abort();
            continue;
        }
        assert_eq!(held, [RECONCILER_GUARD]);
        assert_eq!(
            await_closed(&observer).await,
            MobAdmissionCloseReason::LastOwnerReleased
        );
        let waited = latched_at.elapsed();
        eprintln!("ROW the released mob closed {waited:?} after the release was latched");
        assert!(
            waited < crate::runtime::handle::HOST_STATUS_POLL_INTERVAL / 2,
            "the close waited {waited:?}: for a status tick, not for the scan's end"
        );
        driven.task.abort();
        shown = true;
        break;
    }
    assert!(
        shown,
        "ten reconcilers scanned before the release was decided"
    );
}

/// The release counts the commands already queued when it is observed. A
/// batch of spawn completions behind it is taken off the mailbox together
/// (the first by the ordinary receive, the rest inline), and each counts
/// once: the release then closes the idle mob with no later traffic.
#[tokio::test]
async fn a_release_counted_behind_a_spawn_completion_batch_closes_without_later_traffic() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let observer = handle.observer();
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let parked = handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::ParkActorForObservationTest {
            entered_tx,
            release_rx,
            reply_tx,
        })
        .await
        .expect("park the actor");
    tokio::time::timeout(STEP, entered_rx)
        .await
        .expect("the actor parks")
        .expect("park signal");
    // A batch of completions for tickets no slot holds: the batch handler
    // only reports them, and admits nothing.
    for ticket in [u64::MAX, u64::MAX - 1, u64::MAX - 2] {
        handle
            .command_tx
            .send(super::super::scope_gate::RoutedMobCommand::internal(
                MobCommand::SpawnProvisioned {
                    spawn_ticket: ticket,
                    result: Err(MobError::Internal("test completion".to_string())),
                },
            ))
            .await
            .expect("queue a spawn completion");
    }
    drop(handle);
    let _ = release_tx.send(());
    reply(parked).await.expect("the parked command answers");
    assert_eq!(
        await_closed(&observer).await,
        MobAdmissionCloseReason::LastOwnerReleased,
        "the counted batch is paid off by its own receives"
    );
}

#[tokio::test]
async fn close_admission_closes_a_busy_mob_without_stopping_its_work() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let release = hold_spawn("d67-stand-down");
    let spawn = enqueue_spawn(&handle, "d67-stand-down").await;
    let busy = handle
        .close_admission(MobAdmissionCloseReason::StandDown)
        .await
        .expect("close admission")
        .expect("the in-flight spawn is reported");
    assert!(busy.roster_transitions > 0, "{busy:?}");
    assert_eq!(
        *handle.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::StandDown)
    );
    assert_admission_closed(
        handle
            .spawn_spec(worker_spec("d67-stand-down-late"))
            .await
            .expect_err("new work is refused"),
        MobAdmissionCloseReason::StandDown,
    );

    release.add_permits(1);
    reply(spawn)
        .await
        .expect("work admitted before the close completes");
    assert_eq!(
        handle.close_if_idle().await.expect("close if idle"),
        CloseIfIdleOutcome::AlreadyClosed(MobAdmissionCloseReason::StandDown)
    );
}

/// After `shutdown()` the actor takes no more commands, so the mob grants no
/// owner lease either: the admitted Shutdown closes admission with its own
/// reason, which every handle observes.
#[tokio::test]
async fn shutdown_closes_admission_and_refuses_later_owners() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let observer = handle.observer();
    assert!(observer.admission_closed().borrow().is_none());

    handle.shutdown().await.expect("shutdown");
    assert_eq!(
        *observer.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::Shutdown)
    );
    assert_eq!(
        *handle.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::Shutdown)
    );
    for acquirer in [&observer, &handle] {
        match acquirer.acquire_owner() {
            Ok(_) => panic!("a shut-down mob grants no owner"),
            Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Shutdown),
        }
    }
}

/// A Shutdown after an earlier close keeps the first reason (D67).
#[tokio::test]
async fn shutdown_keeps_an_earlier_close_reason() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    assert_eq!(
        handle
            .close_admission(MobAdmissionCloseReason::StandDown)
            .await
            .expect("close admission"),
        None
    );

    handle.shutdown().await.expect("shutdown");
    assert_eq!(
        *handle.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::StandDown)
    );
    match handle.acquire_owner() {
        Ok(_) => panic!("a closed mob grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::StandDown),
    }
}

/// Control: a Stop, the resumable pause, leaves admission open.
#[tokio::test]
async fn stop_leaves_admission_open() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    handle.stop().await.expect("stop");
    actor_round_trip(&handle).await;
    assert!(
        handle.admission_closed().borrow().is_none(),
        "a stopped mob keeps admission open"
    );
    let lease = match handle.acquire_owner() {
        Ok(lease) => lease,
        Err(error) => panic!("a stopped mob grants a foreground owner: {error}"),
    };
    assert!(lease.is_public_owner());
}

/// The admitted Shutdown closes admission before its teardown: while the
/// teardown still waits on a held session, the mob grants no owner lease and
/// refuses new work with the Shutdown reason.
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
#[tokio::test]
async fn shutdown_closes_admission_before_its_teardown() {
    let mut definition = sample_definition();
    definition
        .profiles
        .get_mut(&ProfileName::from("lead"))
        .expect("lead profile")
        .as_inline_mut()
        .expect("inline lead profile")
        .runtime_mode = crate::MobRuntimeMode::TurnDriven;
    let (handle, service) = create_test_mob_with_runtime_backed_real_comms(definition).await;
    let held_session = handle
        .spawn(
            ProfileName::from("lead"),
            AgentIdentity::from("d67-shutdown-held"),
            None,
        )
        .await
        .expect("spawn member")
        .bridge_session_id()
        .expect("session-backed member")
        .clone();
    let guard = service
        .runtime_adapter
        .hold_session_registration_transaction_for_test(&held_session)
        .await;
    let mut parked = handle
        .lifecycle_observations
        .shutdown_teardown_parked
        .subscribe();
    assert!(handle.admission_closed().borrow().is_none());

    let shutdown_handle = handle.clone();
    let shutdown = tokio::spawn(async move {
        shutdown_handle
            .shutdown_with_report(
                crate::runtime::ShutdownOptions::default()
                    .with_deadline(Instant::now() + Duration::from_secs(3)),
            )
            .await
    });
    tokio::time::timeout(STEP, parked.wait_for(|parked| *parked))
        .await
        .expect("the shutdown parks on its teardown")
        .expect("the probe outlives the test");
    assert_eq!(
        *handle.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::Shutdown),
        "admission closed before the teardown"
    );
    match handle.acquire_owner() {
        Ok(_) => panic!("a shutting-down mob grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Shutdown),
    }
    let late = tokio::time::timeout(
        STEP,
        handle.spawn(
            ProfileName::from("lead"),
            AgentIdentity::from("d67-shutdown-late"),
            None,
        ),
    )
    .await
    .expect("the actor answers a spawn during the teardown");
    match late {
        Ok(_) => panic!("a shutting-down mob admits no new member"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Shutdown),
    }
    assert!(
        !shutdown.is_finished(),
        "the teardown is still waiting on the held session"
    );

    drop(guard);
    tokio::time::timeout(STEP, shutdown)
        .await
        .expect("shutdown returns")
        .expect("join")
        .expect("shutdown succeeds");
}

/// After `destroy()` the actor has exited, so the mob grants no owner lease
/// either: the admitted destroy closed admission with its own reason.
#[tokio::test]
async fn destroy_closes_admission_and_refuses_later_owners() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let observer = handle.observer();
    assert!(observer.admission_closed().borrow().is_none());

    handle.destroy().await.expect("destroy");
    assert_eq!(
        *observer.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::Destroyed)
    );
    match observer.acquire_owner() {
        Ok(_) => panic!("a destroyed mob grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Destroyed),
    }
}

/// The destroy closes admission when it is admitted (its durable marker),
/// not when it finishes: a destroy left incomplete after its admission keeps
/// admission closed.
#[tokio::test]
async fn an_incomplete_admitted_destroy_keeps_admission_closed() {
    let definition = with_unique_mob_id(sample_definition(), "d67-destroy-incomplete");
    let events = Arc::new(FaultInjectedMobEventStore::new());
    let service = Arc::new(MockSessionService::new());
    let _adapter = service.enable_runtime_adapter();
    let handle = MobBuilder::new(
        definition,
        MobStorage::with_events_and_runtime_metadata(
            events.clone(),
            Arc::new(InMemoryMobRuntimeMetadataStore::new()),
        ),
    )
    .with_session_service(service.clone())
    .create()
    .await
    .expect("create mob");
    handle
        .spawn_spec(worker_spec("d67-destroy-incomplete-worker"))
        .await
        .expect("spawn worker");
    events.fail_appends_for("MemberRetired").await;

    match handle.destroy().await {
        Err(crate::runtime::handle::MobDestroyError::Incomplete { .. }) => {}
        other => panic!("expected an incomplete destroy, got {other:?}"),
    }
    assert_eq!(
        *handle.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::Destroyed)
    );
    match handle.acquire_owner() {
        Ok(_) => panic!("a mob with an admitted destroy grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Destroyed),
    }
}

/// A mob restored with its durable destroy marker (a destroy admitted, then
/// left incomplete, before the process stopped) starts with admission
/// closed, before its handle escapes: nothing is spawned into it, and no
/// owner lease is granted, while the destroy's retry has not finished, and
/// that retry is still admitted. A current-thread runtime, so the restored
/// actor task has not run when the handle is first read.
#[tokio::test]
async fn a_mob_restored_with_an_admitted_destroy_starts_closed() {
    let definition = with_unique_mob_id(sample_definition(), "d67-destroy-restart");
    let events = Arc::new(FaultInjectedMobEventStore::new());
    let runtime_metadata = Arc::new(InMemoryMobRuntimeMetadataStore::new());
    let service = Arc::new(MockSessionService::new());
    let _adapter = service.enable_runtime_adapter();
    let handle = MobBuilder::new(
        definition,
        MobStorage::with_events_and_runtime_metadata(events.clone(), runtime_metadata.clone()),
    )
    .with_session_service(service.clone())
    .create()
    .await
    .expect("create mob");
    handle
        .spawn_spec(worker_spec("d67-destroy-restart-worker"))
        .await
        .expect("spawn worker");
    events.fail_appends_for("MemberRetired").await;
    match handle.destroy().await {
        Err(crate::runtime::handle::MobDestroyError::Incomplete { .. }) => {}
        other => panic!("expected an incomplete destroy, got {other:?}"),
    }
    crash_stop_and_release_routes(handle).await;

    // The retirement append still fails, so the restored actor's automatic
    // destroy retry stays incomplete and the actor stays up while the test
    // reads it.
    let resumed = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
        events.clone(),
        runtime_metadata,
    ))
    .with_session_service(service)
    .notify_orchestrator_on_resume(false)
    .resume()
    .await
    .expect("resume the destroying mob from its durable marker");
    // Read before this test first yields: only what the builder did before
    // it returned the handle.
    let closed_at_return = *resumed.admission_closed().borrow();
    let owner_at_return = resumed.acquire_owner().map(drop);
    let late_spawn = resumed
        .spawn_spec(worker_spec("d67-destroy-restart-late"))
        .await;
    match late_spawn {
        Ok(_) => panic!("a restored destroying mob admits no new member"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Destroyed),
    }
    assert_eq!(
        closed_at_return,
        Some(MobAdmissionCloseReason::Destroyed),
        "admission is closed before the restored handle escapes"
    );
    match owner_at_return {
        Ok(()) => panic!("a restored destroying mob grants no owner, even before its actor runs"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Destroyed),
    }
    assert_eq!(
        *resumed.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::Destroyed)
    );

    // The destroy's own retry is still admitted: once the retirement append
    // succeeds, it finishes the destroy and the actor exits.
    let mut task = resumed.actor_task_watch();
    events.allow_appends_for("MemberRetired").await;
    assert_eq!(
        task.wait().await,
        crate::runtime::MobActorTaskWait::Returned
    );
}

/// A durability fail-stop exits the actor, so the mob grants no owner lease
/// either: admission closes with the fail-stop's own reason before the actor
/// quiesces and closes its mailbox.
#[tokio::test]
async fn a_durability_fail_stop_closes_admission() {
    let service = Arc::new(MockSessionService::new());
    let _adapter = service.enable_runtime_adapter();
    let definition = with_unique_mob_id(sample_definition(), "d67-durability-fail-stop");
    let runtime_metadata = Arc::new(FaultInjectedRuntimeMetadataStore::new());
    let handle = MobBuilder::new(
        definition,
        MobStorage::with_events_and_runtime_metadata(
            Arc::new(InMemoryMobEventStore::new()),
            runtime_metadata.clone(),
        ),
    )
    .with_session_service(service.clone())
    .create()
    .await
    .expect("create mob");
    let observer = handle.observer();
    assert!(observer.admission_closed().borrow().is_none());

    runtime_metadata.lose_nth_compare_supervisor_completion_with_unreadable_reread(2);
    let error = handle
        .rotate_supervisor()
        .await
        .expect_err("an unreadable reconciliation fail-stops the actor");
    assert!(
        error
            .to_string()
            .contains("fail-stopping for cold recovery"),
        "unexpected reconciliation error: {error}"
    );
    wait_for_actor_fail_stop(&handle).await;
    assert_eq!(
        *observer.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::DurabilityFailStop)
    );
    match observer.acquire_owner() {
        Ok(_) => panic!("a fail-stopped mob grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::DurabilityFailStop),
    }
    drop(observer);
    crash_stop_and_release_routes(handle).await;
}

/// A lost actor task (here, a panic in its loop) takes no further command,
/// so the mob grants no owner lease either: the task's spawn wrapper closes
/// admission with its own reason before it reports the task lost.
#[tokio::test]
async fn a_lost_actor_task_closes_admission() {
    let definition = with_unique_mob_id(sample_definition(), "d67-actor-lost");
    let (handle, _service) = create_test_mob(definition).await;
    let observer = handle.observer();
    let mut task = handle.actor_task_watch();
    assert!(observer.admission_closed().borrow().is_none());

    crate::runtime::actor::panic_actor_loop_for_test(handle.mob_id());
    // Any wake takes the loop to its next turn, where the seam panics.
    let _phase = handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::QueryPhase { reply_tx })
        .await;
    assert_eq!(task.wait().await, crate::runtime::MobActorTaskWait::Lost);
    assert_eq!(
        *observer.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::ActorLost)
    );
    match observer.acquire_owner() {
        Ok(_) => panic!("a lost actor grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::ActorLost),
    }
}

/// A structural composition dispatch failure at a loop boundary stops the
/// actor through its ordinary return, not as a lost task: admission closes
/// with its own reason first, so the stopped mob grants no owner lease.
#[tokio::test]
async fn a_dispatch_failure_closes_admission() {
    let definition = with_unique_mob_id(sample_definition(), "d67-dispatch-failed");
    let (handle, _service) = create_test_mob(definition).await;
    let observer = handle.observer();
    let mut task = handle.actor_task_watch();
    assert!(observer.admission_closed().borrow().is_none());

    crate::runtime::actor::fail_next_boundary_flush_for_test(handle.mob_id());
    // Any command takes the loop to its next boundary, where the flush fails.
    let _phase = handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::QueryPhase { reply_tx })
        .await;
    assert_eq!(
        task.wait().await,
        crate::runtime::MobActorTaskWait::Returned
    );
    assert_eq!(
        *observer.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::DispatchFailed)
    );
    match observer.acquire_owner() {
        Ok(_) => panic!("a mob stopped by a dispatch failure grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::DispatchFailed),
    }
}

/// A durable recovery that fail-stops before command admission exits the
/// actor with admission closed for the fail-stop, so the mob grants no owner
/// lease on the exited actor.
#[tokio::test]
async fn a_startup_fail_stop_closes_admission() {
    let definition = with_unique_mob_id(sample_definition(), "d67-startup-fail-stop");
    crate::runtime::actor::fail_stop_next_actor_start_for_test(&definition.id);
    let (handle, _service) = create_test_mob(definition).await;
    let mut task = handle.actor_task_watch();

    assert_eq!(
        task.wait().await,
        crate::runtime::MobActorTaskWait::Returned
    );
    assert_eq!(
        *handle.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::DurabilityFailStop)
    );
    match handle.acquire_owner() {
        Ok(_) => panic!("a mob fail-stopped at its start grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::DurabilityFailStop),
    }
}

/// While the admitted Shutdown still joins actor work inline (here a held
/// member-live task), a command the Closing state refuses is answered with
/// the close reason, the answer it gets once the Shutdown parks, not as a
/// closed channel: the actor is alive, and its Shutdown can still fail.
#[tokio::test]
async fn a_spawn_during_the_shutdown_drain_is_refused_with_the_close_reason() {
    let definition = with_unique_mob_id(sample_definition(), "d67-shutdown-drain");
    let (handle, _service) = create_test_mob(definition).await;
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let spawned = handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::SpawnHeldLiveMutationForTest {
            release_rx,
            reply_tx,
        })
        .await
        .expect("enqueue the held task");
    tokio::time::timeout(STEP, spawned)
        .await
        .expect("the held task is spawned")
        .expect("spawn reply")
        .expect("spawn the held task");
    let mut admitted = handle.lifecycle_observations.shutdown_admitted.subscribe();

    let shutdown_handle = handle.clone();
    let shutdown = tokio::spawn(async move { shutdown_handle.shutdown().await });
    tokio::time::timeout(STEP, admitted.wait_for(|admitted| *admitted))
        .await
        .expect("the Shutdown is admitted")
        .expect("the observation outlives the test");
    let late = tokio::time::timeout(
        STEP,
        handle.spawn_spec(worker_spec("d67-shutdown-drain-late")),
    )
    .await
    .expect("the actor answers a spawn while it drains");
    match late {
        Ok(_) => panic!("a shutting-down mob admits no new member"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Shutdown),
    }
    assert!(
        !shutdown.is_finished(),
        "the Shutdown still joins the held task"
    );

    drop(release_tx);
    tokio::time::timeout(STEP, shutdown)
        .await
        .expect("the Shutdown returns")
        .expect("join")
        .expect("the Shutdown finishes");
}

/// A Shutdown that fails after its admission keeps the actor as the retry
/// owner with admission closed: the Closing set stays refused, and a retried
/// Shutdown is admitted and finishes.
#[tokio::test]
async fn a_failed_shutdown_keeps_admission_closed_and_its_retry_finishes() {
    let definition = with_unique_mob_id(sample_definition(), "d67-failed-shutdown");
    let (handle, _service) = create_test_mob(definition).await;

    crate::runtime::actor::fail_next_shutdown_drain_for_test(handle.mob_id());
    let error = tokio::time::timeout(STEP, handle.shutdown())
        .await
        .expect("the failed Shutdown answers")
        .expect_err("the Shutdown fails in its drain");
    assert!(
        error
            .to_string()
            .contains("test seam: the Shutdown's lifecycle drain fails"),
        "unexpected Shutdown failure: {error}"
    );
    assert_eq!(
        *handle.admission_closed().borrow(),
        Some(MobAdmissionCloseReason::Shutdown)
    );
    let late = tokio::time::timeout(
        STEP,
        handle.spawn_spec(worker_spec("d67-failed-shutdown-late")),
    )
    .await
    .expect("the live actor answers a spawn");
    match late {
        Ok(_) => panic!("a mob whose Shutdown failed admits no new member"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Shutdown),
    }
    match handle.acquire_owner() {
        Ok(_) => panic!("a mob whose Shutdown failed grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::Shutdown),
    }

    tokio::time::timeout(STEP, handle.shutdown())
        .await
        .expect("the retried Shutdown answers")
        .expect("the retried Shutdown is admitted and finishes");
}

/// After a failed Shutdown, Stop and Destroy stay available too.
#[tokio::test]
async fn stop_and_destroy_stay_available_after_a_failed_shutdown() {
    let definition = with_unique_mob_id(sample_definition(), "d67-failed-shutdown-teardown");
    let (handle, _service) = create_test_mob(definition).await;

    crate::runtime::actor::fail_next_shutdown_drain_for_test(handle.mob_id());
    tokio::time::timeout(STEP, handle.shutdown())
        .await
        .expect("the failed Shutdown answers")
        .expect_err("the Shutdown fails in its drain");
    tokio::time::timeout(STEP, handle.stop())
        .await
        .expect("the Stop answers")
        .expect("the Stop is admitted and finishes");
    tokio::time::timeout(STEP, handle.destroy())
        .await
        .expect("the destroy answers")
        .expect("the destroy is admitted and finishes");
}

/// Hold the next Shutdown's drain on a member-live task it joins, until the
/// returned sender is dropped.
async fn hold_shutdown_drain(handle: &MobHandle) -> tokio::sync::oneshot::Sender<()> {
    tokio::time::timeout(STEP, handle.hold_shutdown_drain_for_test())
        .await
        .expect("the held task is spawned")
        .expect("spawn the held task")
}

/// Start a Shutdown and return once it is admitted, so it is draining.
async fn start_shutdown(handle: &MobHandle) -> tokio::task::JoinHandle<Result<(), MobError>> {
    let mut admitted = handle.lifecycle_observations.shutdown_admitted.subscribe();
    let shutdown_handle = handle.clone();
    let shutdown = tokio::spawn(async move { shutdown_handle.shutdown().await });
    tokio::time::timeout(STEP, admitted.wait_for(|admitted| *admitted))
        .await
        .expect("the Shutdown is admitted")
        .expect("the observation outlives the test");
    shutdown
}

fn assert_shutdown_in_progress<T>(result: Result<T, MobError>, expected: &MobId) {
    match result {
        Ok(_) => panic!("a draining Shutdown runs no other request"),
        Err(MobError::ShutdownInProgress { mob_id }) => assert_eq!(&mob_id, expected),
        Err(other) => panic!("expected ShutdownInProgress, got {other}"),
    }
}

/// While a Shutdown drains its own work, `stop()` is refused at once with
/// `ShutdownInProgress`: never a closed channel (the actor is alive) and
/// never a wait for a lifecycle transition. Here the Shutdown then fails, so
/// the retried Stop runs on the live actor.
#[tokio::test]
async fn a_stop_during_a_failing_shutdown_drain_is_refused_at_once_and_runs_on_retry() {
    let definition = with_unique_mob_id(sample_definition(), "d67-stop-failing-drain");
    let (handle, _service) = create_test_mob(definition).await;
    let release_tx = hold_shutdown_drain(&handle).await;
    crate::runtime::actor::fail_next_shutdown_drain_for_test(handle.mob_id());
    let shutdown = start_shutdown(&handle).await;

    let asked = tokio::time::Instant::now();
    let refused = tokio::time::timeout(STEP, handle.stop())
        .await
        .expect("the Stop is answered during the drain");
    let waited = asked.elapsed();
    assert_shutdown_in_progress(refused, handle.mob_id());
    assert!(
        waited < Duration::from_secs(1),
        "stop() returned the refusal after {waited:?}"
    );
    assert!(
        !shutdown.is_finished(),
        "the Shutdown still joins the held task"
    );

    drop(release_tx);
    tokio::time::timeout(STEP, shutdown)
        .await
        .expect("the Shutdown returns")
        .expect("join")
        .expect_err("the Shutdown fails in its drain");
    tokio::time::timeout(STEP, handle.stop())
        .await
        .expect("the retried Stop answers")
        .expect("the retried Stop runs on the live actor");
    assert_eq!(
        handle
            .status()
            .await
            .expect("the live actor reports its phase"),
        MobState::Stopped
    );
}

/// The same Stop during a Shutdown drain that then commits is refused the
/// same way, and once the actor has exited a request finds its command
/// channel closed.
#[tokio::test]
async fn a_stop_during_a_committing_shutdown_drain_is_refused_then_finds_the_actor_gone() {
    let definition = with_unique_mob_id(sample_definition(), "d67-stop-committing-drain");
    let (handle, _service) = create_test_mob(definition).await;
    let release_tx = hold_shutdown_drain(&handle).await;
    let mut task = handle.actor_task_watch();
    let shutdown = start_shutdown(&handle).await;

    let refused = tokio::time::timeout(STEP, handle.stop())
        .await
        .expect("the Stop is answered during the drain");
    assert_shutdown_in_progress(refused, handle.mob_id());

    drop(release_tx);
    tokio::time::timeout(STEP, shutdown)
        .await
        .expect("the Shutdown returns")
        .expect("join")
        .expect("the Shutdown finishes");
    assert_eq!(
        task.wait().await,
        crate::runtime::MobActorTaskWait::Returned
    );
    match tokio::time::timeout(STEP, handle.stop())
        .await
        .expect("a Stop after the exit answers")
    {
        Ok(_) => panic!("an exited actor runs no Stop"),
        Err(MobError::ActorCommandChannelClosed) => {}
        Err(other) => panic!("expected a closed command channel after the exit, got {other}"),
    }
}

/// A recovered placed Reset intent returns once the mob's admission is
/// closed. The live actor refuses a Reset for the rest of its life, so no
/// retry could run it; the durable intent stays recorded for the next start.
#[cfg(feature = "runtime-adapter")]
#[tokio::test]
async fn a_recovered_placed_reset_intent_returns_once_admission_is_closed() {
    let definition = with_unique_mob_id(sample_definition(), "d67-recovered-reset-closed");
    let (handle, _service) = create_test_mob(definition).await;
    tokio::time::timeout(
        STEP,
        handle.close_admission(MobAdmissionCloseReason::StandDown),
    )
    .await
    .expect("the close answers")
    .expect("the idle mob closes its admission");
    tokio::time::timeout(
        STEP,
        crate::runtime::builder::drive_recovered_placed_lifecycle_intent(
            handle.clone(),
            crate::machines::mob_machine::PlacedCompletionLifecycleIntentKind::Reset,
            None,
        ),
    )
    .await
    .expect("the recovered Reset intent returns once admission is closed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acquire_owner_racing_the_close_is_owned_or_refused_never_both() {
    for round in 0..16 {
        let (handle, _service) = create_test_mob(sample_definition()).await;
        let observer = handle.observer();
        let acquirer = observer.clone();
        let acquire = tokio::spawn(async move { acquirer.acquire_owner() });
        let closer = observer.clone();
        let close = tokio::spawn(async move { closer.close_if_idle().await });
        let acquired = acquire.await.expect("acquire task");
        let closed = close.await.expect("close task").expect("close answers");
        match acquired {
            Ok(lease) => {
                assert!(lease.is_public_owner());
                match closed {
                    CloseIfIdleOutcome::Busy(busy) => {
                        assert!(busy.foreground_owners >= 1, "round {round}: {busy:?}");
                    }
                    other => panic!("round {round}: an acquired owner was closed: {other:?}"),
                }
                assert!(observer.admission_closed().borrow().is_none());
            }
            Err(error) => {
                assert_admission_closed(error, MobAdmissionCloseReason::IdleClose);
                assert_eq!(closed, CloseIfIdleOutcome::Closed, "round {round}");
            }
        }
        handle.shutdown().await.expect("shutdown");
    }
}

#[tokio::test]
async fn an_owner_acquired_after_the_release_keeps_a_draining_mob_open() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let observer = handle.observer();
    let (release, mut entered) = hold_spawn_entered("d67-lease-drain");
    let spawn = enqueue_spawn(&handle, "d67-lease-drain").await;
    // The last owner leaves while the spawn is in flight: the release is
    // latched behind the busy mob.
    spawn_entered(&mut entered).await;
    drop(handle);
    actor_round_trip(&observer).await;
    let lease = observer
        .acquire_owner()
        .expect("an open mob grants a foreground owner");

    release.add_permits(1);
    reply(spawn).await.expect("the admitted spawn completes");
    actor_round_trip(&observer).await;
    actor_round_trip(&observer).await;
    assert!(
        observer.admission_closed().borrow().is_none(),
        "the earlier release does not close a mob a new owner holds"
    );

    drop(lease);
    assert_eq!(
        await_closed(&observer).await,
        MobAdmissionCloseReason::LastOwnerReleased
    );
    match observer.acquire_owner() {
        Ok(_) => panic!("a closed mob grants no owner"),
        Err(error) => assert_admission_closed(error, MobAdmissionCloseReason::LastOwnerReleased),
    }
}

#[tokio::test]
async fn an_owner_call_in_flight_keeps_the_mob_open_until_it_is_admitted() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let observer = handle.observer();
    let release = hold_spawn("d67-in-flight");
    let caller = handle.clone();
    let call = tokio::spawn(async move {
        caller
            .spawn_spec(worker_spec("d67-in-flight"))
            .await
            .map(|_| ())
    });
    drop(handle);
    actor_round_trip(&observer).await;
    actor_round_trip(&observer).await;
    assert!(
        observer.admission_closed().borrow().is_none(),
        "the caller's owning handle keeps the mob open while its spawn is in flight"
    );

    release.add_permits(1);
    tokio::time::timeout(STEP, call)
        .await
        .expect("the call completes")
        .expect("call task")
        .expect("the in-flight spawn is admitted, not orphaned");
    assert_eq!(
        await_closed(&observer).await,
        MobAdmissionCloseReason::LastOwnerReleased
    );
    assert!(
        observer
            .get_member(&AgentIdentity::from("d67-in-flight"))
            .await
            .expect("read")
            .is_some()
    );
}

#[tokio::test]
async fn native_accepted_but_held_work_keeps_the_mob_busy() {
    let (handle, service) = create_test_mob(sample_definition()).await;
    let identity = AgentIdentity::from("d67-held");
    // The lead profile is externally addressable, so it takes direct turns.
    let mut spec = SpawnMemberSpec::new(ProfileName::from("lead"), identity.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    handle
        .spawn_spec(spec)
        .await
        .expect("spawn turn-driven lead");

    service.hold_start_turns();
    let mut held = service.held_start_turn_entries();
    let entered_before = *held.borrow_and_update();
    handle
        .member(&identity)
        .await
        .expect("member handle")
        .send("hold this turn", HandlingMode::Queue)
        .await
        .expect("the turn is admitted");
    tokio::time::timeout(STEP, held.wait_for(|entries| *entries > entered_before))
        .await
        .expect("the turn enters the hold")
        .expect("held-turn signal");

    match handle.close_if_idle().await.expect("close if idle") {
        CloseIfIdleOutcome::Busy(busy) => assert!(busy.runs >= 1, "{busy:?}"),
        other => panic!("a held native turn keeps the mob busy, got {other:?}"),
    }
    assert!(handle.admission_closed().borrow().is_none());

    service.release_held_start_turns();
    let closed = tokio::time::timeout(STEP, async {
        loop {
            match handle.close_if_idle().await.expect("close if idle") {
                CloseIfIdleOutcome::Closed => break,
                CloseIfIdleOutcome::Busy(_) => {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "the mob closes once the held turn ends");
}

/// Observe the mob until it reads idle, within the step bound: work that a
/// spawn or a turn leaves behind drains on the actor's own loop.
async fn observed_idle(handle: &MobHandle) -> crate::MobIdleObservation {
    let waited = tokio::time::timeout(STEP, async {
        loop {
            let observed = handle.observe_idle().await.expect("observe");
            if observed.is_idle() {
                break observed;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    let Ok(observed) = waited else {
        panic!(
            "the mob did not read idle: {:?}",
            handle.observe_idle().await
        );
    };
    observed
}

/// An observation reads what an idle close is decided on and closes
/// nothing: a mob that reads idle still admits work, a spawn in flight
/// reads busy with the counts the close would answer, and after a close
/// the observation names why admission is closed.
#[tokio::test]
async fn an_idle_observation_reads_what_a_close_would_find_and_closes_nothing() {
    let (handle, _service) = create_test_mob(sample_definition()).await;

    let idle = handle.observe_idle().await.expect("observe an idle mob");
    assert!(idle.is_idle(), "{idle:?}");
    assert!(
        handle.admission_closed().borrow().is_none(),
        "the observation closed nothing"
    );

    let (release, mut entered) = hold_spawn_entered("d67-observed");
    let spawn = enqueue_spawn(&handle, "d67-observed").await;
    spawn_entered(&mut entered).await;
    let busy = handle.observe_idle().await.expect("observe a busy mob");
    assert!(
        !busy.is_idle() && busy.admission_closed.is_none(),
        "a spawn in flight reads busy: {busy:?}"
    );
    match handle.close_if_idle().await.expect("close if idle") {
        CloseIfIdleOutcome::Busy(found) => assert_eq!(
            found, busy.busy,
            "the observation read what the close is decided on"
        ),
        other => panic!("a spawn in flight keeps the mob busy, got {other:?}"),
    }
    release.add_permits(1);
    reply(spawn).await.expect("the held spawn completes");

    let idle = observed_idle(&handle).await;
    assert!(
        handle.admission_closed().borrow().is_none(),
        "no observation closed admission: {idle:?}"
    );
    handle
        .spawn_spec(worker_spec("d67-after-observation"))
        .await
        .expect("a mob that was observed idle still admits work");

    observed_idle(&handle).await;
    closed_idle_once_guards_settled(&handle, "the close of a mob that was observed idle").await;
    let closed = handle.observe_idle().await.expect("observe a closed mob");
    assert_eq!(
        closed.admission_closed,
        Some(MobAdmissionCloseReason::IdleClose)
    );
    assert!(
        !closed.is_idle(),
        "a mob whose admission is closed does not read idle: {closed:?}"
    );
}

/// An observation counts the foreground owner leases and takes none: a
/// lease reads busy while it is held, the mob reads idle once it is
/// dropped, with the launched handle still held, and nothing closed.
#[tokio::test]
async fn an_idle_observation_counts_a_foreground_lease_and_takes_none() {
    let (handle, _service) = create_test_mob(sample_definition()).await;

    let lease = handle.acquire_owner().expect("an owner lease");
    let held = handle.observe_idle().await.expect("observe under a lease");
    assert_eq!(held.busy.foreground_owners, 1, "{held:?}");
    assert!(!held.is_idle(), "{held:?}");
    let again = handle.observe_idle().await.expect("observe again");
    assert_eq!(
        again.busy.foreground_owners, 1,
        "an observation takes no lease of its own: {again:?}"
    );

    drop(lease);
    let released = handle
        .observe_idle()
        .await
        .expect("observe after the release");
    assert!(released.is_idle(), "{released:?}");
    assert!(
        handle.admission_closed().borrow().is_none(),
        "the launched handle still owns the mob: nothing closed"
    );
}

/// An observation reads the native work a member's session holds: a turn
/// that is accepted and held at its start reads busy, and the mob reads
/// idle once the turn has ended. Admission stays open throughout.
#[tokio::test]
async fn an_idle_observation_reads_native_accepted_work() {
    let (handle, service) = create_test_mob(sample_definition()).await;
    let identity = AgentIdentity::from("d67-observed-held");
    // The lead profile is externally addressable, so it takes direct turns.
    let mut spec = SpawnMemberSpec::new(ProfileName::from("lead"), identity.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    handle
        .spawn_spec(spec)
        .await
        .expect("spawn turn-driven lead");

    service.hold_start_turns();
    let mut held = service.held_start_turn_entries();
    let entered_before = *held.borrow_and_update();
    handle
        .member(&identity)
        .await
        .expect("member handle")
        .send("hold this turn", HandlingMode::Queue)
        .await
        .expect("the turn is admitted");
    tokio::time::timeout(STEP, held.wait_for(|entries| *entries > entered_before))
        .await
        .expect("the turn enters the hold")
        .expect("held-turn signal");

    let busy = handle.observe_idle().await.expect("observe a held turn");
    assert!(busy.busy.runs >= 1 && !busy.is_idle(), "{busy:?}");

    service.release_held_start_turns();
    observed_idle(&handle).await;
    assert!(
        handle.admission_closed().borrow().is_none(),
        "no observation closed admission"
    );
}

/// Observe the mob until its standing satisfies `settled`, within the step
/// bound: what a start, a spawn or a turn leaves behind (a task not yet
/// joined, a guard not yet settled) reads busy until the actor has taken it
/// back.
async fn observed_standing(
    handle: &MobHandle,
    what: &str,
    settled: impl Fn(&crate::MobStanding) -> bool,
) -> crate::MobIdleObservation {
    let waited = tokio::time::timeout(STEP, async {
        loop {
            let observed = handle.observe_idle().await.expect("observe");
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
            handle.observe_idle().await
        );
    };
    observed
}

/// A quiet running mob with no member stands idle on the plain fixture: the
/// actor's own accounting is empty, there is no member to read, and the
/// fixture's session service answers that no removed session actor is
/// exiting. The released `is_idle()` of the same observation keeps its
/// meaning, and nothing is closed.
#[tokio::test]
async fn a_quiet_running_mob_with_no_member_stands_idle() {
    use crate::MobStanding;

    let (handle, _service) = create_test_mob(sample_definition()).await;
    let quiet = observed_standing(&handle, "idle", |standing| {
        matches!(standing, MobStanding::Idle)
    })
    .await;
    eprintln!("ROW plain fixture, no member: {quiet:?}");
    assert!(quiet.is_idle(), "the released read is unchanged: {quiet:?}");
    assert_eq!(quiet.phase, MobState::Running, "{quiet:?}");
    assert!(quiet.machine_held.is_none(), "{quiet:?}");
    assert!(quiet.accounted.is_none(), "{quiet:?}");
    assert!(quiet.unread.is_none(), "{quiet:?}");
    assert!(!quiet.unread.no_runtime_adapter, "{quiet:?}");
    assert_eq!(quiet.standing().as_str(), "idle");
    assert!(
        handle.admission_closed().borrow().is_none(),
        "the observation closed nothing"
    );
}

/// On the plain fixture a member's comms runtime is a double that answers
/// no inbox snapshot: a quiet mob with such a member stands unknown, never
/// idle, and names the member's unread inbox; the released `is_idle()` of
/// the same observation is true as before.
#[tokio::test]
async fn a_member_whose_inbox_cannot_be_read_keeps_a_quiet_mob_unknown() {
    use crate::{MobStanding, MobUnknownCause};

    let (handle, _service) = create_test_mob(sample_definition()).await;
    handle
        .spawn_spec(worker_spec("standing-unread-inbox"))
        .await
        .expect("seat a member");
    let quiet = observed_standing(&handle, "unknown", |standing| {
        matches!(standing, MobStanding::Unknown(_))
    })
    .await;
    eprintln!("ROW plain fixture, one member: {quiet:?}");
    assert!(quiet.is_idle(), "the released read is unchanged: {quiet:?}");
    let MobStanding::Unknown(unread) = quiet.standing() else {
        panic!("a mob whose member's inbox is unread stands unknown: {quiet:?}");
    };
    assert_eq!(unread, quiet.unread);
    let causes: Vec<MobUnknownCause> = unread.causes().collect();
    assert!(
        causes.contains(&MobUnknownCause::MemberInboxUnread),
        "the member's inbox was not read: {causes:?}"
    );
    assert!(
        !causes.contains(&MobUnknownCause::NoRuntimeAdapter),
        "the fixture has a runtime adapter: {causes:?}"
    );
    assert_eq!(quiet.standing().as_str(), "unknown");
}

/// A quiet mob over the runtime-backed fixture, with no member, stands
/// idle: it carries neither the missing-adapter cause nor any other.
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
#[tokio::test]
async fn a_quiet_mob_with_a_runtime_adapter_stands_idle() {
    use crate::MobStanding;

    let (handle, _service) =
        create_test_mob_with_runtime_backed_real_comms(sample_definition()).await;
    let quiet = observed_standing(&handle, "idle", |standing| {
        matches!(standing, MobStanding::Idle)
    })
    .await;
    assert!(quiet.is_idle(), "{quiet:?}");
    assert!(quiet.unread.is_none(), "{quiet:?}");
    assert!(quiet.accounted.is_none(), "{quiet:?}");
}

/// A completed mob stands finished. The released `is_idle()` of the same
/// observation is true, as it was: it reads the counts and the close only.
#[tokio::test]
async fn a_completed_mob_stands_finished_where_the_released_read_says_idle() {
    use crate::{MobFinished, MobStanding};

    let (handle, _service) = create_test_mob(sample_definition()).await;
    handle.complete().await.expect("complete the mob");

    let completed = handle
        .observe_idle()
        .await
        .expect("observe a completed mob");
    assert_eq!(completed.phase, MobState::Completed, "{completed:?}");
    assert!(
        completed.is_idle(),
        "the released read keeps its meaning: {completed:?}"
    );
    assert_eq!(
        completed.standing(),
        MobStanding::Finished(MobFinished::Completed),
        "{completed:?}"
    );
    assert_eq!(completed.standing().as_str(), "finished");
}

/// A stopped mob stands stopped, and idle again once it is resumed and
/// quiet: a pause is neither finished nor idle.
#[tokio::test]
async fn a_stopped_mob_stands_stopped_until_it_is_resumed() {
    use crate::MobStanding;

    let (handle, _service) = create_test_mob(sample_definition()).await;
    handle.stop().await.expect("stop");
    let stopped = observed_idle(&handle).await;
    assert_eq!(stopped.phase, MobState::Stopped, "{stopped:?}");
    assert_eq!(stopped.standing(), MobStanding::Stopped, "{stopped:?}");

    handle.resume().await.expect("resume");
    let resumed = observed_standing(&handle, "idle", |standing| {
        matches!(standing, MobStanding::Idle)
    })
    .await;
    assert_eq!(resumed.phase, MobState::Running, "{resumed:?}");
    assert!(resumed.is_idle(), "{resumed:?}");
}

/// A mob whose admission was closed because it was idle stands closed with
/// that reason: closed, not finished and not idle.
#[tokio::test]
async fn a_mob_closed_idle_stands_closed_with_its_reason() {
    use crate::MobStanding;

    let (handle, _service) = create_test_mob(sample_definition()).await;
    assert_eq!(
        handle.close_if_idle().await.expect("close if idle"),
        CloseIfIdleOutcome::Closed
    );
    let closed = handle.observe_idle().await.expect("observe a closed mob");
    assert!(!closed.is_idle(), "{closed:?}");
    assert_eq!(
        closed.standing(),
        MobStanding::Closed(MobAdmissionCloseReason::IdleClose),
        "{closed:?}"
    );
}

/// A spawn in flight stands busy. Once the spawn has completed the mob is
/// not busy any more; on the plain fixture it then stands unknown, because
/// the seated member's comms runtime is a double whose inbox cannot be
/// read.
#[tokio::test]
async fn a_spawn_in_flight_stands_busy() {
    use crate::MobStanding;

    let (handle, _service) = create_test_mob(sample_definition()).await;
    let (release, mut entered) = hold_spawn_entered("standing-busy");
    let spawn = enqueue_spawn(&handle, "standing-busy").await;
    spawn_entered(&mut entered).await;

    let busy = handle.observe_idle().await.expect("observe a busy mob");
    assert_eq!(busy.standing(), MobStanding::Busy, "{busy:?}");
    assert_eq!(busy.standing().as_str(), "busy");

    release.add_permits(1);
    reply(spawn).await.expect("the held spawn completes");
    let after = observed_standing(&handle, "unknown", |standing| {
        matches!(standing, MobStanding::Unknown(_))
    })
    .await;
    assert!(after.is_idle(), "{after:?}");
}

/// The pure table of the typed standing. Each unread fact stands as its
/// own cause and only as its own; each accounted count is work. Over every
/// phase, with and without counted work, machine-held work, accounted work,
/// unread evidence and a close: any work is busy; an ended lifecycle is
/// finished; a quiet running mob with admission open is idle exactly when
/// nothing is unread, and unknown with what is unread otherwise. The
/// standing never contradicts the released `is_idle()`: idle by the
/// standing is idle by the released read.
#[test]
fn the_standing_agrees_with_the_released_idle_read() {
    use crate::MobUnknownCause;
    use crate::{
        MobAccountedWork, MobBusy, MobFinished, MobIdleObservation, MobMachineHeld, MobStanding,
        MobUnread,
    };

    // Each unread fact stands as its own cause, and only as its own.
    let none = MobUnread::default();
    assert!(none.is_none());
    assert_eq!(none.causes().count(), 0);
    let each_cause = [
        (
            MobUnread {
                no_runtime_adapter: true,
                ..none
            },
            MobUnknownCause::NoRuntimeAdapter,
            "no_runtime_adapter",
        ),
        (
            MobUnread {
                members_placed: 2,
                ..none
            },
            MobUnknownCause::MembersPlaced,
            "members_placed",
        ),
        (
            MobUnread {
                sessions_not_readable: 1,
                ..none
            },
            MobUnknownCause::SessionsNotReadable,
            "sessions_not_readable",
        ),
        (
            MobUnread {
                member_inbox_unread: 1,
                ..none
            },
            MobUnknownCause::MemberInboxUnread,
            "member_inbox_unread",
        ),
        (
            MobUnread {
                peer_delivery_unconfirmed: 1,
                ..none
            },
            MobUnknownCause::PeerDeliveryUnconfirmed,
            "peer_delivery_unconfirmed",
        ),
        (
            MobUnread {
                unstable: true,
                ..none
            },
            MobUnknownCause::Unstable,
            "unstable",
        ),
        (
            MobUnread {
                member_work_unvalidated: 1,
                ..none
            },
            MobUnknownCause::MemberWorkUnvalidated,
            "member_work_unvalidated",
        ),
        (
            MobUnread {
                detached_work_lost: true,
                ..none
            },
            MobUnknownCause::DetachedWorkLost,
            "detached_work_lost",
        ),
        (
            MobUnread {
                aborted_task_left_work: 1,
                ..none
            },
            MobUnknownCause::AbortedTaskLeftWork,
            "aborted_task_left_work",
        ),
        (
            MobUnread {
                session_exit_unread: true,
                ..none
            },
            MobUnknownCause::SessionExitUnread,
            "session_exit_unread",
        ),
        (
            MobUnread {
                exits_pending_unbound: 1,
                ..none
            },
            MobUnknownCause::SessionExitUnread,
            "session_exit_unread",
        ),
        (
            MobUnread {
                live_channel_unread: 1,
                ..none
            },
            MobUnknownCause::LiveChannelUnread,
            "live_channel_unread",
        ),
        (
            MobUnread {
                remote_turn_intents_unread: true,
                ..none
            },
            MobUnknownCause::RemoteTurnIntentsUnread,
            "remote_turn_intents_unread",
        ),
        (
            MobUnread {
                previous_attachment_cleanup: 1,
                ..none
            },
            MobUnknownCause::PreviousAttachmentCleanup,
            "previous_attachment_cleanup",
        ),
        (
            MobUnread {
                inputs_owed_to_no_registration: 1,
                ..none
            },
            MobUnknownCause::InputsOwedToNoRegistration,
            "inputs_owed_to_no_registration",
        ),
        (
            MobUnread {
                owned_mob_members_unread: 1,
                ..none
            },
            MobUnknownCause::OwnedMobMembersUnread,
            "owned_mob_members_unread",
        ),
        (
            MobUnread {
                member_operation_missing: 1,
                ..none
            },
            MobUnknownCause::MemberOperationMissing,
            "member_operation_missing",
        ),
        (
            MobUnread {
                scan_not_run: true,
                ..none
            },
            MobUnknownCause::ScanNotRun,
            "scan_not_run",
        ),
    ];
    for (unread, cause, word) in each_cause {
        assert_eq!(unread.causes().collect::<Vec<_>>(), [cause], "{unread:?}");
        assert_eq!(cause.as_str(), word);
        assert!(!unread.is_none(), "{unread:?}");
    }
    let everything_unread = MobUnread {
        no_runtime_adapter: true,
        members_placed: 2,
        sessions_not_readable: 1,
        member_inbox_unread: 1,
        peer_delivery_unconfirmed: 1,
        unstable: true,
        member_work_unvalidated: 1,
        detached_work_lost: true,
        aborted_task_left_work: 1,
        session_exit_unread: true,
        exits_pending_unbound: 1,
        live_channel_unread: 1,
        remote_turn_intents_unread: true,
        previous_attachment_cleanup: 1,
        inputs_owed_to_no_registration: 1,
        owned_mob_members_unread: 1,
        member_operation_missing: 1,
        scan_not_run: true,
    };
    assert_eq!(
        everything_unread.causes().collect::<Vec<_>>(),
        [
            MobUnknownCause::NoRuntimeAdapter,
            MobUnknownCause::MembersPlaced,
            MobUnknownCause::SessionsNotReadable,
            MobUnknownCause::MemberInboxUnread,
            MobUnknownCause::PeerDeliveryUnconfirmed,
            MobUnknownCause::Unstable,
            MobUnknownCause::MemberWorkUnvalidated,
            MobUnknownCause::DetachedWorkLost,
            MobUnknownCause::AbortedTaskLeftWork,
            MobUnknownCause::SessionExitUnread,
            MobUnknownCause::LiveChannelUnread,
            MobUnknownCause::RemoteTurnIntentsUnread,
            MobUnknownCause::PreviousAttachmentCleanup,
            MobUnknownCause::InputsOwedToNoRegistration,
            MobUnknownCause::OwnedMobMembersUnread,
            MobUnknownCause::MemberOperationMissing,
            MobUnknownCause::ScanNotRun,
        ]
    );

    // Each accounted count is work, and only the default accounts for none.
    let nothing_accounted = MobAccountedWork::default();
    assert!(nothing_accounted.is_none());
    let each_account = [
        MobAccountedWork {
            work_tasks: 1,
            ..nothing_accounted
        },
        MobAccountedWork {
            guarded_work: 1,
            ..nothing_accounted
        },
        MobAccountedWork {
            actor_tables: 1,
            ..nothing_accounted
        },
        MobAccountedWork {
            member_work: 1,
            ..nothing_accounted
        },
        MobAccountedWork {
            session_exits_pending: 1,
            ..nothing_accounted
        },
        MobAccountedWork {
            durable_unregistered_work: 1,
            ..nothing_accounted
        },
        MobAccountedWork {
            queued_commands: 1,
            ..nothing_accounted
        },
    ];
    for accounted in each_account {
        assert!(!accounted.is_none(), "{accounted:?}");
    }

    let unread_inbox = MobUnread {
        member_inbox_unread: 1,
        ..none
    };
    let working = MobBusy {
        runs: 1,
        ..MobBusy::default()
    };
    let owing = MobMachineHeld {
        boot_work_owed: 1,
        ..MobMachineHeld::default()
    };
    let mut accounts = vec![nothing_accounted];
    accounts.extend(each_account);
    for phase in [
        MobState::Creating,
        MobState::Running,
        MobState::Stopped,
        MobState::Completed,
        MobState::Destroyed,
    ] {
        for busy in [MobBusy::default(), working] {
            for machine_held in [MobMachineHeld::default(), owing] {
                for accounted in &accounts {
                    for unread in [none, unread_inbox, everything_unread] {
                        for admission_closed in [None, Some(MobAdmissionCloseReason::StandDown)] {
                            let observed = MobIdleObservation {
                                busy,
                                admission_closed,
                                phase,
                                machine_held,
                                accounted: *accounted,
                                unread,
                            };
                            let standing = observed.standing();
                            let quiet =
                                busy.is_idle() && machine_held.is_none() && accounted.is_none();
                            let expected = if !quiet || phase == MobState::Creating {
                                MobStanding::Busy
                            } else {
                                match (phase, admission_closed) {
                                    (MobState::Completed, _) => {
                                        MobStanding::Finished(MobFinished::Completed)
                                    }
                                    (MobState::Destroyed, _) => {
                                        MobStanding::Finished(MobFinished::Destroyed)
                                    }
                                    (_, Some(reason)) => MobStanding::Closed(reason),
                                    (MobState::Stopped, None) => MobStanding::Stopped,
                                    _ if unread.is_none() => MobStanding::Idle,
                                    _ => MobStanding::Unknown(unread),
                                }
                            };
                            assert_eq!(standing, expected, "{observed:?}");
                            if !busy.is_idle() {
                                assert!(!observed.is_idle(), "{observed:?}");
                                assert_eq!(standing, MobStanding::Busy, "{observed:?}");
                            }
                            if standing == MobStanding::Idle {
                                assert!(
                                    observed.is_idle(),
                                    "idle by the standing is idle by the released read: \
                                     {observed:?}"
                                );
                                assert_eq!(phase, MobState::Running, "{observed:?}");
                            }
                            if observed.is_idle() {
                                assert!(
                                    !matches!(standing, MobStanding::Closed(_)),
                                    "an observation the released read calls idle has \
                                     admission open: {observed:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(MobStanding::Idle.as_str(), "idle");
}

/// THE ONE PLACE THAT BUILDS AN OBSERVATION, without a scan's result: the
/// observation says itself that its scan did not run, and it never stands
/// idle, whatever counts, phase, held work and cheap facts it is given and
/// whatever the ownership reads (no lease, admission open). With a scan's
/// result that found nothing, the same quiet running mob stands idle.
#[cfg(feature = "runtime-adapter")]
#[test]
fn no_observation_whose_scan_did_not_run_stands_idle() {
    use crate::runtime::actor::idle_scan::test_seam;
    use crate::runtime::admission_close::{MobObservationCheapFacts, MobOwnership};
    use crate::{
        MobAccountedWork, MobBusy, MobMachineHeld, MobStanding, MobUnknownCause, MobUnread,
    };

    let ownership = MobOwnership::new();
    let working = MobBusy {
        runs: 1,
        ..MobBusy::default()
    };
    let owing = MobMachineHeld {
        boot_work_owed: 1,
        ..MobMachineHeld::default()
    };
    let cheap_facts = [
        MobObservationCheapFacts::default(),
        MobObservationCheapFacts {
            members_placed: 2,
            no_runtime_adapter: false,
        },
        MobObservationCheapFacts {
            members_placed: 0,
            no_runtime_adapter: true,
        },
    ];
    for phase in [
        MobState::Creating,
        MobState::Running,
        MobState::Stopped,
        MobState::Completed,
        MobState::Destroyed,
    ] {
        for busy in [MobBusy::default(), working] {
            for machine_held in [MobMachineHeld::default(), owing] {
                for cheap in cheap_facts {
                    let observed = ownership.observe(busy, phase, machine_held, None, cheap);
                    assert!(observed.unread.scan_not_run, "{observed:?}");
                    assert!(observed.accounted.is_none(), "{observed:?}");
                    assert_eq!(
                        observed.unread.members_placed, cheap.members_placed,
                        "{observed:?}"
                    );
                    assert_eq!(
                        observed.unread.no_runtime_adapter, cheap.no_runtime_adapter,
                        "{observed:?}"
                    );
                    assert_ne!(
                        observed.standing(),
                        MobStanding::Idle,
                        "an observation whose scan did not run never stands idle: {observed:?}"
                    );
                    if phase == MobState::Running && busy.is_idle() && machine_held.is_none() {
                        let MobStanding::Unknown(unread) = observed.standing() else {
                            panic!("a quiet running mob with no scan is unknown: {observed:?}");
                        };
                        assert!(
                            unread
                                .causes()
                                .any(|cause| cause == MobUnknownCause::ScanNotRun),
                            "{observed:?}"
                        );
                    }
                }
            }
        }
    }

    // The same quiet running mob with a scan's result that found nothing.
    let scanned = ownership.observe(
        MobBusy::default(),
        MobState::Running,
        MobMachineHeld::default(),
        Some(test_seam::scan_result(
            MobAccountedWork::default(),
            MobUnread::default(),
        )),
        MobObservationCheapFacts {
            members_placed: 2,
            no_runtime_adapter: true,
        },
    );
    assert!(!scanned.unread.scan_not_run, "{scanned:?}");
    assert_eq!(scanned.standing(), MobStanding::Idle, "{scanned:?}");
}

/// A LEASE RELEASED BETWEEN THE GATE AND THE ANSWER. A foreground lease
/// held when the observation decides whether to scan keeps the scan from
/// running. Released before the observation reads the leases for its
/// answer, it leaves every count zero: the answer still says that its scan
/// did not run, unknown by `scan_not_run` alone, never idle. The next
/// observation runs the scan and stands idle. The hold between the two
/// reads is a seam of the observation, not a sleep.
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
#[tokio::test]
async fn a_lease_released_after_the_gate_does_not_make_the_answer_idle() {
    use crate::runtime::actor::idle_scan::test_seam;
    use crate::{MobStanding, MobUnknownCause};

    let (handle, _service) =
        create_test_mob_with_runtime_backed_real_comms(sample_definition()).await;
    let quiet = observed_standing(&handle, "idle", |standing| {
        matches!(standing, MobStanding::Idle)
    })
    .await;
    assert!(quiet.unread.is_none(), "{quiet:?}");

    let lease = Arc::new(std::sync::Mutex::new(Some(
        handle.acquire_owner().expect("an owner lease"),
    )));
    let held = Arc::clone(&lease);
    let hook = test_seam::before_answer(handle.mob_id(), move || {
        // Inside the hold: the lease that kept the scan from running goes.
        drop(
            held.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
        );
    });
    let observed = handle.observe_idle().await.expect("observe");
    drop(hook);
    eprintln!("ROW a lease was released between the gate and the answer: {observed:?}");
    assert_eq!(
        observed.busy.foreground_owners, 0,
        "the answer's read finds no lease: {observed:?}"
    );
    assert!(observed.busy.is_idle(), "{observed:?}");
    assert!(observed.accounted.is_none(), "{observed:?}");
    let MobStanding::Unknown(unread) = observed.standing() else {
        panic!("not idle, and not busy: unknown: {observed:?}");
    };
    assert_eq!(
        unread.causes().collect::<Vec<_>>(),
        [MobUnknownCause::ScanNotRun],
        "{observed:?}"
    );

    let next = handle.observe_idle().await.expect("observe again");
    eprintln!("ROW the next observation ran its scan: {next:?}");
    assert_eq!(next.standing(), MobStanding::Idle, "{next:?}");
    assert!(!next.unread.scan_not_run, "{next:?}");
}

/// The public member read keeps a finished member, a seated one and an
/// identity the mob has no record of apart, from the mob machine alone.
#[tokio::test]
async fn a_member_reads_completed_active_or_unknown_from_the_machine() {
    use crate::MobMemberStatus;

    let (handle, _service) = create_test_mob(sample_definition()).await;
    let stranger = handle
        .member_status(&AgentIdentity::from("standing-nobody"))
        .await
        .expect("the read of an identity the mob has no record of");
    assert_eq!(stranger.status, MobMemberStatus::Unknown);
    assert!(stranger.is_final);

    handle
        .spawn_spec(worker_spec("standing-member"))
        .await
        .expect("seat a member");
    let member = AgentIdentity::from("standing-member");
    let seated = handle
        .member_status(&member)
        .await
        .expect("a seated member");
    assert_eq!(seated.status, MobMemberStatus::Active);
    assert!(!seated.is_final);

    handle
        .retire(member.clone())
        .await
        .expect("retire the member");
    let retired = handle
        .member_status(&member)
        .await
        .expect("a retired member");
    assert_eq!(retired.status, MobMemberStatus::Completed);
    assert!(retired.is_final);
}

/// THE OBSERVATION GATE (test support).
/// `MobHandle::arm_idle_observation_test_gate` holds the next observation
/// of one mob before its actor is asked. While it is held the mob's actor
/// serves other commands and another mob's observation is not held;
/// released, the held observation answers. The gate fires once.
#[tokio::test]
async fn the_observation_gate_holds_one_mobs_next_observation_and_no_other() {
    let mut held_definition = sample_definition();
    held_definition.id = MobId::from("observation-gate-held");
    let mut free_definition = sample_definition();
    free_definition.id = MobId::from("observation-gate-free");
    let (handle, _service) = create_test_mob(held_definition).await;
    let (other, _other_service) = create_test_mob(free_definition).await;

    let (entered, release) = MobHandle::arm_idle_observation_test_gate(handle.mob_id().clone());
    let held = tokio::spawn({
        let handle = handle.clone();
        async move { handle.observe_idle().await }
    });
    tokio::time::timeout(STEP, entered)
        .await
        .expect("an observation of the mob reaches the gate")
        .expect("the gate was armed");

    tokio::time::timeout(STEP, other.observe_idle())
        .await
        .expect("another mob's observation is not held")
        .expect("observe the other mob");
    tokio::time::timeout(STEP, actor_round_trip(&handle))
        .await
        .expect("the mob's actor serves other commands meanwhile");
    assert!(
        !held.is_finished(),
        "the held observation has not been answered"
    );

    release
        .send(())
        .expect("the held observation still waits at the gate");
    let observed = tokio::time::timeout(STEP, held)
        .await
        .expect("the released observation answers")
        .expect("join")
        .expect("observe");
    assert!(observed.is_idle(), "{observed:?}");

    tokio::time::timeout(STEP, handle.observe_idle())
        .await
        .expect("the gate fired once: the next observation is not held")
        .expect("observe again");
}

#[test]
fn live_control_is_classified_by_verb() {
    use super::super::bridge_protocol::BridgeLiveControlVerb;
    let control = |verb| {
        let (reply_tx, _reply_rx) = oneshot::channel();
        MobCommand::MemberLiveControl {
            agent_identity: AgentIdentity::from("d67-live"),
            channel_id: "channel".to_string(),
            verb,
            reply_tx,
        }
    };
    assert!(control(BridgeLiveControlVerb::CommitInput).refused_while_admission_closed());
    assert!(!control(BridgeLiveControlVerb::Interrupt).refused_while_admission_closed());
    assert!(!control(BridgeLiveControlVerb::Refresh).refused_while_admission_closed());
}
