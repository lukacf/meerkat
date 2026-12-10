//! 0.7.2 "disciplined shell inputs" lane L1 — two-phase unregister drain
//! contract (D1) and post-unregister observation no-ops (D2a).
//!
//! Machine-level tests pin the generated MeerkatMachine contract directly:
//! `BeginUnregisterSession` opens the drain window and emits one
//! drain-request effect per in-process producer class; the three
//! `*ForUnregister` feedback inputs close the obligations; the final
//! `UnregisterSession` commits only once every obligation is closed; and
//! observation-shaped inputs arriving after unregister are accepted as
//! explicit no-ops instead of guard-rejected. These are expected GREEN as
//! soon as machine codegen runs — the DSL is the fix.
//!
//! Shell-level tests (bottom section, names prefixed `shell_`) drive the
//! racy interleavings deterministically and pin the Stage B shell wiring:
//! they are expected RED until `unregister_session_inner_locked_authorized`
//! discharges the drain obligations (commit Begin → quiesce producers →
//! feedback → final commit). See `.claude/dogma072-L1-notes.md`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::Utc;
use meerkat_core::lifecycle::core_executor::{CoreApplyOutput, CoreExecutor, CoreExecutorError};
use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RunPrimitive};
use meerkat_core::lifecycle::{InputId, RunBoundaryReceiptDraft, RunId};
use meerkat_core::types::SessionId as CoreSessionId;
use meerkat_runtime::meerkat_machine::dsl as mm_dsl;
use meerkat_runtime::meerkat_machine::dsl::{
    MeerkatMachineAuthority, MeerkatMachineEffect, MeerkatMachineInput, MeerkatMachineMutator,
    MeerkatMachineSignal,
};
use meerkat_runtime::{
    DrainExitReason, Input, InputDurability, InputHeader, InputOrigin, InputVisibility,
    MeerkatMachine, PromptInput,
};
use tokio::sync::Notify;

const TEST_SESSION: &str = "unregister-drain-contract";

// =====================================================================
// Machine-level harness
// =====================================================================

fn registered_authority() -> MeerkatMachineAuthority {
    let mut authority = MeerkatMachineAuthority::new();
    authority
        .apply_signal(MeerkatMachineSignal::Initialize)
        .expect("Initialize signal");
    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::RegisterSession {
            session_id: mm_dsl::SessionId::from(TEST_SESSION),
            runtime_epoch_id: None,
            initial_run_start_holds: std::collections::BTreeSet::new(),
        },
    )
    .expect("RegisterSession input");
    authority
}

fn begin_unregister_input() -> MeerkatMachineInput {
    MeerkatMachineInput::BeginUnregisterSession {
        session_id: mm_dsl::SessionId::from(TEST_SESSION),
        agent_runtime_id: None,
        fence_token: None,
        generation: None,
        runtime_epoch_id: None,
        queued_inputs: mm_dsl::UnregisterQueuedInputsDisposition::Stop,
        requeue_max_age_ms: 0,
    }
}

fn unregister_input() -> MeerkatMachineInput {
    MeerkatMachineInput::UnregisterSession {
        session_id: mm_dsl::SessionId::from(TEST_SESSION),
        agent_runtime_id: None,
        fence_token: None,
        generation: None,
        runtime_epoch_id: None,
    }
}

fn drain_feedback_inputs(forced_abort: bool) -> [MeerkatMachineInput; 3] {
    [
        MeerkatMachineInput::RuntimeLoopStoppedForUnregister {
            session_id: mm_dsl::SessionId::from(TEST_SESSION),
            forced_abort,
        },
        MeerkatMachineInput::CommsDrainExitedForUnregister {
            session_id: mm_dsl::SessionId::from(TEST_SESSION),
            forced_abort,
        },
        MeerkatMachineInput::CompletionWaitersResolvedForUnregister {
            session_id: mm_dsl::SessionId::from(TEST_SESSION),
        },
    ]
}

/// Drive a registered authority through the full two-phase unregister:
/// begin, all three feedback closures, final commit.
fn drained_unregistered_authority() -> MeerkatMachineAuthority {
    let mut authority = registered_authority();
    MeerkatMachineMutator::apply(&mut authority, begin_unregister_input())
        .expect("BeginUnregisterSession input");
    for feedback in drain_feedback_inputs(false) {
        MeerkatMachineMutator::apply(&mut authority, feedback)
            .expect("drain feedback input must close its obligation");
    }
    MeerkatMachineMutator::apply(&mut authority, unregister_input())
        .expect("UnregisterSession must commit once all drains are closed");
    authority
}

// =====================================================================
// Machine-level: D1 drain window
// =====================================================================

#[test]
fn begin_unregister_emits_one_drain_request_per_producer_class() {
    let mut authority = registered_authority();
    let transition = MeerkatMachineMutator::apply(&mut authority, begin_unregister_input())
        .expect("BeginUnregisterSession must be accepted for the registered session");

    let effects = transition.effects();
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            MeerkatMachineEffect::RequestRuntimeLoopStopForUnregister { .. }
        )),
        "begin-unregister must request the runtime loop drain, got {effects:?}"
    );
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            MeerkatMachineEffect::RequestCommsDrainExitForUnregister { .. }
        )),
        "begin-unregister must request the comms drain exit, got {effects:?}"
    );
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            MeerkatMachineEffect::RequestCompletionWaiterResolutionForUnregister { .. }
        )),
        "begin-unregister must request completion-waiter resolution, got {effects:?}"
    );

    let state = authority.state();
    assert_eq!(
        state.registration_phase,
        mm_dsl::RegistrationPhase::Draining,
        "begin-unregister must open the machine-owned drain window"
    );
    assert!(state.unregister_runtime_loop_drain_pending);
    assert!(state.unregister_comms_drain_exit_pending);
    assert!(state.unregister_completion_waiter_drain_pending);
    assert!(
        state.session_id.is_some(),
        "the session stays registered while draining so in-flight commits remain legal"
    );
}

#[test]
fn begin_unregister_rejected_when_already_draining() {
    let mut authority = registered_authority();
    MeerkatMachineMutator::apply(&mut authority, begin_unregister_input())
        .expect("first BeginUnregisterSession");
    let second = MeerkatMachineMutator::apply(&mut authority, begin_unregister_input());
    assert!(
        second.is_err(),
        "re-opening an already-open drain window must be rejected (obligations \
         must not be re-armed after partial closure)"
    );
}

/// Rule 8: a refusal must be a typed outcome that names what happened and what
/// the caller may trust. Through 0.8.23 a registration arriving inside the
/// drain window got a bare `GuardRejected`, which surfaces as an untyped input
/// validation failure - indistinguishable, from the caller's side, from "this
/// session may never be registered again". It is instead a RETRYABLE verdict
/// that names the still-open producer obligations.
#[test]
fn register_while_draining_is_a_typed_refusal_naming_open_obligations() {
    let mut authority = registered_authority();
    MeerkatMachineMutator::apply(&mut authority, begin_unregister_input())
        .expect("BeginUnregisterSession opens the drain window");
    // Close one obligation so the verdict has to distinguish open from closed
    // rather than reporting a constant.
    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::RuntimeLoopStoppedForUnregister {
            session_id: mm_dsl::SessionId::from(TEST_SESSION),
            forced_abort: false,
        },
    )
    .expect("runtime-loop drain closes its obligation");

    let refused = MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::RegisterSession {
            session_id: mm_dsl::SessionId::from(TEST_SESSION),
            runtime_epoch_id: None,
            initial_run_start_holds: std::collections::BTreeSet::new(),
        },
    )
    .expect("a draining registration is a machine-owned verdict, not a guard rejection");

    let effects = refused.into_effects();
    let named = effects
        .iter()
        .find_map(|effect| match effect {
            MeerkatMachineEffect::SessionRegistrationRejected {
                reason,
                unregister_runtime_loop_drain_pending,
                unregister_comms_drain_exit_pending,
                unregister_completion_waiter_drain_pending,
                ..
            } => Some((
                *reason,
                *unregister_runtime_loop_drain_pending,
                *unregister_comms_drain_exit_pending,
                *unregister_completion_waiter_drain_pending,
            )),
            _ => None,
        })
        .unwrap_or_else(|| {
            panic!("the draining refusal must be an explicit verdict, got {effects:?}")
        });
    assert_eq!(
        named,
        (
            mm_dsl::SessionRegistrationRejectReasonKind::UnregisterTeardownInProgress,
            false,
            true,
            true
        ),
        "the verdict must name the teardown reason and exactly which producer \
         obligations are still open"
    );

    let state = authority.state();
    assert_eq!(
        state.registration_phase,
        mm_dsl::RegistrationPhase::Draining,
        "a refused registration must not perturb the drain window it refused into"
    );
    assert!(!state.unregister_runtime_loop_drain_pending);
    assert!(state.unregister_comms_drain_exit_pending);
    assert!(state.unregister_completion_waiter_drain_pending);
}

#[test]
fn unregister_session_rejected_without_begin_unregister() {
    let mut authority = registered_authority();
    let result = MeerkatMachineMutator::apply(&mut authority, unregister_input());
    assert!(
        result.is_err(),
        "single-shot UnregisterSession must be rejected: teardown commit is only \
         legal after the drain window opened and every obligation closed"
    );
    assert!(
        authority.state().session_id.is_some(),
        "rejected unregister must not mutate registration state"
    );
}

#[test]
fn unregister_session_rejected_until_all_drain_obligations_closed() {
    let mut authority = registered_authority();
    MeerkatMachineMutator::apply(&mut authority, begin_unregister_input())
        .expect("BeginUnregisterSession");

    let [loop_stopped, drain_exited, waiters_resolved] = drain_feedback_inputs(false);

    assert!(
        MeerkatMachineMutator::apply(&mut authority, unregister_input()).is_err(),
        "unregister must be rejected with all three obligations open"
    );

    MeerkatMachineMutator::apply(&mut authority, loop_stopped)
        .expect("RuntimeLoopStoppedForUnregister");
    assert!(
        MeerkatMachineMutator::apply(&mut authority, unregister_input()).is_err(),
        "unregister must be rejected while the comms drain and completion-waiter \
         obligations are still open"
    );

    MeerkatMachineMutator::apply(&mut authority, drain_exited)
        .expect("CommsDrainExitedForUnregister");
    assert!(
        MeerkatMachineMutator::apply(&mut authority, unregister_input()).is_err(),
        "unregister must be rejected while the completion-waiter obligation is open"
    );

    MeerkatMachineMutator::apply(&mut authority, waiters_resolved)
        .expect("CompletionWaitersResolvedForUnregister");
    MeerkatMachineMutator::apply(&mut authority, unregister_input())
        .expect("unregister must commit once every drain obligation is closed");

    let state = authority.state();
    assert_eq!(state.session_id, None, "unregister must clear the session");
    assert_eq!(
        state.registration_phase,
        mm_dsl::RegistrationPhase::Draining,
        "the terminal cleanup tombstone must remain until exact entry removal"
    );
    assert!(!state.unregister_runtime_loop_drain_pending);
    assert!(!state.unregister_comms_drain_exit_pending);
    assert!(!state.unregister_completion_waiter_drain_pending);
}

#[test]
fn drain_feedback_rejected_outside_drain_window() {
    let mut authority = registered_authority();
    for feedback in drain_feedback_inputs(false) {
        assert!(
            MeerkatMachineMutator::apply(&mut authority, feedback).is_err(),
            "drain feedback without an open drain window must be rejected"
        );
    }
}

#[test]
fn drain_feedback_rejected_when_obligation_already_closed() {
    let mut authority = registered_authority();
    MeerkatMachineMutator::apply(&mut authority, begin_unregister_input())
        .expect("BeginUnregisterSession");
    let [loop_stopped, _, _] = drain_feedback_inputs(false);
    MeerkatMachineMutator::apply(&mut authority, loop_stopped.clone())
        .expect("first RuntimeLoopStoppedForUnregister");
    assert!(
        MeerkatMachineMutator::apply(&mut authority, loop_stopped).is_err(),
        "an obligation closes exactly once; duplicate feedback must be rejected"
    );
}

#[test]
fn forced_abort_disposition_is_recorded_and_still_completes_teardown() {
    // A producer that fails to quiesce within its drain grace window is
    // force-aborted by the shell, which reports `forced_abort: true`. The
    // machine must record that disposition (rather than launder it as clean
    // quiescence) while still allowing the teardown to complete — teardown
    // must never stall on a stuck producer.
    let mut authority = registered_authority();
    MeerkatMachineMutator::apply(&mut authority, begin_unregister_input())
        .expect("BeginUnregisterSession");

    let [loop_stopped, drain_exited, waiters_resolved] = drain_feedback_inputs(true);

    MeerkatMachineMutator::apply(&mut authority, loop_stopped)
        .expect("RuntimeLoopStoppedForUnregister (forced) must close its obligation");
    assert!(
        authority.state().unregister_runtime_loop_forced_abort,
        "a forced runtime-loop teardown must be recorded, not laundered as clean quiescence"
    );

    MeerkatMachineMutator::apply(&mut authority, drain_exited)
        .expect("CommsDrainExitedForUnregister (forced) must close its obligation");
    assert!(
        authority.state().unregister_comms_drain_forced_abort,
        "a forced comms-drain teardown must be recorded, not laundered as clean quiescence"
    );

    MeerkatMachineMutator::apply(&mut authority, waiters_resolved)
        .expect("CompletionWaitersResolvedForUnregister");
    MeerkatMachineMutator::apply(&mut authority, unregister_input())
        .expect("teardown must still commit even when producers were force-aborted");

    assert_eq!(
        authority.state().session_id,
        None,
        "forced teardown must still clear the session"
    );
}

#[test]
fn runtime_executor_exit_preserves_drain_window() {
    let mut authority = registered_authority();
    MeerkatMachineMutator::apply(&mut authority, begin_unregister_input())
        .expect("BeginUnregisterSession");

    // The runtime loop quiescing is *requested by* the drain window; its exit
    // observation must not clobber the Draining marker the final unregister
    // commit is guarded on.
    MeerkatMachineMutator::apply(&mut authority, MeerkatMachineInput::RuntimeExecutorExited)
        .expect("RuntimeExecutorExited during drain");
    assert_eq!(
        authority.state().registration_phase,
        mm_dsl::RegistrationPhase::Draining,
        "executor exit during the drain window must preserve Draining"
    );

    // The full drain still completes from the post-exit phase.
    for feedback in drain_feedback_inputs(false) {
        MeerkatMachineMutator::apply(&mut authority, feedback).expect("drain feedback");
    }
    MeerkatMachineMutator::apply(&mut authority, unregister_input())
        .expect("unregister after executor exit");
    assert_eq!(authority.state().session_id, None);
}

#[test]
fn ensure_session_with_executor_rejected_while_draining() {
    let mut authority = registered_authority();
    MeerkatMachineMutator::apply(&mut authority, begin_unregister_input())
        .expect("BeginUnregisterSession");
    let result = MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::EnsureSessionWithExecutor {
            session_id: mm_dsl::SessionId::from(TEST_SESSION),
        },
    );
    assert!(
        result.is_err(),
        "no new executor registration claim may be granted inside the drain window"
    );
    assert_eq!(
        authority.state().registration_phase,
        mm_dsl::RegistrationPhase::Draining,
        "rejected registration claim must not disturb the drain window"
    );
}

// NOTE: Destroy-during-drain clearing the obligation flags is pinned by the
// `unregister_drain_obligations_require_draining` invariant (machine-verify /
// TLC), not by a unit test here: driving the multi-phase Destroy transition
// requires a bound runtime (its emit reads `active_runtime_id.get("value")`),
// which the pure-DSL harness does not set up.

// =====================================================================
// Machine-level: D2a post-unregister observation no-ops
// =====================================================================

#[test]
fn post_unregister_observation_inputs_are_accepted_noops() {
    let mut authority = drained_unregistered_authority();

    // NotifyDrainExited: a straggling drain-task exit observation.
    let transition = MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::NotifyDrainExited {
            reason: mm_dsl::DrainExitReason::IdleTimeout,
        },
    )
    .expect("post-unregister NotifyDrainExited must be an accepted no-op");
    assert!(
        transition.effects().is_empty(),
        "post-unregister no-ops emit nothing"
    );

    // MCP lifecycle: a connect task finishing its handshake after teardown.
    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::McpServerConnected {
            server_id: mm_dsl::McpServerId::from("late-server".to_string()),
        },
    )
    .expect("post-unregister McpServerConnected must be an accepted no-op");
    assert!(
        authority.state().mcp_server_states.is_empty(),
        "post-unregister MCP observations must not mutate server state"
    );

    // Peer interaction: a callback firing through a retained handle Arc.
    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::PeerRequestSent {
            corr_id: mm_dsl::PeerCorrelationId::from("late-corr"),
            addressee: mm_dsl::PeerId("late-peer".to_string()),
        },
    )
    .expect("post-unregister PeerRequestSent must be an accepted no-op");
    assert!(
        authority.state().pending_peer_requests.is_empty()
            && authority.state().pending_peer_request_addressees.is_empty(),
        "post-unregister peer observations must not seed orphan pending entries"
    );

    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::PeerResponseTerminalArrived {
            corr_id: mm_dsl::PeerCorrelationId::from("late-corr"),
            disposition: mm_dsl::PeerTerminalDisposition::Completed,
            responder: mm_dsl::PeerId("late-peer".to_string()),
        },
    )
    .expect("post-unregister PeerResponseTerminalArrived must be an accepted no-op");

    // Interaction stream: a CommsRuntime-owned watcher firing after teardown.
    MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::InteractionStreamReserved {
            corr_id: mm_dsl::PeerCorrelationId::from("late-stream"),
        },
    )
    .expect("post-unregister InteractionStreamReserved must be an accepted no-op");
    assert!(
        authority.state().reserved_interaction_streams.is_empty(),
        "post-unregister stream observations must not reserve orphan streams"
    );
}

#[test]
fn pre_registration_observation_noops_match_post_unregister_and_commands_reject() {
    // `UnregisterSession` returns the machine to the reusable `Idle` state with
    // `session_id == None` — which is byte-identical to the freshly-initialized
    // (pre-registration) state. Legality is a function of observable machine
    // state, so the two states MUST share the same verdict; distinguishing them
    // would require carrying history in a shadow field, which the dogma forbids.
    //
    // Therefore the D2a observation no-ops accept in the fresh `Idle` state too,
    // exactly as they do post-unregister: a stray observation with no session to
    // act on is benign regardless of whether a session ever existed. The
    // protective half of this invariant is that the no-op set did NOT broaden
    // into command-shaped, session-requiring inputs — those still hard-reject.
    let mut authority = MeerkatMachineAuthority::new();
    authority
        .apply_signal(MeerkatMachineSignal::Initialize)
        .expect("Initialize signal");

    // Observation-shaped straggler: accepted as a no-op, state untouched —
    // identical to `post_unregister_observation_inputs_are_accepted_noops`.
    let transition = MeerkatMachineMutator::apply(
        &mut authority,
        MeerkatMachineInput::McpServerConnected {
            server_id: mm_dsl::McpServerId::from("early-server".to_string()),
        },
    )
    .expect("observation in fresh Idle+None must be an accepted no-op");
    assert!(
        transition.effects().is_empty(),
        "fresh-Idle observation no-ops emit nothing"
    );
    assert!(
        authority.state().mcp_server_states.is_empty(),
        "fresh-Idle MCP observation must not mutate server state"
    );

    // Command-shaped, session-requiring input: still a hard rejection in the
    // session-less state (proves the no-op broadening is scoped to observations).
    assert!(
        MeerkatMachineMutator::apply(&mut authority, begin_unregister_input()).is_err(),
        "session-requiring commands stay hard rejections without a registered session"
    );
}

// =====================================================================
// Shell-level interleaving tests — expected RED until Stage B wires the
// drain obligations into unregister_session_inner_locked_authorized.
// =====================================================================

fn make_prompt(text: &str) -> Input {
    Input::Prompt(PromptInput {
        injected_context: Vec::new(),
        header: InputHeader {
            ingress_context: None,
            retained_resume: None,
            authority_association: None,
            id: InputId::new(),
            timestamp: Utc::now(),
            source: InputOrigin::Operator,
            durability: InputDurability::Durable,
            visibility: InputVisibility::default(),
            idempotency_key: None,
            supersession_key: None,
            correlation_id: None,
            requester: None,
        },
        content: text.into(),
        typed_turn_appends: Vec::new(),
        turn_metadata: None,
    })
}

async fn wait_for_flag(flag: &AtomicBool, context: &'static str) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if flag.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect(context);
}

/// Executor whose first `apply` blocks until released, so a concurrent
/// unregister can be sequenced deterministically against an in-flight run.
struct GatedExecutor {
    entered: Arc<AtomicBool>,
    release: Arc<Notify>,
}

#[async_trait::async_trait]
impl CoreExecutor for GatedExecutor {
    async fn apply(
        &mut self,
        run_id: RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        if !self.entered.swap(true, Ordering::SeqCst) {
            self.release.notified().await;
        }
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

/// The PR759 production failure shape (worklist sites 0/31/32/33): a run
/// commits terminally while unregister races it; the completion waiters must
/// observe the committed outcome, never an authority error, and unregister
/// must only complete after the runtime loop quiesced.
///
/// EXPECTED RED UNTIL STAGE B: the current shell fires a single-shot
/// UnregisterSession (now guard-rejected without a drain window), so the
/// session entry is never removed.
#[tokio::test]
async fn shell_unregister_waits_for_inflight_run_and_waiters_get_committed_outcome() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = CoreSessionId::new();
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(Notify::new());

    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(GatedExecutor {
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
        )
        .await
        .expect("register session with executor");

    let (outcome, handle) = adapter
        .accept_input_with_completion(&sid, make_prompt("commit races unregister"))
        .await
        .expect("accept input");
    assert!(outcome.is_accepted());
    let handle = handle.expect("accepted input should produce a completion handle");

    // Deterministic interleaving: the run is in-flight (executor inside
    // apply) when unregister starts.
    wait_for_flag(&entered, "executor should enter apply").await;
    let unregister = {
        let adapter = Arc::clone(&adapter);
        let sid = sid.clone();
        tokio::spawn(async move { adapter.unregister_session(&sid).await })
    };
    // Give unregister time to reach the teardown seam, then let the run
    // commit.
    tokio::time::sleep(Duration::from_millis(50)).await;
    release.notify_one();

    tokio::time::timeout(Duration::from_secs(5), unregister)
        .await
        .expect("unregister must not hang")
        .expect("unregister task must not panic")
        .expect("unregister should complete cleanly");

    let result = tokio::time::timeout(Duration::from_secs(5), handle.wait())
        .await
        .expect("completion waiter must resolve");
    match result {
        Ok(meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult) => {}
        other => panic!(
            "waiters must observe the committed outcome, never an authority \
             error for a committed turn; got {other:?}"
        ),
    }

    assert!(
        !adapter.contains_session(&sid).await,
        "unregister must remove the session entry after the drain completes"
    );
}

/// Worklist site 2: a comms-drain exit observation arriving after teardown
/// is a legitimate interleaving, not an error. The dispatch layer returns a
/// typed benign outcome (D2b) once the sessions-map entry is gone.
///
/// EXPECTED RED UNTIL STAGE B: today the single-shot UnregisterSession is
/// guard-rejected (entry never removed), and a removed entry surfaces as
/// `RuntimeDriverError::NotReady` to the caller.
#[tokio::test]
async fn shell_notify_drain_exited_after_teardown_is_benign() {
    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = CoreSessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");

    adapter
        .unregister_session(&sid)
        .await
        .expect("session should unregister cleanly");
    assert!(
        !adapter.contains_session(&sid).await,
        "unregister must remove the session entry"
    );

    let outcome = adapter
        .notify_comms_drain_exited(&sid, DrainExitReason::IdleTimeout)
        .await;
    assert!(
        outcome.is_ok(),
        "a post-teardown drain-exit observation is benign by design; it must \
         surface as a typed no-op, not an error: got {outcome:?}"
    );
}

/// A call that joins an unregister already in progress keeps the
/// disposition that unregister began with, and a host reads the disposition
/// that applies from the unregister's durable progress on the session
/// runtime's lifecycle row: a requeue unregister, held open by the run in
/// flight, still reports its requeue max age (and no keep) after a stop
/// call joined it.
#[tokio::test]
async fn a_joined_unregister_reports_the_disposition_it_began_with() {
    use meerkat_runtime::store::{MachineLifecycleObservation, RuntimeStore};
    use meerkat_runtime::{
        InMemoryRuntimeStore, LogicalRuntimeId, RuntimeSessionUnregisterAdmission,
        UnregisterQueuedInputs,
    };

    let store = Arc::new(InMemoryRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store) as Arc<dyn RuntimeStore>)
            .expect("persistent machine"),
    );
    let sid = CoreSessionId::new();
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(Notify::new());
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(GatedExecutor {
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
        )
        .await
        .expect("register session with executor");
    let (outcome, _completion) = adapter
        .accept_input_with_completion(&sid, make_prompt("holds the unregister open"))
        .await
        .expect("accept input");
    assert!(outcome.is_accepted());
    wait_for_flag(&entered, "executor should enter apply").await;

    let registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("the session is registered");
    let began = adapter
        .observe_unregister_session_registration_with_queued_inputs_if_current(
            &registration,
            UnregisterQueuedInputs::Requeue {
                max_age: Duration::from_secs(90),
            },
        )
        .await
        .expect("the requeue unregister begins");
    assert!(
        matches!(began, RuntimeSessionUnregisterAdmission::Pending(_)),
        "the run in flight holds the requeue unregister open"
    );
    let joined = adapter
        .observe_unregister_session_registration_with_queued_inputs_if_current(
            &registration,
            UnregisterQueuedInputs::Stop,
        )
        .await
        .expect("the stop call joins it");
    assert!(
        matches!(joined, RuntimeSessionUnregisterAdmission::Pending(_)),
        "the stop call joined the unregister in progress"
    );

    let runtime_id = LogicalRuntimeId::for_session(&sid);
    let progress = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let MachineLifecycleObservation::Decoded { record, .. } = store
                .observe_machine_lifecycle(&runtime_id)
                .await
                .expect("observe the lifecycle row")
                && let Some(progress) = record.unregister_progress()
            {
                return progress.clone();
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the unregister's durable progress is on the lifecycle row");
    assert_eq!(
        progress.requeue_max_age_ms(),
        Some(90_000),
        "the requeue the unregister began with applies, not the joining stop"
    );
    assert!(!progress.keeps_recovered_inputs());

    release.notify_one();
    tokio::time::timeout(Duration::from_secs(5), async {
        while adapter.contains_session(&sid).await {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the unregister completes once the run returns");
}

/// The caller that starts or joins an unregister reads the disposition the
/// machine recorded for it from its own answer, without polling: the
/// unregister's owned worker publishes it to every observer as soon as the
/// machine began the unregister, and the until-terminal call answers it once
/// the unregister completed. It is the machine's record, never a request: a
/// keep on a registration that served live work reports the stop the machine
/// recorded, and a stop call that joins a requeue in progress reports the
/// requeue (and the reverse). A registration that is no longer current
/// reports nothing.
#[tokio::test]
async fn the_caller_that_starts_or_joins_an_unregister_reads_the_recorded_disposition() {
    use meerkat_runtime::{RuntimeSessionUnregisterAdmission, UnregisterQueuedInputs};

    let requeue = UnregisterQueuedInputs::Requeue {
        max_age: Duration::from_secs(90),
    };

    // A requeue call that starts the unregister reports the requeue the
    // machine recorded; afterwards the registration is no longer current.
    let adapter = MeerkatMachine::ephemeral();
    let sid = CoreSessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("the session is registered");
    assert_eq!(
        adapter
            .unregister_session_registration_until_terminal_reporting_queued_inputs_if_current(
                &registration,
                requeue,
            )
            .await
            .expect("the requeue unregister completes"),
        Some(requeue)
    );
    assert!(!adapter.contains_session(&sid).await);
    assert_eq!(
        adapter
            .unregister_session_registration_until_terminal_reporting_queued_inputs_if_current(
                &registration,
                UnregisterQueuedInputs::Stop,
            )
            .await
            .expect("a registration that is no longer current answers"),
        None,
        "nothing was started or joined"
    );

    // A keep on a registration that served live work: the machine recorded
    // a stop, and that is what the call reports.
    let adapter = MeerkatMachine::ephemeral();
    let sid = CoreSessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let (outcome, _completion) = adapter
        .accept_input_with_completion(&sid, make_prompt("live work"))
        .await
        .expect("accept input");
    assert!(outcome.is_accepted());
    let registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("the session is registered");
    assert_eq!(
        adapter
            .unregister_session_registration_until_terminal_reporting_queued_inputs_if_current(
                &registration,
                UnregisterQueuedInputs::Keep,
            )
            .await
            .expect("the keep unregister completes"),
        Some(UnregisterQueuedInputs::Stop),
        "the stop the machine recorded, not the keep the call asked for"
    );

    // A call that joins an unregister the run in flight holds open reports
    // the disposition the machine recorded for the unregister it joined.
    for (began, joining) in [
        (requeue, UnregisterQueuedInputs::Stop),
        (UnregisterQueuedInputs::Stop, requeue),
    ] {
        let adapter = Arc::new(MeerkatMachine::ephemeral());
        let sid = CoreSessionId::new();
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(Notify::new());
        adapter
            .register_session_with_executor(
                sid.clone(),
                Box::new(GatedExecutor {
                    entered: Arc::clone(&entered),
                    release: Arc::clone(&release),
                }),
            )
            .await
            .expect("register session with executor");
        let (outcome, _completion) = adapter
            .accept_input_with_completion(&sid, make_prompt("holds the unregister open"))
            .await
            .expect("accept input");
        assert!(outcome.is_accepted());
        wait_for_flag(&entered, "executor should enter apply").await;
        let registration = adapter
            .current_session_registration_witness(&sid)
            .await
            .expect("the session is registered");

        let RuntimeSessionUnregisterAdmission::Pending(started) = adapter
            .observe_unregister_session_registration_with_queued_inputs_if_current(
                &registration,
                began,
            )
            .await
            .expect("the unregister begins")
        else {
            panic!("the run in flight holds the {began:?} unregister open");
        };
        let RuntimeSessionUnregisterAdmission::Pending(mut joined) = adapter
            .observe_unregister_session_registration_with_queued_inputs_if_current(
                &registration,
                joining,
            )
            .await
            .expect("the call joins the unregister in progress")
        else {
            panic!("the {joining:?} call joins the {began:?} unregister in progress");
        };

        release.notify_one();
        tokio::time::timeout(Duration::from_secs(5), joined.wait_for_result())
            .await
            .expect("the unregister completes once the run returns")
            .expect("the unregister succeeds");
        assert_eq!(
            joined.queued_inputs(),
            Some(began),
            "a {joining:?} call that joined a {began:?} unregister reports the one recorded"
        );
        assert_eq!(
            started.queued_inputs(),
            Some(began),
            "and so does the starter"
        );
        assert!(!adapter.contains_session(&sid).await);
    }
}

/// An unserved attachment's abort begins its unregister with the keep it
/// asks for, which the machine records for a registration that served no
/// live work. A requeue call racing that abort starts or joins the same
/// unregister and reports the keep the machine recorded, not its requeue:
/// it waits for the session's mutation gate, which the pending attachment
/// holds until its abort has begun the unregister.
#[tokio::test]
async fn a_requeue_call_on_an_unserved_attachments_unregister_reports_the_recorded_keep() {
    use meerkat_runtime::{EnsureRuntimeExecutorAttachment, UnregisterQueuedInputs};

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = CoreSessionId::new();
    let pending = match adapter
        .ensure_session_with_executor_factory(sid.clone(), |_witness| {
            Box::new(GatedExecutor {
                entered: Arc::new(AtomicBool::new(false)),
                release: Arc::new(Notify::new()),
            })
        })
        .await
        .expect("prepare an exact attachment")
    {
        EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
        EnsureRuntimeExecutorAttachment::Existing(witness) => {
            panic!("a fresh session returned an existing attachment {witness:?}")
        }
    };
    let registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("the session is registered");

    let mut reporting = Box::pin(
        adapter.unregister_session_registration_until_terminal_reporting_queued_inputs_if_current(
            &registration,
            UnregisterQueuedInputs::Requeue {
                max_age: Duration::from_secs(90),
            },
        ),
    );
    // The call waits for the mutation gate the pending attachment holds.
    assert!(futures::poll!(reporting.as_mut()).is_pending());
    let (aborted, reported) = tokio::join!(pending.abort(), reporting);
    aborted.expect("the unserved attachment aborts");
    assert_eq!(
        reported.expect("the requeue call completes"),
        Some(UnregisterQueuedInputs::Keep),
        "the keep the machine recorded for the unserved attachment"
    );
    assert!(!adapter.contains_session(&sid).await);
}

/// A host's graceful shutdown asks to requeue a session whose executor
/// attachment is still pending, on a registration that already served live
/// work. Its unregister waits for the session's mutation gate, which the
/// pending attachment holds until its abort begins the unregister with the
/// keep an unserved attachment asks for; the machine records a stop for a
/// registration that served live work. The shutdown call then holds the
/// unregister's coordinator, the attachment's abort joins it, and the
/// shutdown reports the recorded stop, not its requeue.
#[tokio::test]
async fn a_graceful_requeue_on_a_pending_attachment_reports_the_recorded_stop() {
    use meerkat_runtime::{EnsureRuntimeExecutorAttachment, UnregisterQueuedInputs};

    let adapter = Arc::new(MeerkatMachine::ephemeral());
    let sid = CoreSessionId::new();
    adapter
        .register_session(sid.clone())
        .await
        .expect("register session");
    let (outcome, _completion) = adapter
        .accept_input_with_completion(&sid, make_prompt("live work"))
        .await
        .expect("accept input");
    assert!(outcome.is_accepted());
    let pending = match adapter
        .ensure_session_with_executor_factory(sid.clone(), |_witness| {
            Box::new(GatedExecutor {
                entered: Arc::new(AtomicBool::new(false)),
                release: Arc::new(Notify::new()),
            })
        })
        .await
        .expect("attach an executor")
    {
        EnsureRuntimeExecutorAttachment::Pending(pending) => pending,
        EnsureRuntimeExecutorAttachment::Existing(witness) => {
            panic!("the registration had no attachment yet: {witness:?}")
        }
    };

    // The graceful shutdown resolves the session's registration by its id.
    let registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("the session is registered");
    let mut shutdown = Box::pin(
        adapter.unregister_session_registration_until_terminal_reporting_queued_inputs_if_current(
            &registration,
            UnregisterQueuedInputs::Requeue {
                max_age: Duration::from_secs(90),
            },
        ),
    );
    assert!(
        futures::poll!(shutdown.as_mut()).is_pending(),
        "the shutdown waits for the pending attachment's mutation gate"
    );
    let (aborted, reported) = tokio::join!(pending.abort(), shutdown);
    aborted.expect("the pending attachment aborts");
    assert_eq!(
        reported.expect("the shutdown completes"),
        Some(UnregisterQueuedInputs::Stop),
        "the stop the machine recorded, not the requeue the shutdown asked for"
    );
    assert!(!adapter.contains_session(&sid).await);
}

/// A prompt offered to a persistent session while its registration drains
/// for a graceful unregister that requeues is refused at admission as not
/// ready: it is not accepted and then ended by the stop. The order is seeded,
/// not timed: run 1 is held inside the executor, the requeue unregister
/// begins and its progress is on the lifecycle row (the registration
/// drains), and prompt 2 is offered then, before run 1 is released.
#[tokio::test]
async fn a_prompt_offered_while_a_requeue_unregister_drains_is_refused() {
    use meerkat_runtime::store::{MachineLifecycleObservation, RuntimeStore};
    use meerkat_runtime::{
        InMemoryRuntimeStore, LogicalRuntimeId, RuntimeDriverError, SessionServiceRuntimeExt,
        UnregisterQueuedInputs,
    };

    const BOUND: Duration = Duration::from_secs(30);

    let store = Arc::new(InMemoryRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store) as Arc<dyn RuntimeStore>)
            .expect("persistent machine"),
    );
    let sid = CoreSessionId::new();
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(Notify::new());
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(GatedExecutor {
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
        )
        .await
        .expect("register session with executor");
    let (first_outcome, _first_completion) = adapter
        .accept_input_with_completion(&sid, make_prompt("run 1, held in the executor"))
        .await
        .expect("accept prompt 1");
    assert!(first_outcome.is_accepted());
    wait_for_flag(&entered, "executor should enter apply").await;

    // The requeue unregister begins; run 1 holds it open, and its durable
    // progress on the lifecycle row shows the registration drains.
    let registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("the session is registered");
    adapter
        .observe_unregister_session_registration_with_queued_inputs_if_current(
            &registration,
            UnregisterQueuedInputs::Requeue {
                max_age: Duration::from_secs(90),
            },
        )
        .await
        .expect("the requeue unregister begins");
    let runtime_id = LogicalRuntimeId::for_session(&sid);
    tokio::time::timeout(BOUND, async {
        loop {
            if let MachineLifecycleObservation::Decoded { record, .. } = store
                .observe_machine_lifecycle(&runtime_id)
                .await
                .expect("observe the lifecycle row")
                && record.unregister_progress().is_some()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the unregister's durable progress is on the lifecycle row");

    // Prompt 2 is offered while the registration drains, before the stop
    // classifies anything (run 1 is still inside the executor).
    let admission = adapter
        .accept_input_with_completion(
            &sid,
            make_prompt("prompt 2, offered while the registration drains"),
        )
        .await;
    assert!(
        matches!(admission, Err(RuntimeDriverError::NotReady { .. })),
        "a prompt offered while the registration drains is refused as not ready: {:?}",
        admission.as_ref().map(|(outcome, _)| outcome)
    );
    let active = adapter
        .list_active_inputs(&sid)
        .await
        .expect("the draining session's active inputs");
    assert_eq!(
        active.len(),
        1,
        "the refused prompt is not among the session's inputs: only run 1's is active"
    );

    release.notify_one();
    tokio::time::timeout(BOUND, async {
        while adapter.contains_session(&sid).await {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the unregister completes once run 1 returns");
}

/// A prompt offered to a persistent session right after a graceful
/// unregister that requeues returned, before anything registered the session
/// again, is refused at admission: the session is gone, and nothing is
/// accepted into it. What the stop kept is untouched by the refused offer:
/// the prompt that was queued behind run 1 is on the store, queued, with its
/// requeue mark, and its waiter was told that it stays queued across the
/// stop. The order is seeded: the prompt queued behind run 1 is accepted
/// while the executor holds run 1, the unregister runs to its end, and only
/// then is prompt 2 offered.
#[tokio::test]
async fn a_prompt_offered_right_after_a_requeue_unregister_returned_is_refused() {
    use meerkat_runtime::completion::CompletionWaitError;
    use meerkat_runtime::store::RuntimeStore;
    use meerkat_runtime::{
        AcceptOutcome, InMemoryRuntimeStore, InputLifecycleState, RuntimeDriverError, RuntimeState,
        SessionServiceRuntimeExt, UnregisterQueuedInputs,
    };

    const BOUND: Duration = Duration::from_secs(30);

    let store = Arc::new(InMemoryRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store) as Arc<dyn RuntimeStore>)
            .expect("persistent machine"),
    );
    let sid = CoreSessionId::new();
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(Notify::new());
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(GatedExecutor {
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
        )
        .await
        .expect("register session with executor");
    let (first_outcome, _first_completion) = adapter
        .accept_input_with_completion(&sid, make_prompt("run 1, held in the executor"))
        .await
        .expect("accept prompt 1");
    assert!(first_outcome.is_accepted());
    wait_for_flag(&entered, "executor should enter apply").await;
    let (kept_outcome, kept_completion) = adapter
        .accept_input_with_completion(&sid, make_prompt("queued behind run 1, kept by the stop"))
        .await
        .expect("accept the prompt queued behind run 1");
    let AcceptOutcome::Accepted {
        input_id: kept_id, ..
    } = kept_outcome
    else {
        panic!("the prompt queued behind run 1 is accepted");
    };

    // The requeue unregister, to its end.
    let registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("the session is registered");
    adapter
        .observe_unregister_session_registration_with_queued_inputs_if_current(
            &registration,
            UnregisterQueuedInputs::Requeue {
                max_age: Duration::from_secs(90),
            },
        )
        .await
        .expect("the requeue unregister begins");
    release.notify_one();
    tokio::time::timeout(BOUND, async {
        while adapter.contains_session(&sid).await {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the unregister completes once run 1 returns");

    // What the stop kept.
    let kept_waited = tokio::time::timeout(
        BOUND,
        kept_completion
            .expect("the queued prompt has a waiter")
            .wait(),
    )
    .await
    .expect("the queued prompt's waiter is answered");
    assert!(
        matches!(
            kept_waited,
            Err(CompletionWaitError::RequeuedAcrossStop { .. })
        ),
        "the queued prompt's waiter is told that it stays queued across the stop: \
         {kept_waited:?}"
    );
    let kept_record = adapter
        .input_state(&sid, &kept_id)
        .await
        .expect("read the queued prompt's record")
        .expect("the queued prompt's record is on the store");
    assert_eq!(kept_record.seed.phase, InputLifecycleState::Queued);
    assert!(
        kept_record.state.stop_requeue.is_some(),
        "the kept prompt carries the stop's requeue mark"
    );

    // Prompt 2 is offered now, and nothing registered the session again.
    let admission = adapter
        .accept_input_with_completion(
            &sid,
            make_prompt("prompt 2, offered right after the unregister returned"),
        )
        .await;
    assert!(
        matches!(
            admission,
            Err(RuntimeDriverError::NotReady {
                state: RuntimeState::Destroyed
            })
        ),
        "a prompt offered to the unregistered session is refused as not ready: {:?}",
        admission.as_ref().map(|(outcome, _)| outcome)
    );
    assert!(
        !adapter.contains_session(&sid).await,
        "the refused offer registers nothing"
    );
    let kept_after = adapter
        .input_state(&sid, &kept_id)
        .await
        .expect("read the queued prompt's record after the refused offer")
        .expect("the queued prompt's record is still on the store");
    assert_eq!(kept_after.seed.phase, InputLifecycleState::Queued);
    assert!(
        kept_after.state.stop_requeue.is_some(),
        "the refused offer leaves the kept prompt's requeue mark"
    );
}

/// Executor whose every run answers that the session it was registered for
/// is unavailable and that its registration must be torn down.
struct SessionUnavailableExecutor {
    entered: Arc<AtomicBool>,
}

#[async_trait::async_trait]
impl CoreExecutor for SessionUnavailableExecutor {
    async fn apply(
        &mut self,
        _run_id: RunId,
        _primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        self.entered.store(true, Ordering::SeqCst);
        Err(CoreExecutorError::teardown_required(
            meerkat_core::lifecycle::core_executor::CoreExecutorTeardownReason::SessionUnavailable,
            "the session this executor was registered for is not available",
        ))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }
}

/// PIN of today's end, and a stated limit: an input that a graceful
/// unregister that requeues kept as a QUEUED prompt, whose waiter was told
/// that it stays queued, is not kept when the session's next registration
/// cannot run it. That registration runs the prompt as a new run (staging
/// clears the stop's mark); its executor answers the run with "teardown
/// required: the session is unavailable"; the failed run's input goes back
/// to its lane, and the teardown that follows ends it as stopped.
///
/// A run that was kept at a committed round and is RESUMED by the next
/// registration is kept across such a teardown (rowed with the runtime's
/// resumed-run rows). A prompt that runs fresh is not; this row pins that
/// end.
///
/// The order is seeded by facts: the prompt is queued behind a run the
/// executor holds, the requeue unregister runs to its end, the waiter's
/// answer and the stored record are read, the session registers again with
/// the executor that requires teardown, and the row waits until that
/// executor was entered and the registration is gone.
#[tokio::test]
async fn a_kept_queued_prompt_that_runs_fresh_ends_stopped_at_a_teardown_for_a_missing_session() {
    use meerkat_runtime::completion::CompletionWaitError;
    use meerkat_runtime::store::RuntimeStore;
    use meerkat_runtime::{
        AcceptOutcome, InMemoryRuntimeStore, InputLifecycleState, SessionServiceRuntimeExt,
        UnregisterQueuedInputs,
    };

    const BOUND: Duration = Duration::from_secs(30);

    let store = Arc::new(InMemoryRuntimeStore::new());
    let adapter = Arc::new(
        MeerkatMachine::persistent_without_blobs(Arc::clone(&store) as Arc<dyn RuntimeStore>)
            .expect("persistent machine"),
    );
    let sid = CoreSessionId::new();
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(Notify::new());
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(GatedExecutor {
                entered: Arc::clone(&entered),
                release: Arc::clone(&release),
            }),
        )
        .await
        .expect("register session with executor");
    let (first_outcome, _first_completion) = adapter
        .accept_input_with_completion(&sid, make_prompt("run 1, held in the executor"))
        .await
        .expect("accept prompt 1");
    assert!(first_outcome.is_accepted());
    wait_for_flag(&entered, "executor should enter apply").await;
    let (kept_outcome, kept_completion) = adapter
        .accept_input_with_completion(&sid, make_prompt("queued behind run 1, kept by the stop"))
        .await
        .expect("accept the prompt queued behind run 1");
    let AcceptOutcome::Accepted {
        input_id: kept_id, ..
    } = kept_outcome
    else {
        panic!("the prompt queued behind run 1 is accepted");
    };

    // The requeue unregister, to its end: the queued prompt is kept and its
    // waiter is told so.
    let registration = adapter
        .current_session_registration_witness(&sid)
        .await
        .expect("the session is registered");
    adapter
        .observe_unregister_session_registration_with_queued_inputs_if_current(
            &registration,
            UnregisterQueuedInputs::Requeue {
                max_age: Duration::from_secs(90),
            },
        )
        .await
        .expect("the requeue unregister begins");
    release.notify_one();
    tokio::time::timeout(BOUND, async {
        while adapter.contains_session(&sid).await {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the unregister completes once run 1 returns");
    let kept_waited = tokio::time::timeout(
        BOUND,
        kept_completion
            .expect("the queued prompt has a waiter")
            .wait(),
    )
    .await
    .expect("the queued prompt's waiter is answered");
    assert!(
        matches!(
            kept_waited,
            Err(CompletionWaitError::RequeuedAcrossStop { .. })
        ),
        "the queued prompt's waiter is told that it stays queued across the stop: \
         {kept_waited:?}"
    );
    let kept_record = adapter
        .input_state(&sid, &kept_id)
        .await
        .expect("read the kept prompt's record")
        .expect("the kept prompt's record is on the store");
    assert_eq!(kept_record.seed.phase, InputLifecycleState::Queued);
    assert!(
        kept_record.state.stop_requeue.is_some(),
        "the kept prompt carries the stop's requeue mark"
    );

    // The session's next registration cannot run it: its executor requires
    // teardown, and the teardown ends the registration.
    let entered_again = Arc::new(AtomicBool::new(false));
    adapter
        .register_session_with_executor(
            sid.clone(),
            Box::new(SessionUnavailableExecutor {
                entered: Arc::clone(&entered_again),
            }),
        )
        .await
        .expect("the session registers again on the same store");
    tokio::time::timeout(BOUND, async {
        while !entered_again.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the next registration runs the kept prompt");
    tokio::time::timeout(BOUND, async {
        while adapter.contains_session(&sid).await {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the required teardown ends the registration");

    let kept_after = adapter
        .input_state(&sid, &kept_id)
        .await
        .expect("read the kept prompt's record after the teardown")
        .expect("the kept prompt's record is still on the store");
    assert_eq!(
        (kept_after.seed.phase, kept_after.seed.terminal_outcome),
        (
            InputLifecycleState::Abandoned,
            Some(
                meerkat_runtime::input_state::InputTerminalOutcome::Abandoned {
                    reason: meerkat_runtime::input_state::InputAbandonReason::Stopped,
                }
            ),
        ),
        "a kept queued prompt that ran as a new run ends as stopped at the teardown its run \
         required"
    );
}
