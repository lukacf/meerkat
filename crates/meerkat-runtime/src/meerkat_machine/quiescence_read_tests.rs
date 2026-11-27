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

/// A whole run through the runtime loop: the admission (S9), the run's
/// begin (S2), its turn start (S8) and its return (S5) each move the
/// generation, and the read is not quiet from the admission to the return.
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
            let read = registered(machine.session_quiescence(&session_id, &comms));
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

/// S9: the admission's apply. An input queued on a session with no runtime
/// loop stays active.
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
