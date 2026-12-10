//! Rows of the idle pass: what one look at a machine's sessions reads, what
//! the idle decision makes of it, that the look waits for nothing, and the
//! process's list of machines.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::idle_pass::{idle_look_over, is_listed, listed_times, process_idle_look};
use super::*;
use std::time::Duration;

use meerkat_core::lifecycle::RunId;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;
use meerkat_core::ops::OperationId;
use meerkat_core::ops_lifecycle::{OperationKind, OperationSpec, OpsLifecycleRegistry};
use tokio::sync::Notify;

use crate::idle_memory_return::{IdleDecision, IdleLook, IdleTracker, SessionSample};

/// How long a row waits for something that must happen.
const ROW_BOUND: Duration = Duration::from_secs(10);

/// The time of a row's look number `look`, with looks a minute apart.
fn at(look: u64) -> Duration {
    Duration::from_secs(60 * look)
}

fn prompt(text: &str) -> crate::Input {
    crate::Input::Prompt(crate::PromptInput::new(text, None))
}

struct ExecutorGate {
    apply_entered: Notify,
    release_apply: Notify,
}

/// Holds each run inside `apply` until the row releases it, then completes it.
struct GatedExecutor {
    gate: Arc<ExecutorGate>,
}

#[async_trait::async_trait]
impl CoreExecutor for GatedExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        self.gate.apply_entered.notify_one();
        self.gate.release_apply.notified().await;
        Ok(CoreApplyOutput::with_untyped_snapshot(
            RunBoundaryReceiptDraft {
                run_id,
                boundary: RunApplyBoundary::RunStart,
                contributing_input_ids: primitive.contributing_input_ids().to_vec(),
                conversation_digest: None,
                message_count: 0,
            },
            None,
            None,
        ))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

async fn registered(machine: &Arc<MeerkatMachine>) -> SessionId {
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register the session");
    session_id
}

/// A session with a runtime loop whose runs the row holds open.
async fn registered_with_gated_runs(
    machine: &Arc<MeerkatMachine>,
) -> (SessionId, Arc<ExecutorGate>) {
    let session_id = SessionId::new();
    let gate = Arc::new(ExecutorGate {
        apply_entered: Notify::new(),
        release_apply: Notify::new(),
    });
    machine
        .register_session_with_executor(
            session_id.clone(),
            Box::new(GatedExecutor {
                gate: Arc::clone(&gate),
            }),
        )
        .await
        .expect("register a session with a runtime loop");
    (session_id, gate)
}

/// Admit a prompt and wait until its run stands inside the executor.
async fn run_held_open(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    gate: &ExecutorGate,
) -> crate::completion::CompletionHandle {
    let (outcome, completion) = machine
        .accept_input_with_completion(session_id, prompt("a run the row holds open"))
        .await
        .expect("admit the run's input");
    assert!(
        matches!(outcome, crate::accept::AcceptOutcome::Accepted { .. }),
        "{outcome:?}"
    );
    tokio::time::timeout(ROW_BOUND, gate.apply_entered.notified())
        .await
        .expect("the run reaches its executor");
    completion.expect("the prompt keeps a completion waiter")
}

/// One look at `machines` that could read them. Beside a run that is
/// starting or ending the runtime loop holds a session map for a moment,
/// and the look then answers "unreadable"; that is no look at the sessions,
/// so the row asks again, inside its bound.
async fn readable_look<K: Eq + std::hash::Hash>(
    mut look: impl FnMut() -> IdleLook<K>,
) -> std::collections::HashMap<K, SessionSample> {
    tokio::time::timeout(ROW_BOUND, async {
        loop {
            match look() {
                IdleLook::Sessions(sessions) => break sessions,
                IdleLook::Unreadable => tokio::time::sleep(Duration::from_millis(1)).await,
            }
        }
    })
    .await
    .expect("the look reads the sessions within the row's bound")
}

/// The first look that finds no run in flight anywhere.
async fn look_once_no_run_is_in_flight<K: Eq + std::hash::Hash>(
    mut look: impl FnMut() -> IdleLook<K>,
) -> std::collections::HashMap<K, SessionSample> {
    tokio::time::timeout(ROW_BOUND, async {
        loop {
            let sessions = readable_look(&mut look).await;
            if sessions.values().all(|session| !session.run_in_flight) {
                break sessions;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run ends within the row's bound")
}

/// Hands the decision one look after another, each a minute after the last
/// on the row's clock, from look number `next` on, until it answers "return
/// memory". A run's end is followed by a few more steps of its session (its
/// inputs reach their terminals), so the looks right after it can still
/// differ: the decision waits them out, as it does in a process.
async fn looks_until_memory_is_returned<K: Eq + std::hash::Hash>(
    tracker: &mut IdleTracker<K>,
    mut next: u64,
    mut look: impl FnMut() -> IdleLook<K>,
) {
    tokio::time::timeout(ROW_BOUND, async {
        loop {
            let sessions = readable_look(&mut look).await;
            if tracker.observe(IdleLook::Sessions(sessions), at(next)) == IdleDecision::ReturnMemory
            {
                break;
            }
            next += 1;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("two looks agree, and memory is returned, within the row's bound");
}

/// One machine's look as the decision takes it.
fn look_of(machine: &MeerkatMachine) -> IdleLook<SessionId> {
    match machine.idle_pass_sessions() {
        Some(pass) => IdleLook::Sessions(pass.into_iter().collect()),
        None => IdleLook::Unreadable,
    }
}

/// One readable look at one machine, by session.
async fn look_at(machine: &MeerkatMachine) -> std::collections::HashMap<SessionId, SessionSample> {
    readable_look(|| look_of(machine)).await
}

/// SAME SESSIONS, SAME GENERATIONS = IDLE. A registered session that
/// nothing touches reads the same in two looks, with no run in flight, and
/// the decision over the two looks is to return memory.
#[tokio::test]
async fn a_session_nothing_touches_reads_the_same_twice_and_is_idle() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = registered(&machine).await;
    let other = registered(&machine).await;
    let mut tracker = IdleTracker::new();

    let first = look_at(&machine).await;
    assert_eq!(first.len(), 2, "every session of the machine is in a look");
    assert!(!first[&session_id].run_in_flight, "{first:?}");
    assert_ne!(
        first[&session_id].registration, first[&other].registration,
        "two registrations of one machine never read as one"
    );
    assert_eq!(
        tracker.observe(IdleLook::Sessions(first.clone()), at(1)),
        IdleDecision::Wait
    );

    tokio::time::sleep(Duration::from_millis(200)).await;
    let second = look_at(&machine).await;
    assert_eq!(second, first, "the generations stand still");
    assert_eq!(
        tracker.observe(IdleLook::Sessions(second), at(2)),
        IdleDecision::ReturnMemory
    );
}

/// A HELD INPUT DOES NOT KEEP THE PROCESS FROM BEING IDLE. An input that is
/// admitted and that nothing takes up moves the generation when it arrives,
/// which is activity. While it stands it is no run in flight and nothing
/// moves: the next two looks agree, and memory is returned.
#[tokio::test]
async fn a_held_input_is_activity_when_it_arrives_and_idle_while_it_stands() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = registered(&machine).await;
    let mut tracker = IdleTracker::new();
    let before = look_at(&machine).await;
    assert_eq!(
        tracker.observe(IdleLook::Sessions(before.clone()), at(1)),
        IdleDecision::Wait
    );

    let (outcome, _completion) = machine
        .accept_input_with_completion(&session_id, prompt("an input nothing runs"))
        .await
        .expect("admit the input");
    assert!(
        matches!(outcome, crate::accept::AcceptOutcome::Accepted { .. }),
        "{outcome:?}"
    );
    let arrived = look_at(&machine).await;
    assert!(
        arrived[&session_id].generation > before[&session_id].generation,
        "the arrival moved the generation: {before:?} {arrived:?}"
    );
    assert!(!arrived[&session_id].run_in_flight, "{arrived:?}");
    assert_eq!(
        tracker.observe(IdleLook::Sessions(arrived.clone()), at(2)),
        IdleDecision::Wait,
        "an input arrived since the last look"
    );

    tokio::time::sleep(Duration::from_millis(200)).await;
    let standing = look_at(&machine).await;
    assert_eq!(standing, arrived, "a held input moves nothing");
    assert_eq!(
        tracker.observe(IdleLook::Sessions(standing), at(3)),
        IdleDecision::ReturnMemory,
        "the input still stands, and the process is idle"
    );
}

/// AN OPEN OPERATION DOES NOT KEEP THE PROCESS FROM BEING IDLE. Its opening
/// and its end each move the generation; while it stands open nothing
/// moves, no run is in flight, and memory is returned.
#[tokio::test]
async fn an_open_operation_is_activity_when_it_opens_and_ends_and_idle_while_it_stands() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = registered(&machine).await;
    let operations = {
        let sessions = machine.sessions.read().await;
        let entry = sessions.get(&session_id).expect("registered session entry");
        Arc::clone(&entry.ops_lifecycle)
    };
    let mut tracker = IdleTracker::new();
    let before = look_at(&machine).await;
    assert_eq!(
        tracker.observe(IdleLook::Sessions(before.clone()), at(1)),
        IdleDecision::Wait
    );

    let spec = OperationSpec {
        id: OperationId::new(),
        kind: OperationKind::BackgroundToolOp,
        owner_session_id: session_id.clone(),
        display_name: "a row's operation".into(),
        source_label: "test".into(),
        operation_source: None,
        child_session_id: None,
        expect_peer_channel: false,
    };
    let operation_id = spec.id.clone();
    operations
        .register_operation(spec)
        .expect("register the operation");
    operations
        .provisioning_succeeded(&operation_id)
        .expect("the operation runs");
    let open = look_at(&machine).await;
    assert!(
        open[&session_id].generation > before[&session_id].generation,
        "the opening moved the generation: {before:?} {open:?}"
    );
    assert!(!open[&session_id].run_in_flight, "{open:?}");
    assert_eq!(
        tracker.observe(IdleLook::Sessions(open.clone()), at(2)),
        IdleDecision::Wait,
        "an operation opened since the last look"
    );

    tokio::time::sleep(Duration::from_millis(200)).await;
    let standing = look_at(&machine).await;
    assert_eq!(standing, open, "an open operation moves nothing");
    assert_eq!(
        tracker.observe(IdleLook::Sessions(standing.clone()), at(3)),
        IdleDecision::ReturnMemory,
        "the operation is still open, and the process is idle"
    );

    operations
        .fail_operation(&operation_id, "the row ends it".to_string())
        .expect("the operation ends");
    let ended = look_at(&machine).await;
    assert!(
        ended[&session_id].generation > standing[&session_id].generation,
        "the end moved the generation: {standing:?} {ended:?}"
    );
    assert_eq!(
        tracker.observe(IdleLook::Sessions(ended), at(4)),
        IdleDecision::Wait,
        "the operation ended since the last look"
    );
}

/// A RUN IN FLIGHT IS NOT IDLE, HOWEVER LONG IT STANDS. A run that stands
/// inside its executor moves nothing, so two looks at it agree, and still
/// the decision is to wait. Once the run has ended the session reads
/// another generation, and the two looks after that are idle.
#[tokio::test]
async fn a_run_in_flight_is_not_idle_though_nothing_moves_while_it_stands() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, gate) = registered_with_gated_runs(&machine).await;
    let before = look_once_no_run_is_in_flight(|| look_of(&machine)).await;
    let mut tracker = IdleTracker::new();
    let completion = run_held_open(&machine, &session_id, &gate).await;

    let first = look_at(&machine).await;
    assert!(first[&session_id].run_in_flight, "{first:?}");
    assert!(
        first[&session_id].generation > before[&session_id].generation,
        "{before:?} {first:?}"
    );
    assert_eq!(
        tracker.observe(IdleLook::Sessions(first.clone()), at(1)),
        IdleDecision::Wait
    );
    for look in 2..=4 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let again = look_at(&machine).await;
        assert_eq!(again, first, "a run that stands moves nothing");
        assert_eq!(
            tracker.observe(IdleLook::Sessions(again), at(look)),
            IdleDecision::Wait,
            "the same sessions and generations, and a run in flight (look {look})"
        );
    }

    gate.release_apply.notify_one();
    let _ended = tokio::time::timeout(ROW_BOUND, completion.try_wait())
        .await
        .expect("the run ends");
    let ended = look_once_no_run_is_in_flight(|| look_of(&machine)).await;
    assert!(
        ended[&session_id].generation > first[&session_id].generation,
        "the run's end moved the generation: {first:?} {ended:?}"
    );
    assert_eq!(
        tracker.observe(IdleLook::Sessions(ended), at(5)),
        IdleDecision::Wait,
        "the run ended since the last look"
    );
    looks_until_memory_is_returned(&mut tracker, 6, || look_of(&machine)).await;
}

/// WITH TWO MACHINES THE RETURN WAITS FOR BOTH. One look covers the
/// sessions of every machine: while a session of the second machine has a
/// run in flight nothing is returned, although the first machine is idle
/// all along; when that run has ended, the two looks after it are idle.
#[tokio::test]
async fn with_two_machines_the_return_waits_for_both() {
    let first = Arc::new(MeerkatMachine::ephemeral());
    let second = Arc::new(MeerkatMachine::ephemeral());
    let idle_session = registered(&first).await;
    let (busy_session, gate) = registered_with_gated_runs(&second).await;
    let machines = [(*first).clone(), (*second).clone()];
    let mut tracker = IdleTracker::new();
    let completion = run_held_open(&second, &busy_session, &gate).await;

    let mut last = None;
    for look in 1..=3 {
        let sessions = readable_look(|| idle_look_over(&machines)).await;
        assert_eq!(sessions.len(), 2, "both machines' sessions: {sessions:?}");
        let run_in_flight = |session_id: &SessionId| {
            sessions
                .iter()
                .find_map(|(key, sample)| {
                    (&key.session_id == session_id).then_some(sample.run_in_flight)
                })
                .expect("the look names the session")
        };
        assert!(!run_in_flight(&idle_session));
        assert!(run_in_flight(&busy_session));
        if let Some(last) = &last {
            assert_eq!(&sessions, last, "nothing moves on either machine");
        }
        assert_eq!(
            tracker.observe(IdleLook::Sessions(sessions.clone()), at(look)),
            IdleDecision::Wait,
            "the second machine is at work (look {look})"
        );
        last = Some(sessions);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    gate.release_apply.notify_one();
    let _ended = tokio::time::timeout(ROW_BOUND, completion.try_wait())
        .await
        .expect("the run ends");
    let ended = look_once_no_run_is_in_flight(|| idle_look_over(&machines)).await;
    assert_eq!(
        tracker.observe(IdleLook::Sessions(ended), at(4)),
        IdleDecision::Wait,
        "the run ended since the last look"
    );
    looks_until_memory_is_returned(&mut tracker, 5, || idle_look_over(&machines)).await;
}

/// THE PASS WAITS FOR NOTHING. It is a plain function, and a session map
/// that is held for writing (a registration, an executor claim) answers "not
/// readable" at once: the decision takes that as activity.
#[tokio::test]
async fn a_pass_does_not_wait_for_a_held_session_map() {
    // A plain `fn`: this coercion does not compile for an async fn's future.
    let pass: fn(&MeerkatMachine) -> Option<Vec<(SessionId, SessionSample)>> =
        MeerkatMachine::idle_pass_sessions;
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = registered(&machine).await;

    let held = machine.sessions.write().await;
    assert_eq!(pass(&machine), None);
    assert_eq!(
        idle_look_over(std::slice::from_ref(&*machine)),
        IdleLook::Unreadable,
        "one machine that cannot be read makes the look unreadable"
    );
    drop(held);
    let readable = pass(&machine).expect("the map is free again");
    assert_eq!(readable.len(), 1);
    assert_eq!(readable[0].0, session_id);
}

/// A MACHINE THAT WAS ONLY BUILT IS ITS BUILDER'S ALONE. A machine of
/// either kind is not on the process's list before it has a registration,
/// and nothing else holds its shared state, weakly or strongly: the
/// installation of a work authorization host, which takes that state
/// exclusively, still finds it free.
#[tokio::test]
async fn a_machine_that_was_only_built_is_not_listed_and_is_its_builders_alone() {
    let ephemeral = MeerkatMachine::ephemeral();
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let persistent = MeerkatMachine::persistent(store, blob_store).expect("persistent runtime");

    for mut machine in [ephemeral, persistent] {
        assert!(
            !is_listed(Arc::as_ptr(&machine.shared)),
            "not listed when it is only built"
        );
        assert!(
            Arc::get_mut(&mut machine.shared).is_some(),
            "its shared state can be taken exclusively"
        );
    }
}

/// THE PROCESS'S LIST. A machine joins the list at its first registration
/// of a session, once however many registrations follow, and stays on it
/// until its last handle is dropped: a clone keeps it there, and the list
/// keeps no machine alive.
#[tokio::test]
async fn a_machine_is_listed_from_its_first_registration_until_its_last_handle_is_dropped() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    // The weak handle keeps the machine's address from being given to
    // another machine after this one is dropped.
    let address = Arc::downgrade(&machine.shared);
    assert!(!is_listed(address.as_ptr()), "not listed when built");

    registered(&machine).await;
    assert_eq!(
        listed_times(address.as_ptr()),
        1,
        "listed at its first registration"
    );
    registered(&machine).await;
    assert_eq!(
        listed_times(address.as_ptr()),
        1,
        "a second registration lists it no second time"
    );

    let clone = (*machine).clone();
    drop(machine);
    assert!(is_listed(address.as_ptr()), "a clone keeps it listed");
    drop(clone);
    tokio::time::timeout(ROW_BOUND, async {
        while is_listed(address.as_ptr()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the last handle's drop takes the machine off the list");
    assert_eq!(address.strong_count(), 0, "the list kept no machine alive");
}

/// ONLY A MACHINE'S FIRST REGISTRATION TAKES THE LIST'S LOCK. That lock is
/// the one lock every machine of a process shares, so a registration must
/// not queue on it. A machine that was only built has taken it never; its
/// first registration takes it once; no registration after that takes it,
/// of a plain session or of one with a runtime loop.
#[tokio::test]
async fn only_a_machines_first_registration_takes_the_lists_lock() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let takes = || machine.shared.idle_pass_membership.list_lock_takes();
    assert_eq!(takes(), 0, "a machine that was only built took no lock");

    registered(&machine).await;
    assert_eq!(takes(), 1, "the first registration joins the list");
    for _ in 0..8 {
        registered(&machine).await;
    }
    registered_with_gated_runs(&machine).await;
    assert_eq!(takes(), 1, "no later registration takes the list's lock");
    assert_eq!(listed_times(Arc::as_ptr(&machine.shared)), 1);
}

/// REGISTRATIONS THAT RACE TO BE THE FIRST TAKE THE LIST'S LOCK ONCE. Many
/// sessions registered at once on a machine that had none: one of them
/// joins the list, and the machine is on it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn registrations_that_race_to_be_the_first_take_the_lists_lock_once() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let start = Arc::new(tokio::sync::Barrier::new(32));
    let mut racers = tokio::task::JoinSet::new();
    for _ in 0..32 {
        let machine = Arc::clone(&machine);
        let start = Arc::clone(&start);
        racers.spawn(async move {
            start.wait().await;
            registered(&machine).await;
        });
    }
    tokio::time::timeout(ROW_BOUND, async {
        while let Some(joined) = racers.join_next().await {
            joined.expect("a registration that raced");
        }
    })
    .await
    .expect("every registration ends within the row's bound");

    assert_eq!(machine.shared.idle_pass_membership.list_lock_takes(), 1);
    assert_eq!(listed_times(Arc::as_ptr(&machine.shared)), 1);
    assert_eq!(look_at(&machine).await.len(), 32);
}

/// A MACHINE WITH A WORK AUTHORIZATION HOST REGISTERS AND IS READ LIKE ANY
/// OTHER. The installation of that host takes the machine's shared state
/// exclusively, so it must find no handle of the list on it: the machine
/// joins the list at its first registration, after the installation, and a
/// look reads its session.
#[tokio::test]
async fn a_machine_with_a_work_authorization_host_registers_and_is_read() {
    let machine = MeerkatMachine::ephemeral();
    let host = Arc::new(crate::input_authority::tests::TestIngress::isolated(
        machine.generated_auth_lease_handle(),
    ));
    let machine = Arc::new(
        machine
            .with_native_work_authorization_host(host)
            .expect("a machine that was only built takes a work authorization host"),
    );
    assert!(
        !is_listed(Arc::as_ptr(&machine.shared)),
        "not listed when it is only built"
    );

    let session_id = registered(&machine).await;
    assert_eq!(
        listed_times(Arc::as_ptr(&machine.shared)),
        1,
        "listed at its first registration"
    );
    let sessions = look_at(&machine).await;
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert!(!sessions[&session_id].run_in_flight, "{sessions:?}");

    let named = readable_look(process_idle_look).await;
    assert!(
        named.keys().any(|key| key.session_id == session_id
            && key.machine == Arc::as_ptr(&machine.shared).addr()),
        "the process's look names the governed machine's session"
    );
}

/// ONE LOOK FOR THE PROCESS. The process's look names the sessions of every
/// machine that lives, each under its own machine, and no session of a
/// machine that is gone.
#[tokio::test]
async fn the_process_look_names_the_sessions_of_every_living_machine() {
    let first = Arc::new(MeerkatMachine::ephemeral());
    let second = Arc::new(MeerkatMachine::ephemeral());
    let first_session = registered(&first).await;
    let second_session = registered(&second).await;

    // Other machines of this process (other rows, when rows share one
    // process) can hold a lock for a moment: the row asks again.
    let sessions = readable_look(process_idle_look).await;
    let machine_of = |session_id: &SessionId| {
        let mut machines = sessions
            .keys()
            .filter(|key| &key.session_id == session_id)
            .map(|key| key.machine);
        let machine = machines.next().expect("the look names the session");
        assert_eq!(machines.next(), None, "a session is named once");
        machine
    };
    assert_eq!(
        machine_of(&first_session),
        Arc::as_ptr(&first.shared).addr()
    );
    assert_eq!(
        machine_of(&second_session),
        Arc::as_ptr(&second.shared).addr()
    );

    drop(second);
    let later = readable_look(process_idle_look).await;
    assert!(
        later.keys().all(|key| key.session_id != second_session),
        "the dropped machine's session is no longer named"
    );
    assert!(later.keys().any(|key| key.session_id == first_session));
}
