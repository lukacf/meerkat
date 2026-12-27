//! Rows of a session's quiescence evidence: the forward-only counter that
//! moves at the write doors of the session authority, and the non-waiting
//! read [`MeerkatMachine::session_quiescence`].
//!
//! The counter rows name the place they reach (S1 to S15 and R1 to R5 are
//! the shell sites of the design's list). A row that reaches a door through
//! a refused apply still counts: the door bumps whatever the machine answers.
#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

use super::*;
use std::time::Duration;

use meerkat_core::agent::{CommsCapabilityError, CommsRuntime};
use meerkat_core::lifecycle::RunId;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::run_receipt::RunBoundaryReceiptDraft;
use meerkat_core::ops::OperationId;
use meerkat_core::ops_lifecycle::{OperationKind, OperationSpec, OpsLifecycleRegistry};
use tokio::sync::Notify;

use crate::session_quiescence::{
    SessionQuiescence, SessionQuiescenceCounter, SessionQuiescenceRead,
    SessionQuiescenceUnavailable,
};

/// How long a row waits for something that must happen.
const ROW_BOUND: Duration = Duration::from_secs(10);
/// How long the idle row holds a registered, idle session.
const IDLE_HOLD: Duration = Duration::from_millis(750);

/// A comms runtime with an inbox that stays empty.
struct QuietComms {
    notify: Arc<Notify>,
}

#[async_trait::async_trait]
impl CommsRuntime for QuietComms {
    fn inbox_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.notify)
    }

    async fn claim_classified_inbox_interaction(
        &self,
    ) -> Result<Option<meerkat_core::interaction::PeerIngressQueueClaim>, CommsCapabilityError>
    {
        Ok(None)
    }
}

fn quiet_comms() -> Arc<dyn CommsRuntime> {
    Arc::new(QuietComms {
        notify: Arc::new(Notify::new()),
    })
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

/// A registered session with a persistent drain task over `comms`.
async fn registered_with_drain(
    machine: &Arc<MeerkatMachine>,
) -> (SessionId, Arc<dyn CommsRuntime>) {
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register the session");
    let comms = attach_drain(machine, &session_id).await;
    (session_id, comms)
}

async fn attach_drain(
    machine: &Arc<MeerkatMachine>,
    session_id: &SessionId,
) -> Arc<dyn CommsRuntime> {
    let comms = quiet_comms();
    let spawned = machine
        .maybe_spawn_comms_drain(session_id, true, Some(Arc::clone(&comms)))
        .await
        .expect("spawn the session's drain");
    assert!(spawned, "the registered session gets a drain task");
    comms
}

fn registered(read: SessionQuiescenceRead) -> SessionQuiescence {
    match read {
        SessionQuiescenceRead::Registered(quiescence) => quiescence,
        other => panic!("expected a registered session's evidence, got {other:?}"),
    }
}

/// The session's evidence for a row that polls. The read never waits:
/// beside a run that is starting or ending the runtime loop holds the
/// session map or the operations registry for a moment, and the read then
/// answers a typed `Unavailable` (`SessionMapBusy`, `OperationsRegistryBusy`).
/// That is no evidence of the session, so a row that polls there asks
/// again, inside the row's bound. Every other answer that is not a
/// registered session's evidence still fails the row.
async fn registered_when_readable(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    comms: &Arc<dyn CommsRuntime>,
) -> SessionQuiescence {
    tokio::time::timeout(ROW_BOUND, async {
        loop {
            match machine.session_quiescence(session_id, comms) {
                SessionQuiescenceRead::Unavailable(
                    SessionQuiescenceUnavailable::SessionMapBusy
                    | SessionQuiescenceUnavailable::OperationsRegistryBusy,
                ) => tokio::time::sleep(Duration::from_millis(1)).await,
                read => break registered(read),
            }
        }
    })
    .await
    .expect("the read answers within the row's bound")
}

struct EntryParts {
    driver: SharedDriver,
    authority: Arc<std::sync::Mutex<dsl::MeerkatMachineAuthority>>,
    counter: SessionQuiescenceCounter,
    ops: Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>,
    health: Option<DurabilityHealthHandle>,
}

async fn entry_parts(machine: &MeerkatMachine, session_id: &SessionId) -> EntryParts {
    let sessions = machine.sessions.read().await;
    let entry = sessions.get(session_id).expect("registered session entry");
    EntryParts {
        driver: Arc::clone(&entry.driver),
        authority: Arc::clone(&entry.dsl_authority),
        counter: entry.quiescence.clone(),
        ops: Arc::clone(&entry.ops_lifecycle),
        health: entry.durability_health.clone(),
    }
}

/// An input that changes nothing and that every door accepts on a registered
/// session: a pure classification.
fn inert_input() -> dsl::MeerkatMachineInput {
    dsl::MeerkatMachineInput::ClassifyTurnTerminality {}
}

// ---------------------------------------------------------------------------
// The read
// ---------------------------------------------------------------------------

#[tokio::test]
async fn session_quiescence_answers_not_registered_for_an_unknown_session() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    assert_eq!(
        machine.session_quiescence(&SessionId::new(), &quiet_comms()),
        SessionQuiescenceRead::NotRegistered
    );
}

#[tokio::test]
async fn session_quiescence_is_unavailable_while_the_session_map_is_write_held() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let held = machine.sessions.write().await;
    assert_eq!(
        machine.session_quiescence(&session_id, &comms),
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::SessionMapBusy),
        "the read does not wait for the map: a miss is unavailable, never not-registered"
    );
    drop(held);
    assert!(registered(machine.session_quiescence(&session_id, &comms)).is_quiet());
}

/// A row that polls the read beside a run that is ending can fall inside a
/// write hold of the session map by the runtime loop. The read does not
/// wait, so it answers the typed busy; that is no evidence of the session
/// and no defect of the read. The rows' polling helper asks again until the
/// hold is gone, inside the row's bound.
#[tokio::test]
async fn a_poll_inside_a_write_hold_of_the_session_map_asks_again() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let hold = async {
        let held = machine.sessions.write().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        drop(held);
    };
    let poll = async {
        // The hold is taken before this side reads.
        tokio::task::yield_now().await;
        assert_eq!(
            machine.session_quiescence(&session_id, &comms),
            SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::SessionMapBusy),
            "the map is write-held while the row polls"
        );
        registered_when_readable(&machine, &session_id, &comms).await
    };
    let ((), read) = tokio::join!(hold, poll);
    assert!(read.is_quiet(), "{read:#?}");
}

/// The same for the operations registry, whose lock a writer holds while
/// it applies or commits a transition: the read answers the typed busy,
/// and the rows' polling helper asks again until the hold is gone.
#[tokio::test]
async fn a_poll_inside_a_write_hold_of_the_operations_registry_asks_again() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let held = Arc::new(AtomicBool::new(false));
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    // Another thread holds the registry's lock until the row lets it go.
    let hold = {
        let ops = Arc::clone(&parts.ops);
        let held = Arc::clone(&held);
        tokio::task::spawn_blocking(move || {
            ops.with_write_lock_held_for_test(|| {
                held.store(true, Ordering::SeqCst);
                let _ = release_rx.recv();
            });
        })
    };
    tokio::time::timeout(ROW_BOUND, async {
        while !held.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the registry's lock is write-held");
    assert_eq!(
        machine.session_quiescence(&session_id, &comms),
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::OperationsRegistryBusy),
        "the registry is write-held while the row polls"
    );
    // The helper's first read falls inside the hold; the hold ends later.
    let poll = registered_when_readable(&machine, &session_id, &comms);
    let release = async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let _ = release_tx.send(());
    };
    let (read, ()) = tokio::join!(poll, release);
    hold.await.expect("the hold has ended");
    assert!(read.is_quiet(), "{read:#?}");
}

#[tokio::test]
async fn session_quiescence_is_unavailable_while_the_operations_registry_is_write_held() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let read = parts
        .ops
        .with_write_lock_held_for_test(|| machine.session_quiescence(&session_id, &comms));
    assert_eq!(
        read,
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::OperationsRegistryBusy)
    );
    assert!(registered(machine.session_quiescence(&session_id, &comms)).is_quiet());
}

/// Hold the write lock of `ops` on a thread of its own until `release`
/// yields (or its sender is gone), and answer once the lock is held.
fn hold_registry_for_writing(
    ops: &Arc<crate::ops_lifecycle::RuntimeOpsLifecycleRegistry>,
    release: std::sync::mpsc::Receiver<()>,
) -> std::thread::JoinHandle<()> {
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let ops = Arc::clone(ops);
    let hold = std::thread::spawn(move || {
        ops.with_write_lock_held_for_test(|| {
            let _ = held_tx.send(());
            let _ = release.recv();
        });
    });
    held_rx
        .recv_timeout(ROW_BOUND)
        .expect("the registry's lock is write-held");
    hold
}

/// A WRITE HOLD OF THE OPERATIONS REGISTRY THAT OUTLASTS THE WAITING
/// READ'S WAIT ANSWERS BUSY AT THE BOUND. The registry is held for writing
/// for the whole read: the read waits its bound out, answers the typed
/// busy then, and does not wait much longer. The plain read, asked inside
/// the same hold, answers the busy at once.
#[tokio::test]
async fn a_write_hold_of_the_operations_registry_past_the_wait_answers_busy_at_the_bound() {
    let bound = quiescence_read::OPERATIONS_REGISTRY_READ_WAIT;
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let hold = hold_registry_for_writing(&parts.ops, release_rx);

    let started = std::time::Instant::now();
    let plain = machine.session_quiescence(&session_id, &comms);
    let plain_took = started.elapsed();
    let started = std::time::Instant::now();
    let read = machine
        .session_quiescence_waiting(&session_id, &comms)
        .await;
    let waited = started.elapsed();
    let _ = release_tx.send(());
    hold.join().expect("the hold has ended");
    eprintln!(
        "ROW under a write hold that outlasts a wait of {bound:?}: the plain read answered after {plain_took:?}, the waiting read after {waited:?}"
    );
    let busy =
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::OperationsRegistryBusy);
    assert_eq!(plain, busy);
    assert!(plain_took < bound, "the plain read waited {plain_took:?}");
    assert_eq!(read, busy);
    assert!(
        waited >= bound,
        "the waiting read answered after {waited:?}, before its bound"
    );
    assert!(
        waited < bound * 5,
        "the waiting read answered after {waited:?}, far past its bound"
    );
    assert!(registered(machine.session_quiescence(&session_id, &comms)).is_quiet());
}

/// A WRITE HOLD OF THE OPERATIONS REGISTRY SHORTER THAN THE WAITING READ'S
/// WAIT IS WAITED OUT. Another thread holds the registry for writing, as a
/// writer does while it applies or commits a transition, from before the
/// read starts until a tenth of the read's wait after it. The read answers
/// the session's own word, and it answers it after the hold.
#[tokio::test]
async fn a_write_hold_of_the_operations_registry_shorter_than_the_wait_is_waited_out() {
    let bound = quiescence_read::OPERATIONS_REGISTRY_READ_WAIT;
    let hold_after_the_read_starts = bound / 10;
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let hold = hold_registry_for_writing(&parts.ops, release_rx);
    // The hold ends a tenth of the wait after the read has started.
    let release = std::thread::spawn(move || {
        std::thread::sleep(hold_after_the_read_starts);
        let _ = release_tx.send(());
    });

    let started = std::time::Instant::now();
    let read = machine
        .session_quiescence_waiting(&session_id, &comms)
        .await;
    let waited = started.elapsed();
    release.join().expect("the release has run");
    hold.join().expect("the hold has ended");
    eprintln!(
        "ROW a waiting read that starts inside a write hold of {hold_after_the_read_starts:?} more, wait {bound:?}: answered after {waited:?}"
    );
    assert!(registered(read).is_quiet());
    assert!(
        waited >= hold_after_the_read_starts / 2,
        "the read answered after {waited:?}: it did not start inside the hold"
    );
}

#[tokio::test]
async fn session_quiescence_is_unavailable_unless_the_drain_slot_holds_the_callers_comms_runtime() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    machine
        .register_session(session_id.clone())
        .await
        .expect("register the session");
    let mismatch =
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::DrainRuntimeMismatch);
    assert_eq!(
        machine.session_quiescence(&session_id, &quiet_comms()),
        mismatch,
        "a session with no drain task has no marker for any inbox"
    );
    let comms = attach_drain(&machine, &session_id).await;
    assert_eq!(
        machine.session_quiescence(&session_id, &quiet_comms()),
        mismatch,
        "another comms runtime is not the one the slot's drain serves"
    );
    assert!(registered(machine.session_quiescence(&session_id, &comms)).is_quiet());
}

/// D1(6): a registered, idle session held for a period shows the counter
/// unmoved. The session has a runtime loop and a persistent drain task, the
/// two things that could tick.
#[tokio::test]
async fn an_idle_registered_session_reads_quiet_and_its_generation_does_not_move() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let session_id = SessionId::new();
    let gate = Arc::new(ExecutorGate {
        apply_entered: Notify::new(),
        release_apply: Notify::new(),
    });
    machine
        .register_session_with_executor(session_id.clone(), Box::new(GatedExecutor { gate }))
        .await
        .expect("register a session with a runtime loop");
    let comms = attach_drain(&machine, &session_id).await;
    // Let the freshly spawned loop and drain reach their idle waits.
    tokio::time::sleep(Duration::from_millis(100)).await;

    let first = registered(machine.session_quiescence(&session_id, &comms));
    assert!(first.is_quiet(), "{first:#?}");
    assert_eq!(
        (
            first.active_inputs,
            first.run_in_flight,
            first.live_channel_open,
            first.operations_open,
            first.drain_item_in_hand,
            first.degraded
        ),
        (0, false, false, 0, false, false)
    );

    tokio::time::sleep(IDLE_HOLD).await;

    let second = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(
        second, first,
        "an idle session's evidence, its generation included, stands still"
    );
    assert_eq!(
        Some(&second.registration),
        machine
            .current_session_registration_witness(&session_id)
            .await
            .as_ref(),
        "the read carries the registration witness the existing read answers"
    );
}

/// A whole run through the runtime loop: the admission (the driver's apply
/// with effects, the line of S9), the run's begin (S2), its turn start (S8,
/// runtime_loop.rs `prepare_turn_state_for_primitive`) and its return (S5)
/// each move the generation, and the read is not quiet from the admission to
/// the return. S8 and S9 each have a row of their own with an exact count:
/// `the_quiescence_counter_moves_at_s8_the_turn_start` (runtime_loop.rs) and
/// `the_counter_moves_at_s9_the_drivers_apply_with_effects`.
#[tokio::test]
async fn a_run_reads_not_quiet_and_moves_the_generation_until_it_has_ended() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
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
    let comms = attach_drain(&machine, &session_id).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let before = registered(machine.session_quiescence(&session_id, &comms));
    assert!(before.is_quiet(), "{before:#?}");

    let (outcome, completion) = machine
        .accept_input_with_completion(&session_id, prompt("a run the row holds open"))
        .await
        .expect("admit the run's input");
    assert!(
        matches!(outcome, crate::accept::AcceptOutcome::Accepted { .. }),
        "{outcome:?}"
    );
    tokio::time::timeout(ROW_BOUND, gate.apply_entered.notified())
        .await
        .expect("the run reaches its executor");

    let during = registered(machine.session_quiescence(&session_id, &comms));
    assert!(during.run_in_flight, "the run is current: {during:#?}");
    assert!(
        during.active_inputs >= 1,
        "its input is active: {during:#?}"
    );
    assert!(!during.is_quiet());
    assert!(
        during.generation >= before.generation + 3,
        "the admission (S9), the begin (S2) and the turn start (S8) each bumped: \
         {before:#?} {during:#?}"
    );
    assert_eq!(during.registration, before.registration);

    gate.release_apply.notify_one();
    let completion = completion.expect("the prompt keeps a completion waiter");
    let _ended = tokio::time::timeout(ROW_BOUND, completion.try_wait())
        .await
        .expect("the run ends");
    let after = tokio::time::timeout(ROW_BOUND, async {
        loop {
            let read = registered_when_readable(&machine, &session_id, &comms).await;
            if read.is_quiet() {
                break read;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the session reads quiet again once the run has ended");
    assert!(
        after.generation > during.generation,
        "the run's return (S5) and its inputs' terminals bumped: {during:#?} {after:#?}"
    );
}

/// The line of S9 (driver/ephemeral.rs `dsl_apply_effects`) as the admission
/// passes it. An input queued on a session with no runtime loop stays active.
#[tokio::test]
async fn a_queued_input_reads_active_and_its_admission_moves_the_generation() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let before = registered(machine.session_quiescence(&session_id, &comms));
    assert!(before.is_quiet(), "{before:#?}");

    let (outcome, _completion) = machine
        .accept_input_with_completion(&session_id, prompt("an input nothing runs"))
        .await
        .expect("admit the input");
    assert!(
        matches!(outcome, crate::accept::AcceptOutcome::Accepted { .. }),
        "{outcome:?}"
    );

    let after = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(after.active_inputs, 1, "{after:#?}");
    assert!(!after.run_in_flight, "{after:#?}");
    assert!(!after.is_quiet());
    assert!(
        after.generation > before.generation,
        "S9, the admission's apply (driver/ephemeral.rs dsl_apply_effects), bumped"
    );
}

/// The operations registry's applies: an open operation reads open, and
/// each change of the registry's authority bumps twice.
#[tokio::test]
async fn an_open_operation_reads_open_and_each_registry_change_bumps_twice() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let before = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(before.operations_open, 0);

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
    parts
        .ops
        .register_operation(spec)
        .expect("register the operation");

    let open = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(open.operations_open, 1, "{open:#?}");
    assert!(!open.is_quiet());
    let moved = open.generation - before.generation;
    assert!(
        moved >= 2 && moved.is_multiple_of(2),
        "each registry apply bumps before and after (ops_lifecycle.rs dsl_apply_raw, \
         dsl_apply_with_effects): moved by {moved}"
    );

    parts
        .ops
        .provisioning_succeeded(&operation_id)
        .expect("the operation runs");
    let running = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(running.operations_open, 1, "a running operation is open");
    parts
        .ops
        .fail_operation(&operation_id, "the row ends it".to_string())
        .expect("the operation ends");
    let ended = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(ended.operations_open, 0, "{ended:#?}");
    assert!(ended.is_quiet());
    assert!(ended.generation > running.generation && running.generation > open.generation);
    assert!(
        (ended.generation - before.generation).is_multiple_of(2),
        "every registry bump comes in a pair"
    );
}

/// The read is a plain function, and it answers while the driver's lock is
/// held: it never takes that lock, which is held across store awaits.
#[tokio::test]
async fn session_quiescence_never_awaits_and_never_takes_the_drivers_lock() {
    // A plain `fn`: this coercion does not compile for an async fn's future.
    let read: fn(&MeerkatMachine, &SessionId, &Arc<dyn CommsRuntime>) -> SessionQuiescenceRead =
        MeerkatMachine::session_quiescence;

    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let held_driver = parts.driver.lock().await;
    let answered = registered(read(&machine, &session_id, &comms));
    assert!(answered.is_quiet(), "{answered:#?}");
    drop(held_driver);
}

#[tokio::test]
async fn a_session_with_degraded_durability_reads_degraded() {
    let store: Arc<dyn crate::store::RuntimeStore> =
        Arc::new(crate::store::InMemoryRuntimeStore::new());
    let blob_store: Arc<dyn meerkat_core::BlobStore> =
        Arc::new(meerkat_store::MemoryBlobStore::new());
    let machine =
        Arc::new(MeerkatMachine::persistent(store, blob_store).expect("persistent runtime"));
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let before = registered(machine.session_quiescence(&session_id, &comms));
    assert!(!before.degraded && before.is_quiet(), "{before:#?}");

    let health = parts
        .health
        .expect("a persistent session has a durability health");
    assert!(health.mark_reload_required("quiescence_row", "the row degrades the session"));

    let after = registered(machine.session_quiescence(&session_id, &comms));
    assert!(after.degraded, "{after:#?}");
    assert!(!after.is_quiet());
}

/// J2: an entry that has a phase and whose terminality cannot be asked is
/// not counted active; the read says so instead of answering.
#[tokio::test]
async fn an_input_phase_the_authority_cannot_classify_makes_the_read_unavailable() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    {
        let mut authority = parts
            .authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state = authority.state().clone();
        state
            .input_phases
            .insert("not-an-input-id".to_string(), dsl::InputPhase::Consumed);
        *authority = dsl::MeerkatMachineAuthority::recover_from_state(state)
            .expect("a stray terminal phase satisfies the generated invariants");
    }
    assert_eq!(
        machine.session_quiescence(&session_id, &comms),
        SessionQuiescenceRead::Unavailable(SessionQuiescenceUnavailable::InputTerminalityRefused {
            input_id: "not-an-input-id".to_string(),
        })
    );
}

#[tokio::test]
async fn an_open_live_channel_reads_open() {
    const CHANNEL: &str = "channel-quiescence-read";
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    {
        // Open the channel the way the live open commits it (see
        // `live_channel_active_read_tests`).
        let mut authority = parts
            .authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state = authority.state().clone();
        let session = session_id.to_string();
        state.active_runtime_id = Some(
            state
                .active_runtime_id
                .clone()
                .unwrap_or_else(|| dsl::AgentRuntimeId("runtime-quiescence-read".to_string())),
        );
        state.active_fence_token = Some(state.active_fence_token.unwrap_or(dsl::FenceToken(1)));
        state.active_runtime_generation = Some(
            state
                .active_runtime_generation
                .unwrap_or(dsl::Generation(1)),
        );
        state
            .live_active_channel_by_session
            .insert(session.clone(), CHANNEL.to_string());
        state
            .live_channel_session_by_channel
            .insert(CHANNEL.to_string(), session);
        state.live_channel_identity_by_channel.insert(
            CHANNEL.to_string(),
            dsl::SessionLlmIdentity {
                model: "experimental-live".to_string(),
                provider: dsl::Provider::OpenAI,
                self_hosted_server_id: None,
                provider_params_repr: None,
                auth_binding: None,
            },
        );
        *authority = dsl::MeerkatMachineAuthority::recover_from_state(state)
            .expect("an opened live channel satisfies the generated invariants");
    }
    let read = registered(machine.session_quiescence(&session_id, &comms));
    assert!(read.live_channel_open, "{read:#?}");
    assert!(!read.is_quiet());
    assert_eq!(
        read.live_channel_open,
        machine.session_live_channel_active(&session_id).await,
        "the same machine fact the existing read answers from"
    );
}

// ---------------------------------------------------------------------------
// The counter, place by place
// ---------------------------------------------------------------------------

/// S2 (driver.rs `machine_begin_run`, Prepare), S4 (`machine_suspend_run_for_stop`)
/// and S5 (`machine_apply_run_return_projection`), called as the runtime loop
/// calls them, each under the driver's hold.
#[tokio::test]
async fn the_counter_moves_at_s2_prepare_s4_suspend_and_s5_run_return() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let run_id = RunId::new();
    let mut driver = parts.driver.lock().await;

    let before = parts.counter.load();
    let begun = super::driver::machine_begin_run(&mut driver, run_id.clone())
        .expect("the idle session starts the run");
    assert!(matches!(begun, super::driver::BeginRunOutcome::Started));
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "S2: the Prepare apply bumps once"
    );
    let running = registered(machine.session_quiescence(&session_id, &comms));
    assert!(running.run_in_flight, "{running:#?}");
    assert_eq!(running.generation, before + 1);

    // The machine refuses this suspension (no stop requeues): the door still
    // counts.
    let suspended = super::driver::machine_suspend_run_for_stop(
        &mut driver,
        &run_id,
        false,
        dsl::RunSuspensionCause::RequeueStop,
    )
    .expect("a refused suspension is an answer");
    assert!(!suspended, "nothing asked this run to stop");
    assert_eq!(
        parts.counter.load(),
        before + 2,
        "S4: the suspend apply bumps once"
    );

    super::driver::machine_apply_run_return_projection(
        &mut driver,
        &run_id,
        super::driver::RunReturnDisposition::Rollback,
    )
    .expect("the run rolls back");
    assert_eq!(
        parts.counter.load(),
        before + 3,
        "S5: the run return apply bumps once"
    );
    drop(driver);
    let ended = registered(machine.session_quiescence(&session_id, &comms));
    assert!(!ended.run_in_flight, "{ended:#?}");
    assert_eq!(ended.generation, before + 3);
}

/// S7 (handles/mod.rs `apply_input`) and the handles' four other doors. A
/// preview applies to a local copy and does not count.
#[tokio::test]
async fn the_counter_moves_at_s7_and_at_the_handles_other_doors() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let handle = crate::handles::HandleDslAuthority::from_shared_with_runtime_gates(
        Arc::clone(&parts.authority),
        parts.counter.clone(),
        crate::handles::HandleTeardownGate::open(),
        None,
    );
    let context = "quiescence row";

    let mut expected = parts.counter.load();
    handle
        .apply_input(inert_input(), context)
        .expect("the classification applies");
    expected += 1;
    assert_eq!(parts.counter.load(), expected, "S7: apply_input bumps once");

    handle
        .apply_input_with_effects_and_sample(inert_input(), context, |_| ())
        .expect("the classification applies");
    expected += 1;
    assert_eq!(
        parts.counter.load(),
        expected,
        "apply_input_with_effects_and_sample bumps once"
    );

    let parent = handle
        .preview_input(&inert_input(), context)
        .expect("the classification previews");
    assert_eq!(
        parts.counter.load(),
        expected,
        "a preview applies to a local copy: it does not count"
    );
    handle
        .apply_previewed_input_and_sample_state(&parent, inert_input(), context, |_| ())
        .expect("the previewed classification applies");
    expected += 1;
    assert_eq!(
        parts.counter.load(),
        expected,
        "apply_previewed_input_and_sample_state bumps once"
    );

    // Whether the machine takes the signal or refuses it here, the door
    // counts.
    let _ =
        handle.apply_signal_with_effects(dsl::MeerkatMachineSignal::EnsureDrainRunning, context);
    expected += 1;
    assert_eq!(
        parts.counter.load(),
        expected,
        "apply_signal_with_effects bumps once"
    );

    let _ = handle.apply_signal_and_sample(
        dsl::MeerkatMachineSignal::EnsureDrainRunning,
        context,
        |_| (),
    );
    expected += 1;
    assert_eq!(
        parts.counter.load(),
        expected,
        "apply_signal_and_sample bumps once"
    );
}

/// A registered session retired through the staged apply, with its entry's
/// parts. The staging itself is counted once (S11).
async fn retired_session(machine: &Arc<MeerkatMachine>) -> (SessionId, EntryParts) {
    let (session_id, _comms) = registered_with_drain(machine).await;
    let parts = entry_parts(machine, &session_id).await;
    let before = parts.counter.load();
    MeerkatMachine::stage_dsl_transition_on_authority(
        &parts.authority,
        &parts.counter,
        dsl::MeerkatMachineInput::Retire {
            session_id: dsl::SessionId::from_domain(&session_id),
        },
        "quiescence row",
    )
    .expect("the idle session retires");
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "S11 through stage_dsl_transition_on_authority"
    );
    assert_eq!(phase_of(&parts), RuntimeState::Retired);
    (session_id, parts)
}

fn phase_of(parts: &EntryParts) -> RuntimeState {
    dsl_authority::runtime_phase_from_authority(
        &parts
            .authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

/// S1 (driver.rs `machine_begin_run` on a retired runtime: the
/// DrainQueuedRun signal). Accepted or refused, the door counts.
#[tokio::test]
async fn the_counter_moves_at_s1_the_retired_drain_signal() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (_session_id, parts) = retired_session(&machine).await;
    let mut driver = parts.driver.lock().await;
    let before = parts.counter.load();
    let _ = super::driver::machine_begin_run(&mut driver, RunId::new());
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "S1: the DrainQueuedRun signal bumps once"
    );
}

/// S9 (driver/ephemeral.rs `dsl_apply_effects`), by the site's own carrier:
/// the Prepare of `contract_begin_run_authority` on a runtime that is not
/// retired.
#[tokio::test]
async fn the_counter_moves_at_s9_the_drivers_apply_with_effects() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let run_id = RunId::new();
    let before = parts.counter.load();
    {
        let mut driver = parts.driver.lock().await;
        driver
            .shell_driver_mut()
            .contract_begin_run_authority(run_id)
            .expect("the idle session starts the run");
    }
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "S9: the Prepare applied through dsl_apply_effects bumps once"
    );
    let running = registered(machine.session_quiescence(&session_id, &comms));
    assert!(running.run_in_flight, "{running:#?}");
    assert_eq!(running.generation, before + 1);
}

/// S10 (driver/ephemeral.rs `contract_begin_run_authority` on a retired
/// runtime: the DrainQueuedRun signal). Accepted or refused, the door counts.
#[tokio::test]
async fn the_counter_moves_at_s10_the_contract_drain_signal() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (_session_id, parts) = retired_session(&machine).await;
    let mut driver = parts.driver.lock().await;
    let before = parts.counter.load();
    let _ = driver
        .shell_driver_mut()
        .contract_begin_run_authority(RunId::new());
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "S10: the contract DrainQueuedRun signal bumps once"
    );
}

/// S11 (dsl_effects.rs, the one apply of every staged way), reached by a
/// staged session input and by the runtime owner's staged executor exit.
#[tokio::test]
async fn the_counter_moves_at_s11_the_staged_apply() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;

    let before = parts.counter.load();
    machine
        .stage_session_dsl_input(&session_id, inert_input(), "quiescence row")
        .await
        .expect("the classification stages");
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "S11 through stage_session_dsl_transition"
    );

    {
        let sessions = machine.sessions.read().await;
        let entry = sessions.get(&session_id).expect("registered session entry");
        // Staged on behalf of the runtime owner; accepted or refused, it
        // passes the one staged apply.
        let _ = entry.stage_generated_executor_exit_observation();
    }
    assert_eq!(
        parts.counter.load(),
        before + 2,
        "S11 through the runtime owner's staged executor exit"
    );
}

/// S14 (dsl_effects.rs `apply_session_dsl_input`, which carries Reset and
/// Recycle) and, with the live feature, S13 (the typed form).
#[tokio::test]
async fn the_counter_moves_at_s14_the_session_apply_and_s13_its_typed_form() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;

    let before = parts.counter.load();
    machine
        .apply_session_dsl_input(&session_id, inert_input(), "quiescence row")
        .await
        .expect("the classification applies");
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "S14: the session apply bumps once"
    );

    #[cfg(feature = "live")]
    {
        machine
            .apply_session_dsl_input_typed(&session_id, inert_input(), "quiescence row")
            .await
            .expect("the classification applies");
        assert_eq!(
            parts.counter.load(),
            before + 2,
            "S13: the typed form bumps once"
        );
    }
}

/// S12 (dsl_effects.rs `apply_routed_session_dsl_input`, the mob seam's way
/// in, which carries Destroy).
#[tokio::test]
async fn the_counter_moves_at_s12_the_routed_apply() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let registration = machine
        .current_session_registration_witness(&session_id)
        .await
        .expect("the session is registered");

    let before = parts.counter.load();
    machine
        .apply_routed_session_dsl_input(
            &session_id,
            inert_input(),
            &registration,
            None,
            "quiescence row",
        )
        .await
        .expect("the classification applies");
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "S12: the routed apply bumps once"
    );
}

/// S15 (dsl_effects.rs `apply_dsl_transition_on_authority`, which carries
/// the runtime loop's StopRuntimeExecutor).
#[tokio::test]
async fn the_counter_moves_at_s15_the_one_shot_apply() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;

    let before = parts.counter.load();
    // Accepted or refused on this session, the door counts.
    let _ = apply_dsl_transition_on_authority(
        &parts.authority,
        &parts.counter,
        dsl::MeerkatMachineInput::StopRuntimeExecutor {
            reason: "quiescence row".to_string(),
        },
        "quiescence row",
    );
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "S15: the one-shot apply bumps once"
    );
}

/// R1 (driver/ephemeral.rs `restore_rollback_snapshot`), R2 (mod.rs
/// `restore_dsl_authority_snapshot`) and R3 (`.._if_current`).
#[tokio::test]
async fn the_counter_moves_at_r1_r2_and_r3_the_snapshot_restores() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;

    let before = parts.counter.load();
    {
        let mut driver = parts.driver.lock().await;
        let shell = driver.shell_driver_mut();
        let snapshot = shell.rollback_snapshot();
        shell.restore_rollback_snapshot(snapshot);
    }
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "R1: the rollback restore bumps once"
    );

    let snapshot = parts
        .authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .snapshot();
    machine
        .restore_session_dsl_state(&session_id, snapshot.clone())
        .await;
    assert_eq!(
        parts.counter.load(),
        before + 2,
        "R2: the session restore bumps once"
    );

    assert!(
        machine
            .restore_session_dsl_state_if_current(&session_id, snapshot.clone(), snapshot.clone())
            .await,
        "the state is the expected one"
    );
    assert_eq!(
        parts.counter.load(),
        before + 3,
        "R3: the restore of a still-current state bumps once"
    );

    // A state that moved on is not restored, and nothing is counted.
    machine
        .apply_session_dsl_input(
            &session_id,
            dsl::MeerkatMachineInput::HoldRunStarts {
                reason: dsl::RunStartHoldReason::MobStop,
            },
            "quiescence row",
        )
        .await
        .expect("hold the session's run starts");
    let after_change = parts.counter.load();
    assert!(
        !machine
            .restore_session_dsl_state_if_current(&session_id, snapshot.clone(), snapshot)
            .await,
        "the state is no longer the expected one"
    );
    assert_eq!(
        parts.counter.load(),
        after_change,
        "R3: a restore that does not happen does not count"
    );
}

// ---------------------------------------------------------------------------
// The deferred live-close settlement and the count of live opens admitted
// ---------------------------------------------------------------------------

fn dsl_live_identity() -> dsl::SessionLlmIdentity {
    dsl::SessionLlmIdentity {
        model: "experimental-live".to_string(),
        provider: dsl::Provider::OpenAI,
        self_hosted_server_id: None,
        provider_params_repr: None,
        auth_binding: None,
    }
}

/// Resolve a live open admission through the session apply, the seam the
/// shipped `resolve_live_open_admission` applies it through. Answers whether
/// the machine admitted the open.
async fn resolve_live_open(
    machine: &MeerkatMachine,
    session_id: &SessionId,
    channel: &str,
) -> bool {
    let (_, effects) = machine
        .apply_session_dsl_input(
            session_id,
            dsl::MeerkatMachineInput::ResolveLiveOpenAdmission {
                session_id: session_id.to_string(),
                channel_id: channel.to_string(),
                llm_identity: dsl_live_identity(),
                member_turn_reasoning: None,
            },
            "ResolveLiveOpenAdmission",
        )
        .await
        .expect("the machine answers the admission");
    effects.as_slice().iter().any(|effect| {
        matches!(
            effect,
            dsl::MeerkatMachineEffect::LiveOpenAdmissionResolved { admitted: true, .. }
        )
    })
}

/// Record the close of a live channel the way the close result does: the
/// machine unbinds the channel from the session.
async fn record_live_close(machine: &MeerkatMachine, session_id: &SessionId, channel: &str) {
    machine
        .apply_session_dsl_input(
            session_id,
            dsl::MeerkatMachineInput::RecordLiveCloseClosed {
                session_id: session_id.to_string(),
                channel_id: channel.to_string(),
                close_observation_sequence: 1,
            },
            "RecordLiveCloseClosed",
        )
        .await
        .expect("the machine records the close");
}

/// The count is 0 for a session that never opened a live channel, 1 after
/// one admitted open, still 1 after an open the machine refused and after
/// the close, 2 after a second open. It never makes the read not quiet. A
/// recycle of the driver inside the entry keeps it; a new entry starts at 0.
#[tokio::test]
async fn the_count_of_live_opens_admitted_only_grows_and_belongs_to_the_entry() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;

    let never = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(never.live_opens_admitted, 0, "{never:#?}");
    assert!(never.is_quiet());
    machine
        .apply_session_dsl_input(&session_id, inert_input(), "quiescence row")
        .await
        .expect("the classification applies");
    assert_eq!(
        registered(machine.session_quiescence(&session_id, &comms)).live_opens_admitted,
        0,
        "another input through the same seam is not counted"
    );

    assert!(resolve_live_open(&machine, &session_id, "channel-one").await);
    let one = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(one.live_opens_admitted, 1, "{one:#?}");
    assert!(one.live_channel_open, "{one:#?}");
    assert!(!one.is_quiet(), "the open channel, not the count, says so");
    assert!(one.generation > never.generation);

    assert!(
        !resolve_live_open(&machine, &session_id, "channel-refused").await,
        "the session already has a channel"
    );
    assert_eq!(
        registered(machine.session_quiescence(&session_id, &comms)).live_opens_admitted,
        1,
        "an open the machine refused is not counted"
    );

    record_live_close(&machine, &session_id, "channel-one").await;
    let closed = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(closed.live_opens_admitted, 1, "a close does not lower it");
    assert!(!closed.live_channel_open, "{closed:#?}");
    assert!(
        closed.is_quiet(),
        "the count is history: it does not make the read not quiet: {closed:#?}"
    );

    // A recycle of the driver inside this entry.
    let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
    crate::traits::RuntimeControlPlane::recycle(machine.as_ref(), &runtime_id)
        .await
        .expect("the idle session recycles");
    let recycled = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(
        recycled.registration, closed.registration,
        "a recycle keeps the entry"
    );
    assert_eq!(
        recycled.live_opens_admitted, 1,
        "the entry owns the count: a recycled driver does not reset it"
    );

    assert!(resolve_live_open(&machine, &session_id, "channel-two").await);
    let two = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(two.live_opens_admitted, 2, "{two:#?}");
    record_live_close(&machine, &session_id, "channel-two").await;
    assert_eq!(
        registered(machine.session_quiescence(&session_id, &comms)).live_opens_admitted,
        2
    );

    // A new entry incarnation of the same session starts at zero.
    machine
        .unregister_session(&session_id)
        .await
        .expect("unregister the session");
    assert_eq!(
        machine.session_quiescence(&session_id, &comms),
        SessionQuiescenceRead::NotRegistered
    );
    machine
        .register_session(session_id.clone())
        .await
        .expect("register the session again");
    let comms = attach_drain(&machine, &session_id).await;
    let again = registered(machine.session_quiescence(&session_id, &comms));
    assert_ne!(
        again.registration, closed.registration,
        "another entry incarnation"
    );
    assert_eq!(again.live_opens_admitted, 0, "{again:#?}");
}

/// The deferred fact reads true between a close that defers its settlement
/// and the settlement, and false after. Applied through the session apply,
/// the seam the shipped `defer_live_close_settlement` and
/// `resolve_live_close_settlement` apply through.
#[tokio::test]
async fn a_deferred_live_close_settlement_reads_deferred_until_it_is_settled() {
    const CHANNEL: &str = "channel-deferred-settlement";
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
    record_live_close(&machine, &session_id, CHANNEL).await;
    let closed = registered(machine.session_quiescence(&session_id, &comms));
    assert!(!closed.live_close_settlement_deferred, "{closed:#?}");
    assert!(closed.is_quiet(), "{closed:#?}");

    machine
        .apply_session_dsl_input(
            &session_id,
            dsl::MeerkatMachineInput::DeferLiveCloseSettlement {
                session_id: session_id.to_string(),
                channel_id: CHANNEL.to_string(),
            },
            "DeferLiveCloseSettlement",
        )
        .await
        .expect("the closed channel defers its settlement");
    let deferred = registered(machine.session_quiescence(&session_id, &comms));
    assert!(deferred.live_close_settlement_deferred, "{deferred:#?}");
    assert!(
        !deferred.live_channel_open,
        "the channel is closed: only the deferred fact shows the work"
    );
    assert!(!deferred.is_quiet());
    assert!(
        deferred.generation > closed.generation,
        "the deferral went through a counted door"
    );
    assert_eq!(deferred.live_opens_admitted, 1);

    machine
        .apply_session_dsl_input(
            &session_id,
            dsl::MeerkatMachineInput::ResolveLiveCloseSettlement {
                session_id: session_id.to_string(),
                channel_id: CHANNEL.to_string(),
            },
            "ResolveLiveCloseSettlement",
        )
        .await
        .expect("the deferred settlement is settled");
    let settled = registered(machine.session_quiescence(&session_id, &comms));
    assert!(!settled.live_close_settlement_deferred, "{settled:#?}");
    assert!(settled.is_quiet(), "{settled:#?}");
    assert!(
        settled.generation > deferred.generation,
        "the settlement went through a counted door"
    );
    assert_eq!(settled.live_opens_admitted, 1);
}

#[cfg(feature = "live")]
#[tokio::test]
async fn live_playback_owner_is_orphaned_only_outside_active_and_deferred_ownership() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _comms) = registered_with_drain(&machine).await;
    let lease = machine
        .acquire_live_open_lifecycle_lease(&session_id)
        .await
        .expect("hold the open lease");
    let channel = meerkat_live::LiveChannelId::new("playback-a");
    let other = meerkat_live::LiveChannelId::new("playback-b");
    let orphaned = || machine.live_playback_owner_is_orphaned(&lease, &channel);
    let other_orphaned = || machine.live_playback_owner_is_orphaned(&lease, &other);
    assert!(orphaned().await, "cold open after loss of the provider");

    assert!(resolve_live_open(&machine, &session_id, channel.as_str()).await);
    assert!(!orphaned().await, "the original channel is active");
    assert!(
        !other_orphaned().await,
        "any active channel prevents repair"
    );
    machine
        .__begin_live_close_replay_for_test(&session_id, channel.as_str())
        .await
        .expect("record replay without process custody");
    record_live_close(&machine, &session_id, channel.as_str()).await;
    assert!(!orphaned().await, "the unbound channel is replaying");
    assert!(!other_orphaned().await, "replay covers the session");
    machine
        .__end_live_close_replay_for_test(
            &session_id,
            channel.as_str(),
            dsl::LiveCloseReplayOutcome::Clean,
        )
        .await
        .expect("end replay");
    assert!(orphaned().await, "warm open after replay ended");

    machine
        .defer_live_close_settlement(&session_id, &channel)
        .await
        .expect("record the outstanding settlement");
    assert!(!orphaned().await, "the settlement still owns this target");
    assert!(
        other_orphaned().await,
        "deferral covers only its own channel"
    );
    machine
        .resolve_live_close_settlement(&session_id, &channel)
        .await
        .expect("resolve settlement");
    assert!(orphaned().await);
}

#[cfg(feature = "live")]
#[tokio::test]
async fn live_playback_owner_is_orphaned_requires_current_lease_and_no_process_custody() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _comms) = registered_with_drain(&machine).await;
    let lease = machine
        .acquire_live_open_lifecycle_lease(&session_id)
        .await
        .expect("hold the open lease");
    let channel = meerkat_live::LiveChannelId::new("lost-playback");
    let replacement = MeerkatMachine::ephemeral();
    let stale = || replacement.live_playback_owner_is_orphaned(&lease, &channel);
    assert!(!stale().await, "a missing registration proves nothing");
    replacement
        .register_session(session_id.clone())
        .await
        .expect("register the same session id with another lifecycle gate");
    assert!(!stale().await, "same id, different registration");

    let custody = machine.begin_live_close_replay(&session_id, &channel).await;
    assert!(!custody.is_recorded(), "no channel was ever bound");
    let orphaned = || machine.live_playback_owner_is_orphaned(&lease, &channel);
    assert!(!orphaned().await);
    custody.finish().await;
    assert!(orphaned().await);
}

/// The same two facts through the shipped methods and a live host (no
/// provider): the admission, the close result, the deferral and the
/// settlement.
#[cfg(feature = "live")]
#[tokio::test]
async fn the_shipped_live_open_close_and_settlement_methods_show_in_the_read() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let host = meerkat_live::LiveAdapterHost::new(Arc::new(meerkat_live::NoOpProjectionSink));
    let identity = meerkat_core::SessionLlmIdentity {
        model: "experimental-live".to_string(),
        provider: meerkat_core::Provider::OpenAI,
        self_hosted_server_id: None,
        provider_params: None,
        auth_binding: None,
    };
    let channel_id = meerkat_live::LiveChannelId::new("live-quiescence-read");

    // A caller cannot reserve a future channel by announcing a close
    // settlement before the first admission. The same id must still open.
    let before = registered(machine.session_quiescence(&session_id, &comms));
    assert!(matches!(
        machine
            .defer_live_close_settlement(&session_id, &channel_id)
            .await,
        Err(crate::RuntimeDriverError::ValidationFailed { .. })
    ));
    let refused = registered(machine.session_quiescence(&session_id, &comms));
    assert!(!refused.live_close_settlement_deferred, "{refused:#?}");
    assert_eq!(before.live_opens_admitted, refused.live_opens_admitted);
    assert!(
        machine
            .live_close_settlement_deferred_channels(&session_id)
            .await
            .is_empty()
    );

    let open_authority = machine
        .resolve_live_open_admission(&session_id, &channel_id, &identity)
        .await
        .expect("the live open is admitted");
    host.open_channel_with_authority(
        open_authority
            .channel_open_authority()
            .expect("the admission hands the open to the host"),
    )
    .await
    .expect("the host opens the channel");
    let open = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(open.live_opens_admitted, 1, "{open:#?}");
    assert!(open.live_channel_open && !open.is_quiet(), "{open:#?}");

    let close_observation = host
        .reserve_channel_close_observation(
            &channel_id,
            meerkat_core::LiveChannelCloseReason::ClientRequested,
        )
        .await
        .expect("the host mints a close observation");
    host.prepare_channel_physical_close(&close_observation)
        .await
        .expect("the physical close");
    let close_authority = machine
        .resolve_live_close_result(&session_id, &close_observation)
        .await
        .expect("the machine records the close");
    host.commit_channel_close_observation(
        &close_observation,
        close_authority
            .channel_close_commit_authority()
            .expect("the close result hands the commit to the host"),
    )
    .await
    .expect("the host commits the close");
    let closed = registered(machine.session_quiescence(&session_id, &comms));
    assert!(!closed.live_channel_open, "{closed:#?}");
    assert!(!closed.live_close_settlement_deferred, "{closed:#?}");
    assert_eq!(closed.live_opens_admitted, 1, "a close does not lower it");

    machine
        .defer_live_close_settlement(&session_id, &channel_id)
        .await
        .expect("the close defers its settlement");
    let deferred = registered(machine.session_quiescence(&session_id, &comms));
    assert!(deferred.live_close_settlement_deferred, "{deferred:#?}");
    assert!(!deferred.is_quiet());
    assert_eq!(
        machine
            .live_close_settlement_deferred_channels(&session_id)
            .await
            .len(),
        1,
        "the same machine fact the existing read answers from"
    );

    machine
        .resolve_live_close_settlement(&session_id, &channel_id)
        .await
        .expect("the deferred settlement is settled");
    let settled = registered(machine.session_quiescence(&session_id, &comms));
    assert!(!settled.live_close_settlement_deferred, "{settled:#?}");
    assert!(settled.is_quiet(), "{settled:#?}");
    assert_eq!(settled.live_opens_admitted, 1);

    let second = meerkat_live::LiveChannelId::new("live-quiescence-read-second");
    machine
        .resolve_live_open_admission(&session_id, &second, &identity)
        .await
        .expect("a second live open is admitted");
    assert_eq!(
        registered(machine.session_quiescence(&session_id, &comms)).live_opens_admitted,
        2
    );
}

// ---------------------------------------------------------------------------
// The counter, the places no row above reaches
// ---------------------------------------------------------------------------

/// S6 (driver.rs `machine_commit_service_turn_terminal_receipt`, the
/// ServiceTurnCommitted apply): a direct service turn that reached its
/// terminal commits it. The turn is driven through the session-owned turn
/// handle, as the agent loop drives it.
#[tokio::test]
async fn the_counter_moves_at_s6_the_service_turn_commit() {
    use meerkat_core::handles::TurnStateHandle as _;
    use meerkat_core::turn_execution_authority::{ContentShape, TurnPrimitiveKind};

    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let turn = crate::handles::RuntimeTurnStateHandle::new(Arc::new(
        crate::handles::HandleDslAuthority::from_shared_with_runtime_gates(
            Arc::clone(&parts.authority),
            parts.counter.clone(),
            crate::handles::HandleTeardownGate::open(),
            None,
        ),
    ));
    let run_id = RunId::new();
    let mut driver = parts.driver.lock().await;
    let begun = super::driver::machine_begin_run(&mut driver, run_id.clone())
        .expect("the idle session starts the run");
    assert!(matches!(begun, super::driver::BeginRunOutcome::Started));
    turn.start_conversation_run(
        run_id.clone(),
        TurnPrimitiveKind::ConversationTurn,
        ContentShape::Conversation,
        false,
        false,
        0,
    )
    .expect("the turn starts");
    turn.primitive_applied(run_id.clone())
        .expect("the primitive applied");
    turn.llm_returned_terminal(run_id.clone())
        .expect("the model returned its terminal");
    turn.boundary_complete(run_id.clone())
        .expect("the turn's boundary completes");

    let before = parts.counter.load();
    let commit = meerkat_core::lifecycle::core_executor::BoundSessionCommit::sealed(Arc::new(
        meerkat_core::Session::with_id(session_id.clone()),
    ))
    .expect("seal the session");
    let _persisted =
        super::driver::machine_commit_service_turn_terminal_receipt(&mut driver, commit)
            .await
            .expect("the service turn commits its terminal");
    assert_eq!(
        parts.counter.load(),
        before + 2,
        "the terminal boundary sequence (driver/ephemeral.rs dsl_apply_effects, the line \
         of S9) and S6, the ServiceTurnCommitted apply, bump once each"
    );
    drop(driver);
    let ended = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(ended.generation, before + 2);
}

/// R4 (mod.rs `stage_generated_executor_registration_claim`): the machine
/// takes the staged claim of a retired session but grants no active executor
/// registration, so the entry restores the state from before the claim.
#[tokio::test]
async fn the_counter_moves_at_r4_the_restore_after_a_claim_that_grants_no_registration() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, parts) = retired_session(&machine).await;
    let state_before = parts
        .authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .state()
        .clone();
    let before = parts.counter.load();
    let refused = {
        let sessions = machine.sessions.read().await;
        let entry = sessions.get(&session_id).expect("registered session entry");
        entry
            .stage_generated_executor_registration_claim(&session_id)
            .is_err()
    };
    assert!(refused, "a retired session is granted no executor");
    assert_eq!(
        parts.counter.load(),
        before + 2,
        "the staged claim (S11) and R4, the restore, bump once each"
    );
    assert_eq!(
        parts
            .authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state(),
        &state_before,
        "the restore put the state from before the claim back"
    );
}

/// R5 (session_management.rs `normalize_missing_live_session_materialization`):
/// normalization first checks the actor claim and the session under the
/// map, then drops the map to wait for the driver. Either can change.
#[tokio::test]
async fn the_counter_moves_at_r5_the_restore_after_a_failed_missing_live_normalization() {
    check_missing_live_restore(WhileWaiting::StartRun).await;
}

#[tokio::test]
async fn a_withdrawn_materialization_claim_cannot_reset_an_idle_session_at_r5() {
    check_missing_live_restore(WhileWaiting::WithdrawClaim).await;
}

#[derive(Clone, Copy)]
enum WhileWaiting {
    StartRun,
    WithdrawClaim,
}

async fn check_missing_live_restore(change: WhileWaiting) {
    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, _comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let (epoch, claim_state) = {
        let sessions = machine.sessions.read().await;
        let entry = sessions.get(&session_id).expect("registered session entry");
        (
            entry.epoch_id.clone(),
            Arc::clone(&entry.materialization_claim_state),
        )
    };
    // The caller of the normalization owns the entry's prepared claim.
    let claim_id = crate::ActorClaimId(uuid::Uuid::from_u128(0x5e55_10e5));
    {
        let mut claim = claim_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let binding = claim
            .bind(Some(claim_id), false, false)
            .expect("the slot accepts preparation on the unattached session");
        assert_eq!(binding.claim_id(), Some(claim_id));
    }
    let mutation_guard = machine
        .lock_current_durability_ready_session_mutation_gate(&session_id)
        .await
        .expect("the session's mutation gate");

    let mut driver = parts.driver.lock().await;
    // No yield between observing the unlocked map and polling through to
    // the held driver. This places the change after the first admission.
    assert!(machine.sessions.try_write().is_ok());
    let mut normalization = std::pin::pin!(tokio::task::unconstrained(
        machine.normalize_missing_live_session_materialization(
            &session_id,
            &epoch,
            claim_id,
            &claim_state,
            &mutation_guard,
        )
    ));
    assert!(
        std::future::Future::poll(
            normalization.as_mut(),
            &mut std::task::Context::from_waker(std::task::Waker::noop()),
        )
        .is_pending()
    );
    assert!(machine.sessions.try_write().is_ok());
    match change {
        WhileWaiting::StartRun => {
            let begun = super::driver::machine_begin_run(&mut driver, RunId::new())
                .expect("the idle session starts a run");
            assert!(matches!(begun, super::driver::BeginRunOutcome::Started));
        }
        WhileWaiting::WithdrawClaim => {
            assert!(
                claim_state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .abort(claim_id)
            );
        }
    }
    let state_before = parts
        .authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .state()
        .clone();
    let before = parts.counter.load();
    drop(driver);

    let normalized = tokio::time::timeout(ROW_BOUND, normalization)
        .await
        .expect("the normalization answers");
    match change {
        WhileWaiting::StartRun => assert!(
            matches!(
                normalized,
                Err(RuntimeDriverError::NotReady {
                    state: RuntimeState::Running
                })
            ),
            "the second session check refuses a running session: {normalized:?}"
        ),
        WhileWaiting::WithdrawClaim => assert!(
            matches!(normalized, Err(RuntimeDriverError::StaleAuthority { .. })),
            "the second slot check refuses a withdrawn claim: {normalized:?}"
        ),
    }
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "R5: the restore bumps once (the refusal came before any staged apply)"
    );
    assert_eq!(
        parts
            .authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state(),
        &state_before,
        "the restore put the state the normalization started from back"
    );
}

/// driver/ephemeral.rs `archive_terminal_input_after_durable_commit`, the
/// ArchiveTerminalInput apply: it removes a terminal input's phase from the
/// authority. On a session without a store the shipped code never archives
/// (the persistent driver does, after its durable commit), so the row calls
/// the driver's archive of a consumed input itself.
#[tokio::test]
async fn the_counter_moves_at_the_archive_of_a_terminal_input() {
    let machine = Arc::new(MeerkatMachine::ephemeral());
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
    let comms = attach_drain(&machine, &session_id).await;
    let parts = entry_parts(&machine, &session_id).await;

    let (outcome, completion) = machine
        .accept_input_with_completion(&session_id, prompt("a run that ends"))
        .await
        .expect("admit the run's input");
    let crate::accept::AcceptOutcome::Accepted { input_id, .. } = outcome else {
        panic!("the input is accepted: {outcome:?}");
    };
    tokio::time::timeout(ROW_BOUND, gate.apply_entered.notified())
        .await
        .expect("the run reaches its executor");
    gate.release_apply.notify_one();
    let completion = completion.expect("the prompt keeps a completion waiter");
    let _ended = tokio::time::timeout(ROW_BOUND, completion.try_wait())
        .await
        .expect("the run ends");
    let quiet = tokio::time::timeout(ROW_BOUND, async {
        loop {
            let read = registered_when_readable(&machine, &session_id, &comms).await;
            if read.is_quiet() {
                break read;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the session reads quiet once the run has ended");
    // Let the loop finish what follows the run's end.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let held_phases = |parts: &EntryParts| {
        parts
            .authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .state()
            .input_phases
            .len()
    };
    assert_eq!(
        held_phases(&parts),
        1,
        "without a store the consumed input's terminal phase stays in the authority"
    );
    assert_eq!(quiet.active_inputs, 0, "a terminal phase is not active");

    let before = parts.counter.load();
    {
        let mut driver = parts.driver.lock().await;
        driver
            .shell_driver_mut()
            .archive_archivable_terminal_inputs_after_durable_commit(std::slice::from_ref(
                &input_id,
            ))
            .expect("the consumed input archives");
    }
    assert_eq!(
        held_phases(&parts),
        0,
        "the archive removed the input's phase"
    );
    assert_eq!(
        parts.counter.load(),
        before + 1,
        "the ArchiveTerminalInput apply bumps once"
    );
    let archived = registered(machine.session_quiescence(&session_id, &comms));
    assert!(archived.is_quiet(), "{archived:#?}");
    assert_eq!(archived.generation, before + 1);
}

// ---------------------------------------------------------------------------
// The standing member operations
// ---------------------------------------------------------------------------

/// A session under which a member is seated reads quiet: the member's
/// operation (`MobMemberChild`, `Running`) is returned by identity in
/// `standing_member_operations` and is not counted open. Its spawn in flight
/// and its retirement in flight are open, and each of these registry
/// transitions moves the generation by two.
#[tokio::test]
async fn a_session_with_a_seated_member_reads_quiet_and_names_the_member() {
    use crate::session_quiescence::StandingMemberOperation;
    use meerkat_core::ops_lifecycle::OperationSource;

    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let before = registered(machine.session_quiescence(&session_id, &comms));
    assert!(before.is_quiet(), "{before:#?}");
    assert!(before.standing_member_operations.is_empty());

    let child_session_id = SessionId::new();
    let source = OperationSource::session_child(child_session_id.clone());
    let spec = OperationSpec {
        id: OperationId::new(),
        kind: OperationKind::MobMemberChild,
        owner_session_id: session_id.clone(),
        display_name: "a seated member".into(),
        source_label: "test".into(),
        operation_source: Some(source.clone()),
        child_session_id: Some(child_session_id),
        expect_peer_channel: true,
    };
    let member = spec.id.clone();
    let seated = vec![StandingMemberOperation {
        operation_id: member.clone(),
        source: Some(source),
    }];

    parts
        .ops
        .register_operation(spec)
        .expect("register the member's operation");
    let spawning = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(spawning.operations_open, 1, "a spawn in flight is open");
    assert!(spawning.standing_member_operations.is_empty());
    assert!(!spawning.is_quiet());
    assert_eq!(spawning.generation, before.generation + 2);

    parts
        .ops
        .provisioning_succeeded(&member)
        .expect("the member is seated");
    let standing = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(standing.operations_open, 0, "{standing:#?}");
    assert_eq!(standing.standing_member_operations, seated);
    assert!(
        standing.is_quiet(),
        "a seated member is not unfinished work of this session: {standing:#?}"
    );
    assert_eq!(standing.generation, spawning.generation + 2);

    // Another kind of operation beside the member is open as before.
    let background = OperationSpec {
        id: OperationId::new(),
        kind: OperationKind::BackgroundToolOp,
        owner_session_id: session_id.clone(),
        display_name: "beside the member".into(),
        source_label: "test".into(),
        operation_source: None,
        child_session_id: None,
        expect_peer_channel: false,
    };
    let background_id = background.id.clone();
    parts
        .ops
        .register_operation(background)
        .expect("register the background operation");
    let busy = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(busy.operations_open, 1, "{busy:#?}");
    assert_eq!(busy.standing_member_operations, seated);
    assert!(!busy.is_quiet());
    assert_eq!(busy.generation, standing.generation + 2);
    parts
        .ops
        .provisioning_succeeded(&background_id)
        .expect("the background operation runs");
    parts
        .ops
        .fail_operation(&background_id, "the row ends it".to_string())
        .expect("the background operation ends");
    let again = registered(machine.session_quiescence(&session_id, &comms));
    assert!(again.is_quiet(), "{again:#?}");
    assert_eq!(again.standing_member_operations, seated);
    assert_eq!(again.generation, busy.generation + 4);

    parts
        .ops
        .request_retire(&member)
        .expect("the member's retirement starts");
    let retiring = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(
        retiring.operations_open, 1,
        "a retirement in flight is open"
    );
    assert!(retiring.standing_member_operations.is_empty());
    assert!(!retiring.is_quiet());
    assert_eq!(retiring.generation, again.generation + 2);

    parts
        .ops
        .mark_retired(&member)
        .expect("the member's retirement ends");
    let retired = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(retired.operations_open, 0, "{retired:#?}");
    assert!(retired.standing_member_operations.is_empty());
    assert!(retired.is_quiet());
    assert_eq!(retired.generation, retiring.generation + 2);
}

/// A MEMBER BEING SEATED OR RETIRED IS COUNTED APART. Among a session's open
/// operations, the ones of kind `MobMemberChild` in `Provisioning` or
/// `Retiring` are also counted by themselves, so that a reader of the
/// session's OWN work can leave every member seated under it out, in each
/// phase: `is_quiet_but_for_members_in_transit` reads quiet through a
/// member's spawn and through its retirement, and reads an open operation
/// of any other kind as `is_quiet` does. `is_quiet` itself is unchanged.
#[tokio::test]
async fn a_member_being_seated_or_retired_is_counted_apart_from_the_sessions_own_operations() {
    use meerkat_core::ops_lifecycle::OperationSource;

    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let parts = entry_parts(&machine, &session_id).await;
    let read = || registered(machine.session_quiescence(&session_id, &comms));
    let before = read();
    assert_eq!(before.member_operations_in_transit, 0, "{before:#?}");
    assert!(before.is_quiet() && before.is_quiet_but_for_members_in_transit());

    let child_session_id = SessionId::new();
    let spec = OperationSpec {
        id: OperationId::new(),
        kind: OperationKind::MobMemberChild,
        owner_session_id: session_id.clone(),
        display_name: "a member being seated".into(),
        source_label: "test".into(),
        operation_source: Some(OperationSource::session_child(child_session_id.clone())),
        child_session_id: Some(child_session_id),
        expect_peer_channel: true,
    };
    let member = spec.id.clone();
    parts
        .ops
        .register_operation(spec)
        .expect("register the member's operation");
    let spawning = read();
    println!(
        "ROW a spawn in flight: open {} of which members in transit {}",
        spawning.operations_open, spawning.member_operations_in_transit
    );
    assert_eq!(spawning.operations_open, 1, "{spawning:#?}");
    assert_eq!(spawning.member_operations_in_transit, 1, "{spawning:#?}");
    assert!(!spawning.is_quiet(), "a spawn in flight is open as before");
    assert!(
        spawning.is_quiet_but_for_members_in_transit(),
        "the session's own work is quiet through the spawn: {spawning:#?}"
    );

    parts
        .ops
        .provisioning_succeeded(&member)
        .expect("the member is seated");
    let standing = read();
    assert_eq!(standing.member_operations_in_transit, 0, "{standing:#?}");
    assert!(standing.is_quiet() && standing.is_quiet_but_for_members_in_transit());

    // An operation of another kind is the session's own work, in both
    // reads, also beside a member in transit.
    let background = OperationSpec {
        id: OperationId::new(),
        kind: OperationKind::BackgroundToolOp,
        owner_session_id: session_id.clone(),
        display_name: "the session's own operation".into(),
        source_label: "test".into(),
        operation_source: None,
        child_session_id: None,
        expect_peer_channel: false,
    };
    let background_id = background.id.clone();
    parts
        .ops
        .register_operation(background)
        .expect("register the background operation");
    let own = read();
    assert_eq!(own.operations_open, 1, "{own:#?}");
    assert_eq!(own.member_operations_in_transit, 0, "{own:#?}");
    assert!(!own.is_quiet() && !own.is_quiet_but_for_members_in_transit());

    parts
        .ops
        .request_retire(&member)
        .expect("the member's retirement starts");
    let both = read();
    println!(
        "ROW a retirement in flight beside an operation of another kind: open {} of which \
         members in transit {}",
        both.operations_open, both.member_operations_in_transit
    );
    assert_eq!(both.operations_open, 2, "{both:#?}");
    assert_eq!(both.member_operations_in_transit, 1, "{both:#?}");
    assert!(!both.is_quiet() && !both.is_quiet_but_for_members_in_transit());

    parts
        .ops
        .provisioning_succeeded(&background_id)
        .expect("the background operation runs");
    parts
        .ops
        .fail_operation(&background_id, "the row ends it".to_string())
        .expect("the background operation ends");
    let retiring = read();
    assert_eq!(retiring.operations_open, 1, "{retiring:#?}");
    assert_eq!(retiring.member_operations_in_transit, 1, "{retiring:#?}");
    assert!(
        !retiring.is_quiet(),
        "a retirement in flight is open as before"
    );
    assert!(
        retiring.is_quiet_but_for_members_in_transit(),
        "the session's own work is quiet through the retirement: {retiring:#?}"
    );

    parts
        .ops
        .mark_retired(&member)
        .expect("the member's retirement ends");
    let retired = read();
    assert_eq!(retired.operations_open, 0, "{retired:#?}");
    assert_eq!(retired.member_operations_in_transit, 0, "{retired:#?}");
    assert!(retired.is_quiet() && retired.is_quiet_but_for_members_in_transit());
}

// ---------------------------------------------------------------------------
// The replay a live channel's close detaches
// ---------------------------------------------------------------------------

#[cfg(feature = "live")]
mod live_close_replay {
    use super::*;
    use crate::session_quiescence::{SessionLiveCloseReplay, SessionLiveCloseReplayEnd};

    fn channel(name: &str) -> meerkat_live::LiveChannelId {
        meerkat_live::LiveChannelId::new(name)
    }

    fn read(
        machine: &MeerkatMachine,
        session_id: &SessionId,
        comms: &Arc<dyn CommsRuntime>,
    ) -> SessionQuiescence {
        registered(machine.session_quiescence(session_id, comms))
    }

    /// The read once no replay is running any more. An end reported from a
    /// custody's drop is applied on the process's cleanup runtime. The row
    /// asks again on the machine's commit signal and, since a custody the
    /// machine did not record leaves without a commit, on a short tick; the
    /// bound only ends a row whose custody never reports.
    async fn read_once_no_replay_runs(
        machine: &MeerkatMachine,
        session_id: &SessionId,
        comms: &Arc<dyn CommsRuntime>,
    ) -> SessionQuiescence {
        let mut commits = machine
            .subscribe_session_machine_commits(session_id)
            .await
            .expect("the session is registered");
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let now = registered_when_readable(machine, session_id, comms).await;
                if now.live_close_replay != SessionLiveCloseReplay::Running {
                    return now;
                }
                let _ = tokio::time::timeout(Duration::from_millis(5), commits.changed()).await;
            }
        })
        .await
        .expect("the dropped custody's end is reported")
    }

    /// Open, begin, close, end: the read shows "never opened", "channel
    /// open" (also once the replay is recorded), "running" from the close to
    /// the end, and "ended cleanly" after. Running makes the read not quiet
    /// with every other fact down; the ended replay is history. Every step
    /// moves the generation, and two reads in a row change nothing.
    #[tokio::test]
    async fn open_close_and_the_replays_end_read_never_open_running_and_ended_cleanly() {
        const CHANNEL: &str = "channel-replay-clean";
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;

        let never = read(&machine, &session_id, &comms);
        assert_eq!(
            never.live_close_replay,
            SessionLiveCloseReplay::NeverOpened,
            "{never:#?}"
        );
        assert!(never.is_quiet());

        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
        let open = read(&machine, &session_id, &comms);
        assert_eq!(open.live_close_replay, SessionLiveCloseReplay::ChannelOpen);
        assert!(open.generation > never.generation);

        let custody = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        assert!(custody.is_recorded(), "the channel is bound: {custody:?}");
        let begun = read(&machine, &session_id, &comms);
        assert_eq!(
            begun.live_close_replay,
            SessionLiveCloseReplay::ChannelOpen,
            "the open channel is read first: {begun:#?}"
        );
        assert!(
            begun.generation > open.generation,
            "the begin went through a counted door"
        );

        record_live_close(&machine, &session_id, CHANNEL).await;
        let running = read(&machine, &session_id, &comms);
        assert_eq!(
            running.live_close_replay,
            SessionLiveCloseReplay::Running,
            "{running:#?}"
        );
        assert!(!running.live_channel_open && !running.live_close_settlement_deferred);
        assert!(
            !running.is_quiet(),
            "a running replay is unfinished work of the session: {running:#?}"
        );
        // A read changes nothing: the next one is the same answer.
        assert_eq!(read(&machine, &session_id, &comms), running);

        custody.finish().await;
        let ended = read(&machine, &session_id, &comms);
        assert_eq!(
            ended.live_close_replay,
            SessionLiveCloseReplay::EndedCleanly,
            "{ended:#?}"
        );
        assert!(ended.is_quiet(), "an ended replay is history: {ended:#?}");
        assert!(
            ended.generation > running.generation,
            "the end went through a counted door"
        );
        assert_eq!(ended.live_opens_admitted, 1);
        assert_eq!(read(&machine, &session_id, &comms), ended);
    }

    /// A replay whose rows the session refused ends with a value of its own.
    /// It has ended: the read is quiet, and it does not read as clean.
    #[tokio::test]
    async fn a_replay_with_a_refused_row_ends_as_rows_unrecorded() {
        const CHANNEL: &str = "channel-replay-refused-row";
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;
        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
        let mut custody = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        record_live_close(&machine, &session_id, CHANNEL).await;
        custody.mark_row_unrecorded();
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::Running,
            "a refused row does not end the replay"
        );
        custody.finish().await;
        let ended = read(&machine, &session_id, &comms);
        assert_eq!(
            ended.live_close_replay,
            SessionLiveCloseReplay::EndedOtherwise(SessionLiveCloseReplayEnd::RowsUnrecorded),
            "{ended:#?}"
        );
        assert!(ended.is_quiet(), "{ended:#?}");
    }

    /// A custody that goes away without reporting an end (its task was
    /// cancelled or panicked) still ends the replay, as interrupted: it
    /// never reads as running for good.
    #[tokio::test]
    async fn a_dropped_custody_ends_the_replay_as_interrupted() {
        const CHANNEL: &str = "channel-replay-dropped";
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;
        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
        let custody = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        record_live_close(&machine, &session_id, CHANNEL).await;

        // The replay's task is aborted while it waits with the custody.
        let (holding_tx, holding_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _custody = custody;
            let _ = holding_tx.send(());
            std::future::pending::<()>().await;
        });
        holding_rx.await.expect("the task holds the custody");
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::Running
        );
        task.abort();
        assert!(task.await.is_err_and(|error| error.is_cancelled()));

        let ended = read_once_no_replay_runs(&machine, &session_id, &comms).await;
        assert_eq!(
            ended.live_close_replay,
            SessionLiveCloseReplay::EndedOtherwise(SessionLiveCloseReplayEnd::Interrupted),
            "{ended:#?}"
        );
    }

    /// The close's realization failed after the close was recorded: the
    /// holder reports the interruption itself.
    #[tokio::test]
    async fn a_custody_finished_as_interrupted_reads_interrupted() {
        const CHANNEL: &str = "channel-replay-interrupted";
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;
        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
        let custody = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        record_live_close(&machine, &session_id, CHANNEL).await;
        custody.finish_interrupted().await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::EndedOtherwise(SessionLiveCloseReplayEnd::Interrupted)
        );
    }

    /// Two opens and closes in sequence: the fact follows the last close. A
    /// reopen after a settled close reads "channel open" again, and the
    /// outcome of the earlier close's replay is history from the open on: a
    /// channel that then goes away on a path that detaches no replay reads
    /// "none begun", not the earlier outcome.
    #[tokio::test]
    async fn the_fact_follows_the_last_close() {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;

        assert!(resolve_live_open(&machine, &session_id, "channel-first").await);
        let mut first = machine
            .begin_live_close_replay(&session_id, &channel("channel-first"))
            .await;
        record_live_close(&machine, &session_id, "channel-first").await;
        first.mark_row_unrecorded();
        first.finish().await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::EndedOtherwise(SessionLiveCloseReplayEnd::RowsUnrecorded)
        );

        assert!(resolve_live_open(&machine, &session_id, "channel-second").await);
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::ChannelOpen,
            "a reopen after a settled close"
        );
        let second = machine
            .begin_live_close_replay(&session_id, &channel("channel-second"))
            .await;
        assert!(second.is_recorded());
        record_live_close(&machine, &session_id, "channel-second").await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::Running
        );
        second.finish().await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::EndedCleanly,
            "the second close's replay ended cleanly; the first one's outcome is gone"
        );

        // A third channel that goes away with no replay begun for it.
        assert!(resolve_live_open(&machine, &session_id, "channel-third").await);
        record_live_close(&machine, &session_id, "channel-third").await;
        let third = read(&machine, &session_id, &comms);
        assert_eq!(
            third.live_close_replay,
            SessionLiveCloseReplay::NoneBegun,
            "{third:#?}"
        );
        assert!(third.is_quiet());
        assert_eq!(third.live_opens_admitted, 3);
    }

    /// The replay of an earlier close that is still running keeps the read
    /// at "running" through a later channel's whole life, also after that
    /// channel's own replay ended cleanly. When it ends, its outcome stays
    /// with its own channel: the read answers for the channel admitted last.
    #[tokio::test]
    async fn an_earlier_closes_running_replay_is_not_hidden_and_its_outcome_stays_with_its_channel()
    {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;

        assert!(resolve_live_open(&machine, &session_id, "channel-early").await);
        let mut early = machine
            .begin_live_close_replay(&session_id, &channel("channel-early"))
            .await;
        record_live_close(&machine, &session_id, "channel-early").await;

        assert!(resolve_live_open(&machine, &session_id, "channel-late").await);
        let late = machine
            .begin_live_close_replay(&session_id, &channel("channel-late"))
            .await;
        assert!(late.is_recorded());
        record_live_close(&machine, &session_id, "channel-late").await;
        late.finish().await;
        let still = read(&machine, &session_id, &comms);
        assert_eq!(
            still.live_close_replay,
            SessionLiveCloseReplay::Running,
            "the early close's replay has not ended: {still:#?}"
        );
        assert!(!still.is_quiet());

        early.mark_row_unrecorded();
        early.finish().await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::EndedCleanly,
            "the late channel's replay ended cleanly; the early one's late, unclean end is the early channel's"
        );
    }

    /// An earlier close's replay that ends after a reopen does not speak for
    /// the later channel: when that channel goes away with no replay begun,
    /// the read answers "none begun", not the earlier channel's outcome.
    #[tokio::test]
    async fn an_earlier_replays_late_end_is_not_read_as_the_later_channels() {
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;

        assert!(resolve_live_open(&machine, &session_id, "channel-early").await);
        let mut early = machine
            .begin_live_close_replay(&session_id, &channel("channel-early"))
            .await;
        record_live_close(&machine, &session_id, "channel-early").await;
        assert!(resolve_live_open(&machine, &session_id, "channel-late").await);

        // The early replay ends, not cleanly, while the late channel is open.
        early.mark_row_unrecorded();
        early.finish().await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::ChannelOpen
        );

        // The late channel goes away on a path that begins no replay.
        record_live_close(&machine, &session_id, "channel-late").await;
        let closed = read(&machine, &session_id, &comms);
        assert_eq!(
            closed.live_close_replay,
            SessionLiveCloseReplay::NoneBegun,
            "{closed:#?}"
        );
    }

    /// A close that fails before it is recorded ends its custody with the
    /// channel still bound: the machine keeps no outcome for it. The channel
    /// stays open, and when it later goes away with no replay begun the read
    /// answers "none begun", not the failed attempt's clean end.
    #[tokio::test]
    async fn a_close_that_was_not_recorded_leaves_no_outcome() {
        const CHANNEL: &str = "channel-replay-close-not-recorded";
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;
        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);

        let attempt = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        assert!(attempt.is_recorded());
        attempt.finish().await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::ChannelOpen
        );

        record_live_close(&machine, &session_id, CHANNEL).await;
        let closed = read(&machine, &session_id, &comms);
        assert_eq!(
            closed.live_close_replay,
            SessionLiveCloseReplay::NoneBegun,
            "{closed:#?}"
        );

        // The retry of a failed close begins anew and its outcome is kept.
        const RETRIED: &str = "channel-replay-close-retried";
        assert!(resolve_live_open(&machine, &session_id, RETRIED).await);
        machine
            .begin_live_close_replay(&session_id, &channel(RETRIED))
            .await
            .finish()
            .await;
        let retry = machine
            .begin_live_close_replay(&session_id, &channel(RETRIED))
            .await;
        assert!(retry.is_recorded(), "the failed attempt ended: {retry:?}");
        record_live_close(&machine, &session_id, RETRIED).await;
        retry.finish().await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::EndedCleanly
        );
    }

    /// A begin the machine refuses (no channel bound, or the channel already
    /// closed) records nothing in the machine, and still cannot let the read
    /// answer quiet: its custody is counted for the session until it ends,
    /// by a finish or by its drop.
    #[tokio::test]
    async fn a_begin_the_machine_refuses_reads_running_until_its_custody_ends() {
        const CHANNEL: &str = "channel-replay-late-begin";
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;
        let quiet = read(&machine, &session_id, &comms);
        assert!(quiet.is_quiet());

        let unbound = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        assert!(!unbound.is_recorded(), "no channel is bound: {unbound:?}");
        let held = read(&machine, &session_id, &comms);
        assert_eq!(
            held.live_close_replay,
            SessionLiveCloseReplay::Running,
            "{held:#?}"
        );
        assert!(!held.is_quiet());
        assert!(
            held.generation > quiet.generation,
            "the custody's entry moved the generation"
        );
        unbound.finish().await;
        let ended = read(&machine, &session_id, &comms);
        assert_eq!(ended.live_close_replay, SessionLiveCloseReplay::NeverOpened);
        assert!(
            ended.generation > held.generation,
            "the custody's leave moved the generation"
        );

        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
        record_live_close(&machine, &session_id, CHANNEL).await;
        let late = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        assert!(!late.is_recorded(), "the channel is closed: {late:?}");
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::Running,
            "the close goes on with a custody the machine did not record: not quiet"
        );
        // Dropped, as a cancelled replay task drops it.
        drop(late);
        let after = read_once_no_replay_runs(&machine, &session_id, &comms).await;
        assert_eq!(
            after.live_close_replay,
            SessionLiveCloseReplay::NoneBegun,
            "the machine kept no outcome for a replay it never recorded: {after:#?}"
        );
    }

    /// One begin, one end. A second begin for a channel whose replay is
    /// running is refused and its custody ends nothing; a second end for a
    /// channel whose replay has ended is refused and changes nothing.
    #[tokio::test]
    async fn a_replay_is_begun_once_and_ended_once() {
        const CHANNEL: &str = "channel-replay-once";
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;
        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
        let custody = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        let second = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        assert!(custody.is_recorded() && !second.is_recorded());
        record_live_close(&machine, &session_id, CHANNEL).await;
        second.finish().await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::Running,
            "the refused begin's custody does not end the recorded replay"
        );

        custody.finish().await;
        let ended = read(&machine, &session_id, &comms);
        assert_eq!(
            ended.live_close_replay,
            SessionLiveCloseReplay::EndedCleanly
        );

        let again = machine
            .__end_live_close_replay_for_test(
                &session_id,
                CHANNEL,
                dsl::LiveCloseReplayOutcome::Interrupted,
            )
            .await;
        assert!(again.is_err(), "the replay has ended: {again:?}");
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::EndedCleanly,
            "a refused second end leaves the first outcome"
        );
    }

    /// A recycle of the driver keeps the fact (the entry and its authority
    /// stay). A new entry of the session in the same process does not read
    /// quiet while the earlier entry's replay may still write rows: it reads
    /// "running" until that replay's custody has ended, and only then "never
    /// opened". The earlier entry's end, reported to the new entry's
    /// machine, is refused and leaves no outcome there.
    #[tokio::test]
    async fn a_new_entry_reads_running_until_an_earlier_entrys_replay_has_ended() {
        const CHANNEL: &str = "channel-replay-entry";
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;
        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
        let custody = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        record_live_close(&machine, &session_id, CHANNEL).await;
        let running = read(&machine, &session_id, &comms);
        assert_eq!(running.live_close_replay, SessionLiveCloseReplay::Running);

        let runtime_id = MeerkatMachine::logical_runtime_id(&session_id);
        crate::traits::RuntimeControlPlane::recycle(machine.as_ref(), &runtime_id)
            .await
            .expect("the session recycles");
        let recycled = read(&machine, &session_id, &comms);
        assert_eq!(recycled.registration, running.registration);
        assert_eq!(
            recycled.live_close_replay,
            SessionLiveCloseReplay::Running,
            "a recycled driver keeps the machine's fact: {recycled:#?}"
        );

        assert!(machine.session_live_close_replay_outstanding(&session_id));
        machine
            .unregister_session(&session_id)
            .await
            .expect("unregister the session");
        assert_eq!(
            machine.session_quiescence(&session_id, &comms),
            SessionQuiescenceRead::Unavailable(
                SessionQuiescenceUnavailable::LiveCloseReplayOutstanding
            ),
            "no entry, and the earlier entry's replay has not ended: not simply absent"
        );
        assert!(
            machine.session_live_close_replay_outstanding(&session_id),
            "the custody is counted for a session with no entry: a caller that does not ask through the quiescence read still sees it"
        );
        machine
            .register_session(session_id.clone())
            .await
            .expect("register the session again");
        let comms = attach_drain(&machine, &session_id).await;
        let again = read(&machine, &session_id, &comms);
        assert_ne!(again.registration, running.registration);
        assert_eq!(again.live_opens_admitted, 0, "a new entry: {again:#?}");
        assert_eq!(
            again.live_close_replay,
            SessionLiveCloseReplay::Running,
            "the earlier entry's replay has not ended: {again:#?}"
        );
        assert!(!again.is_quiet(), "{again:#?}");

        assert!(machine.session_live_close_replay_outstanding(&session_id));

        // The earlier entry's replay ends now.
        custody.finish().await;
        assert!(
            !machine.session_live_close_replay_outstanding(&session_id),
            "the ended custody left the set"
        );
        let ended = read(&machine, &session_id, &comms);
        assert_eq!(
            ended.live_close_replay,
            SessionLiveCloseReplay::NeverOpened,
            "the new entry's machine holds no such replay and no outcome of it: {ended:#?}"
        );
        assert!(ended.is_quiet(), "{ended:#?}");
        assert!(
            ended.generation > again.generation,
            "the custody's leave moved the new entry's generation"
        );

        // With no custody outstanding an absent session is simply absent.
        machine
            .unregister_session(&session_id)
            .await
            .expect("unregister the session");
        assert_eq!(
            machine.session_quiescence(&session_id, &comms),
            SessionQuiescenceRead::NotRegistered
        );
    }

    /// The entry's durability degrades between the begin and the end: the
    /// session's mutation gate refuses the end, and nothing reports again.
    /// The entry then reads degraded and "running" together, never quiet,
    /// while the custody has left the process's count (the replay itself
    /// ended). It does not stay that way for good: a degraded entry serves
    /// nothing until its registration is replaced, and the entry that
    /// replaces it holds no replay.
    #[tokio::test]
    async fn an_end_refused_on_a_degraded_entry_lasts_until_the_registration_is_replaced() {
        const CHANNEL: &str = "channel-replay-degraded-end";
        let store: Arc<dyn crate::store::RuntimeStore> =
            Arc::new(crate::store::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let machine =
            Arc::new(MeerkatMachine::persistent(store, blob_store).expect("persistent runtime"));
        let (session_id, comms) = registered_with_drain(&machine).await;
        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
        let custody = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        assert!(custody.is_recorded(), "{custody:?}");
        record_live_close(&machine, &session_id, CHANNEL).await;

        let health = entry_parts(&machine, &session_id)
            .await
            .health
            .expect("a persistent session has a durability health");
        assert!(health.mark_reload_required("replay_row", "the row degrades the session"));

        custody.finish().await;
        let refused = read(&machine, &session_id, &comms);
        assert!(refused.degraded, "{refused:#?}");
        assert_eq!(
            refused.live_close_replay,
            SessionLiveCloseReplay::Running,
            "the gate refused the end: the authority still holds the channel as running"
        );
        assert!(!refused.is_quiet());
        assert!(
            !machine.session_live_close_replay_outstanding(&session_id),
            "the replay has ended: its custody left the process's count"
        );

        // The registration is replaced the way a degraded one is: its shell
        // is discarded and a cold registration recovered from durable facts
        // takes its place.
        assert_eq!(
            machine
                .recover_or_discard_reload_required_registration_if_current(&refused.registration)
                .await
                .expect("the degraded registration is discarded"),
            ReloadRequiredRegistrationDisposition::Discarded
        );
        let comms = attach_drain(&machine, &session_id).await;
        let replaced = read(&machine, &session_id, &comms);
        assert_ne!(replaced.registration, refused.registration);
        assert!(!replaced.degraded, "{replaced:#?}");
        assert_eq!(
            replaced.live_close_replay,
            SessionLiveCloseReplay::NeverOpened,
            "the replacing entry's recovered authority holds no replay: {replaced:#?}"
        );
        assert!(replaced.is_quiet(), "{replaced:#?}");
    }

    /// A custody outstanding for one session says nothing of another.
    #[tokio::test]
    async fn a_custody_is_counted_for_its_own_session_only() {
        const CHANNEL: &str = "channel-replay-own-session";
        let machine = Arc::new(MeerkatMachine::ephemeral());
        let (session_id, comms) = registered_with_drain(&machine).await;
        let (other_id, other_comms) = registered_with_drain(&machine).await;
        assert!(resolve_live_open(&machine, &session_id, CHANNEL).await);
        let custody = machine
            .begin_live_close_replay(&session_id, &channel(CHANNEL))
            .await;
        record_live_close(&machine, &session_id, CHANNEL).await;
        assert_eq!(
            read(&machine, &session_id, &comms).live_close_replay,
            SessionLiveCloseReplay::Running
        );
        assert!(machine.session_live_close_replay_outstanding(&session_id));
        assert!(!machine.session_live_close_replay_outstanding(&other_id));
        let other = read(&machine, &other_id, &other_comms);
        assert_eq!(
            other.live_close_replay,
            SessionLiveCloseReplay::NeverOpened,
            "{other:#?}"
        );
        assert!(other.is_quiet());
        custody.finish().await;
    }
}

/// The four test-support doors drive the machine facts of the replay a live
/// channel's close detaches through the session apply, with no custody and
/// no `live` API: the read follows the machine alone. Open, begin, close and
/// end read "channel open", "running" and how the replay ended; a refused
/// step answers an error and changes nothing.
#[tokio::test]
async fn the_live_close_replay_doors_drive_the_read_through_the_machine() {
    use crate::session_quiescence::{SessionLiveCloseReplay, SessionLiveCloseReplayEnd};

    let machine = Arc::new(MeerkatMachine::ephemeral());
    let (session_id, comms) = registered_with_drain(&machine).await;
    let replay = || registered(machine.session_quiescence(&session_id, &comms)).live_close_replay;
    assert_eq!(replay(), SessionLiveCloseReplay::NeverOpened);

    machine
        .__begin_live_close_replay_for_test(&session_id, "door-one")
        .await
        .expect_err("no channel is bound");
    assert_eq!(replay(), SessionLiveCloseReplay::NeverOpened);

    assert!(
        machine
            .__admit_live_open_for_test(&session_id, "door-one")
            .await
            .expect("the machine answers the admission")
    );
    assert!(
        !machine
            .__admit_live_open_for_test(&session_id, "door-refused")
            .await
            .expect("the machine answers the admission"),
        "the session already has a channel"
    );
    assert_eq!(replay(), SessionLiveCloseReplay::ChannelOpen);
    assert_eq!(
        registered(machine.session_quiescence(&session_id, &comms)).live_opens_admitted,
        1,
        "the door's open is counted as the shipped admission is"
    );
    machine
        .__begin_live_close_replay_for_test(&session_id, "door-one")
        .await
        .expect("the channel is bound");
    machine
        .__record_live_close_for_test(&session_id, "door-one")
        .await
        .expect("the machine records the close");
    let running = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(running.live_close_replay, SessionLiveCloseReplay::Running);
    assert!(!running.is_quiet());
    machine
        .__end_live_close_replay_for_test(
            &session_id,
            "door-one",
            dsl::LiveCloseReplayOutcome::Clean,
        )
        .await
        .expect("the replay is running");
    let ended = registered(machine.session_quiescence(&session_id, &comms));
    assert_eq!(
        ended.live_close_replay,
        SessionLiveCloseReplay::EndedCleanly
    );
    assert!(ended.is_quiet());

    for (channel, outcome, expected) in [
        (
            "door-two",
            dsl::LiveCloseReplayOutcome::RowsUnrecorded,
            SessionLiveCloseReplayEnd::RowsUnrecorded,
        ),
        (
            "door-three",
            dsl::LiveCloseReplayOutcome::Interrupted,
            SessionLiveCloseReplayEnd::Interrupted,
        ),
    ] {
        assert!(
            machine
                .__admit_live_open_for_test(&session_id, channel)
                .await
                .expect("the machine answers the admission")
        );
        machine
            .__begin_live_close_replay_for_test(&session_id, channel)
            .await
            .expect("the channel is bound");
        machine
            .__record_live_close_for_test(&session_id, channel)
            .await
            .expect("the machine records the close");
        machine
            .__end_live_close_replay_for_test(&session_id, channel, outcome)
            .await
            .expect("the replay is running");
        assert_eq!(replay(), SessionLiveCloseReplay::EndedOtherwise(expected));
    }
}

/// `MeerkatMachineRuntimeInternalInput` is a published field-less enum: a
/// member's position is its discriminant and its place in `ALL`. It holds
/// the members 0.9.19 published, each at the position it was published
/// with, and gains none. The replay's two inputs came after 0.9.19: they
/// are classified in the list of later inputs, with the owner group of the
/// live topology, and stand in the runtime's manifest of runtime-internal
/// inputs through that list alone.
#[test]
fn the_live_close_replay_inputs_are_classified_in_the_list_of_later_inputs() {
    use crate::MeerkatMachineLaterRuntimeInternalInput as Later;
    use crate::MeerkatMachineRuntimeInternalInput as Input;

    let pinned = [
        (Input::RecordLiveCommandAccepted, 133),
        (Input::AbandonQueuedInput, 383),
    ];
    for (input, position) in pinned {
        assert_eq!(
            input as usize, position,
            "{input:?} moved: the published list keeps every position"
        );
        assert_eq!(
            Input::ALL.get(position),
            Some(&input),
            "{input:?} is not at {position} in ALL"
        );
    }
    assert_eq!(
        Input::ALL.len(),
        384,
        "the published list of runtime-internal inputs gained or lost a member"
    );

    let manifest = crate::canonical_meerkat_machine_runtime_internal_input_variant_manifest();
    for input in [Later::BeginLiveCloseReplay, Later::EndLiveCloseReplay] {
        assert!(Later::ALL.contains(&input), "{input:?} is not in ALL");
        assert_eq!(
            input.reason(),
            crate::MeerkatMachineRuntimeInternalReason::LiveTopologyReconfiguration,
            "{input:?}"
        );
        assert!(
            manifest.contains(&input.input_variant()),
            "{input:?} is not in the manifest of runtime-internal inputs"
        );
        assert!(
            !Input::ALL
                .iter()
                .any(|published| published.input_variant() == input.input_variant()),
            "{input:?} is also a member of the published list"
        );
    }
}
