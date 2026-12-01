//! SessionServiceRuntimeExt — v9 runtime extension for SessionService.
//!
//! This trait extends the existing SessionService with runtime-specific
//! operations. It lives in meerkat-runtime (NOT in core) to maintain
//! the separation: core owns SessionService, runtime owns runtime extensions.

use meerkat_core::lifecycle::{InputId, RunId};
use meerkat_core::types::SessionId;

use crate::accept::AcceptOutcome;
use crate::completion::CompletionHandle;
use crate::completion::CompletionOutcome;
use crate::input::Input;
use crate::input_state::StoredInputState;
use crate::meerkat_machine_types::{
    ImageOperationRoutingRequest, ImageOperationRoutingResult, SessionLlmReconfigureReport,
    SessionLlmReconfigureRequest, SwitchTurnRequest,
};
use crate::runtime_state::RuntimeState;
use crate::terminal_status::{
    InteractionSelector, InteractionTerminalReport, RunTerminalReport, Sourced,
};
use crate::traits::{ResetReport, RetireReport, RuntimeDriverError};

/// v9 runtime extensions for SessionService.
///
/// This branch is runtime-backed only: every implementation is a v9
/// runtime surface, so the methods below are unconditionally available.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait SessionServiceRuntimeExt: Send + Sync {
    /// Accept an input for a session.
    async fn accept_input(
        &self,
        session_id: &SessionId,
        input: Input,
    ) -> Result<AcceptOutcome, RuntimeDriverError>;

    /// Accept an input and optionally return a completion handle that resolves
    /// when the admitted work reaches a terminal runtime outcome.
    async fn accept_input_with_completion(
        &self,
        session_id: &SessionId,
        input: Input,
    ) -> Result<(AcceptOutcome, Option<CompletionHandle>), RuntimeDriverError>;

    /// A deduplicate-only admission. When an input was admitted earlier under
    /// `input`'s idempotency key, it answers as
    /// [`Self::accept_input_with_completion`] does for that replay:
    /// [`AcceptOutcome::Deduplicated`], with the earlier input's live
    /// completion handle, or none once that input is terminal. Otherwise it
    /// refuses with [`RuntimeDriverError::NoExistingAdmission`] and admits
    /// nothing: an input without an idempotency key, and one whose earlier
    /// admission's binding is gone (a row that recovery discarded, a
    /// store-less runtime's archived input), are never admitted fresh. The
    /// runtime decides it where it decides deduplication, so the binding is
    /// seen or not, never both.
    ///
    /// The default refuses: an implementation that cannot decide it inside
    /// its admission never admits fresh.
    async fn accept_existing_input_with_completion(
        &self,
        session_id: &SessionId,
        input: Input,
    ) -> Result<(AcceptOutcome, Option<CompletionHandle>), RuntimeDriverError> {
        let _ = session_id;
        Err(crate::accept::no_existing_admission(&input))
    }

    /// Get the runtime state for a session.
    async fn runtime_state(
        &self,
        session_id: &SessionId,
    ) -> Result<RuntimeState, RuntimeDriverError>;

    /// Get the runtime-owned resolved LLM capability surface for a session.
    async fn resolved_session_llm_capabilities(
        &self,
        _session_id: &SessionId,
    ) -> Result<Option<crate::meerkat_machine_types::SessionLlmCapabilitySurface>, RuntimeDriverError>
    {
        Err(RuntimeDriverError::Internal(
            "resolved session llm capabilities are not implemented by this runtime adapter".into(),
        ))
    }

    /// Retire a session's runtime.
    async fn retire_runtime(
        &self,
        session_id: &SessionId,
    ) -> Result<RetireReport, RuntimeDriverError>;

    /// Reset a session's runtime.
    async fn reset_runtime(
        &self,
        session_id: &SessionId,
    ) -> Result<ResetReport, RuntimeDriverError>;

    /// Get the state of a specific input, bundled with its DSL-owned seed
    /// (phase / run association / boundary sequence).
    async fn input_state(
        &self,
        session_id: &SessionId,
        input_id: &InputId,
    ) -> Result<Option<StoredInputState>, RuntimeDriverError>;

    /// Return the exact rich public completion previously selected for this
    /// input, without registering a waiter or reviving an unregistered runtime.
    /// Inputs archived out of an attached runtime are read from the same
    /// durable receipt authority used after runtime teardown.
    ///
    /// `Ok(None)` means an admitted input has no finalized receipt yet,
    /// including the durable pre-finalization window. A terminal the machine
    /// reached through a transition that stages no receipt (superseded or
    /// coalesced by a later admission, consumed on accept, cancelled by
    /// member-host boot revival, abandoned at the stage-attempt cap after a
    /// failed batch start) fails
    /// [`RuntimeDriverError::InputTerminalWithoutReceipt`]: no public
    /// completion exists for it. This is the classification
    /// `MeerkatMachine::input_terminal_receipt` reports as
    /// `TerminalWithoutReceipt` for the same row. A terminal 0.8.10 row whose
    /// rich result was never recorded is repair-blocked rather than reported
    /// as retryable absence, and any other terminal row without a receipt is
    /// `RecoveryCorruption`. `InputTerminalOutcome::Consumed` is not evidence
    /// for any particular public completion class.
    async fn input_terminal_completion(
        &self,
        session_id: &SessionId,
        input_id: &InputId,
    ) -> Result<Option<CompletionOutcome>, RuntimeDriverError>;

    /// Resolve a caller-supplied idempotency key to its admitted input and
    /// return that input's stored state (terminal outcome, last run id,
    /// boundary sequence).
    ///
    /// This is the durable reconciliation query for interrupted work: the
    /// machine-owned idempotency binding and the input's terminal facts
    /// survive restart (persistent runtimes re-enter them on recovery), so
    /// after re-registering a session a host can ask "did the interaction I
    /// submitted under this key reach a terminal state, and which?" without
    /// keeping its own run journal. Read-only: never registers a binding.
    async fn input_state_by_idempotency_key(
        &self,
        session_id: &SessionId,
        idempotency_key: &str,
    ) -> Result<Option<StoredInputState>, RuntimeDriverError>;

    /// Durable-only witness for one caller-supplied idempotency key.
    ///
    /// Unlike [`Self::input_state_by_idempotency_key`], this never consults
    /// live machine state: `Some` means a committed row exists in the
    /// runtime's store-owned input index and therefore survives process
    /// restart, so a retry under the same key collapses onto it even on a
    /// fresh process. `None` means only that no such durable evidence is
    /// observable - a store-less (ephemeral) runtime always answers `None`
    /// because it retains nothing across restart.
    ///
    /// The default under-claims rather than over-claims: an adapter that
    /// cannot offer durable evidence must never be read as proof of
    /// durability. [`crate::bounded_submit::submit_bounded`] classifies an
    /// expired caller bound with this read.
    async fn durable_input_state_by_idempotency_key(
        &self,
        _session_id: &SessionId,
        _idempotency_key: &str,
    ) -> Result<Option<StoredInputState>, RuntimeDriverError> {
        Ok(None)
    }

    /// The historical admission of the keyed governed original `expected` on
    /// `session_id`, from the runtime's durable store alone: see
    /// [`crate::meerkat_machine::MeerkatMachine::durable_admitted_original`].
    /// It never consults live state and works for a session that is no
    /// longer registered.
    ///
    /// The default under-claims: an adapter that cannot read that durable
    /// evidence answers
    /// [`DurableAdmittedOriginalRefusal::Unavailable`](crate::meerkat_machine::DurableAdmittedOriginalRefusal::Unavailable),
    /// never absence.
    async fn durable_admitted_original(
        &self,
        _session_id: &SessionId,
        _expected: &Input,
    ) -> Result<
        crate::meerkat_machine::DurableAdmittedOriginal,
        crate::meerkat_machine::DurableAdmittedOriginalRefusal,
    > {
        Err(crate::meerkat_machine::DurableAdmittedOriginalRefusal::Unavailable)
    }

    /// Durable terminal-status query for one interaction.
    ///
    /// Registered sessions answer from live DSL truth; unregistered sessions
    /// on a machine with a persistent RuntimeStore answer from the durably
    /// committed input-state witnesses WITHOUT reviving the runtime. A
    /// never-admitted session id fails typed `NotFound`; unregistered
    /// sessions on a store-less (ephemeral) machine keep the `NotReady`
    /// class. `Ok(None)` means the session is known but no input matches the
    /// selector.
    async fn interaction_terminal_status(
        &self,
        session_id: &SessionId,
        selector: InteractionSelector,
    ) -> Result<Option<Sourced<InteractionTerminalReport>>, RuntimeDriverError>;

    /// Durable terminal-status query for a run.
    ///
    /// Evaluates the input-state witnesses whose `last_run_id` references
    /// `run_id` (live snapshot when registered, durable store rows
    /// otherwise) through the canonical pure evaluator. An unknown run on a
    /// known session reports `NoDurableWitness` — callers must not read that
    /// as `Failed` (re-staging rebinds `last_run_id`).
    async fn run_terminal_status(
        &self,
        session_id: &SessionId,
        run_id: &RunId,
    ) -> Result<Sourced<RunTerminalReport>, RuntimeDriverError>;

    /// List all active (non-terminal) inputs for a session.
    async fn list_active_inputs(
        &self,
        session_id: &SessionId,
    ) -> Result<Vec<InputId>, RuntimeDriverError>;

    /// One session's inputs as typed rows without content: every input that
    /// has not ended, and the `ended_tail` inputs that ended most recently
    /// (at most [`SESSION_INPUTS_ENDED_TAIL_MAX`](crate::session_inputs::SESSION_INPUTS_ENDED_TAIL_MAX)),
    /// with counts per origin peer over the same rows.
    ///
    /// A registered session answers from the live runtime; an unregistered
    /// one on a machine with a persistent store answers from the durably
    /// committed rows without reviving the runtime, as the terminal-status
    /// reads do. The read changes nothing and decides nothing: whether the
    /// caller may see the session's inputs is the surface's decision.
    async fn list_session_inputs(
        &self,
        _session_id: &SessionId,
        _ended_tail: usize,
    ) -> Result<crate::session_inputs::SessionInputsRead, RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "the list of a session's inputs is not supported by this runtime adapter".into(),
        ))
    }

    /// What one input of a session answers and what it replaced, by typed
    /// ids: the delivery a peer message says it answers, the inputs that
    /// ended superseded by it (a sender's brief ends the same sender's
    /// earlier unread brief on its topic that way), and the input that took
    /// its own place if it ended superseded. `Ok(None)` when the session
    /// holds no row of that input.
    ///
    /// It is computed from [`Self::list_session_inputs`] with the largest
    /// tail and from [`Self::input_state`], so it answers wherever both
    /// do, reads no content beyond the signed `in_reply_to` of a peer
    /// message, and changes nothing. Whether the caller may see the
    /// session's inputs is the surface's decision; a surface that shows a
    /// caller only some rows computes the cause over those rows
    /// ([`SessionInputsRead::cause_of`](crate::session_inputs::SessionInputsRead::cause_of)):
    /// what the input replaced is then named only among those rows, and
    /// what took its place is the input's own recorded outcome, which its
    /// row already carries.
    async fn session_input_cause(
        &self,
        session_id: &SessionId,
        input_id: &InputId,
    ) -> Result<Option<crate::session_input_cause::SessionInputCause>, RuntimeDriverError> {
        let read = self
            .list_session_inputs(
                session_id,
                crate::session_inputs::SESSION_INPUTS_ENDED_TAIL_MAX,
            )
            .await?;
        let Some(mut cause) = read.cause_of(input_id) else {
            return Ok(None);
        };
        cause.answers = self
            .input_state(session_id, input_id)
            .await?
            .and_then(|stored| stored.state.persisted_input)
            .and_then(|input| match input {
                crate::input::Input::Peer(peer) => peer.in_reply_to,
                _ => None,
            });
        Ok(Some(cause))
    }

    /// Canonically reconfigure the LLM identity for a registered live session.
    async fn reconfigure_session_llm_identity(
        &self,
        session_id: &SessionId,
        request: SessionLlmReconfigureRequest,
    ) -> Result<SessionLlmReconfigureReport, RuntimeDriverError>;

    async fn configure_model_routing_baseline(
        &self,
        _session_id: &SessionId,
        _baseline_model: meerkat_core::lifecycle::run_primitive::ModelId,
        _realtime_capable: bool,
    ) -> Result<(), RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "model routing baseline is not supported by this runtime adapter".into(),
        ))
    }

    async fn session_model_routing_status(
        &self,
        _session_id: &SessionId,
    ) -> Result<meerkat_core::image_generation::SessionModelRoutingStatus, RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "model routing status is not supported by this runtime adapter".into(),
        ))
    }

    /// Switch a session's model, for a number of turns or until changed.
    ///
    /// A session that holds a reasoning effort level has the target looked
    /// at before the request is admitted
    /// ([`SessionLlmReconfigureHost::inspect_target_session_llm_identity`](crate::SessionLlmReconfigureHost::inspect_target_session_llm_identity)):
    /// a target that refuses the level is denied (`CapabilityPolicy`) and
    /// the session keeps its model and its level; a target that cannot be
    /// looked at fails the request with nothing staged and no denial
    /// recorded. The request is decided only while the session still holds
    /// the identity the target was judged against: if that identity changed
    /// meanwhile the request fails with nothing recorded, and can be made
    /// again. A finite request of a session whose identity the runtime does
    /// not hold yet first waits for the host's turn-finalization boundary
    /// and reads the identity under it; dropping that wait stages nothing.
    /// A session that holds no level, and a runtime without a reconfigure
    /// host, are admitted with no look at the target.
    ///
    /// An until-changed switch stays pending while its LLM reconfigure runs,
    /// and a switch that reaches the session while another one is pending is
    /// denied (`ScopedOverrideConflict`). Dropping the returned future before
    /// it resolves can leave the switch pending: later switches are then
    /// denied until the same request (the same `request_id`) is retried or
    /// the session is reloaded. A request that reuses the pending switch's
    /// `request_id` and cannot be accepted (a finite request, or one that is
    /// not approved, whose target cannot carry the session's transcript or
    /// whose target refuses the level the session holds)
    /// fails with an error and leaves the pending switch as it is. A denied
    /// `request_id` stays denied: a retry with it is answered with the
    /// recorded denial and changes nothing, so a switch requested again after
    /// a denial needs a new `request_id`. Callers must not make concurrent
    /// calls with the same `request_id`: the default turn-finalization
    /// boundary of [`SessionLlmReconfigureHost`](crate::SessionLlmReconfigureHost)
    /// is a no-op and does not serialize until-changed switches.
    async fn request_switch_turn(
        &self,
        _session_id: &SessionId,
        _request: SwitchTurnRequest,
    ) -> Result<meerkat_core::image_generation::SwitchTurnControlResult, RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "switch_turn is not supported by this runtime adapter".into(),
        ))
    }

    async fn admit_model_routing_assistant_turn(
        &self,
        _session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "model routing turn admission is not supported by this runtime adapter".into(),
        ))
    }

    /// Every committed handoff whose durable log entry has no terminal record.
    ///
    /// Reads the committed log and returns typed candidates. It answers only
    /// "what does the durable log still owe"; whether a candidate is actionable
    /// is decided by the realization seam, which additionally requires the
    /// originating run's committed boundary receipt.
    ///
    /// The default is an empty list because a runtime adapter that carries no
    /// durable session can never hold a committed handoff — that is a true
    /// answer, not a stub.
    async fn committed_model_routing_handoffs_awaiting_decision(
        &self,
        _session_id: &SessionId,
    ) -> Result<Vec<crate::meerkat_machine_types::CommittedModelRoutingHandoff>, RuntimeDriverError>
    {
        Ok(Vec::new())
    }

    /// Reconcile crash-window terminals and report what is still owed, from a
    /// SINGLE read of the committed log.
    ///
    /// The pre-dequeue seam runs on every lap for every session, so reading the
    /// durable log twice — once to reconcile, once to list pending — doubles a
    /// per-lap cost that is almost always answered "nothing to do". One read
    /// serves both, and it is the same read, so the two answers cannot disagree
    /// with each other.
    async fn reconcile_and_list_committed_model_routing_handoffs(
        &self,
        _session_id: &SessionId,
    ) -> Result<Vec<crate::meerkat_machine_types::CommittedModelRoutingHandoff>, RuntimeDriverError>
    {
        Ok(Vec::new())
    }

    /// Bring generated authority into agreement with durable terminals that
    /// were committed before the machine recorded them.
    ///
    /// The realization chain persists its durable terminal BEFORE marking the
    /// generated one, so a crash between those two steps leaves a request that
    /// is settled on disk and still `Imported`/`Claimed` in the machine. That
    /// request is invisible to the awaiting-decision seam — it owes nothing —
    /// so nothing would ever finish it.
    ///
    /// This drives ONLY the matching generated terminal from the exact durable
    /// record. It re-applies no identity and re-decides no denial: the durable
    /// record is the fact, and this is the machine catching up to it.
    ///
    /// The default reconciles nothing, matching the read default above.
    async fn reconcile_committed_model_routing_terminals(
        &self,
        _session_id: &SessionId,
    ) -> Result<(), RuntimeDriverError> {
        Ok(())
    }

    /// Realize one committed handoff while the caller already holds this
    /// session's turn-finalization boundary.
    ///
    /// Unlike the read above, the default here REFUSES: reaching it means a
    /// candidate was produced and then could not be acted on, and silently
    /// reporting success would strand the request forever.
    async fn realize_committed_model_routing_handoff_under_turn_finalization_boundary(
        &self,
        _session_id: &SessionId,
        _handoff: crate::meerkat_machine_types::CommittedModelRoutingHandoff,
    ) -> Result<crate::meerkat_machine_types::ModelRoutingHandoffRealization, RuntimeDriverError>
    {
        Err(RuntimeDriverError::Internal(
            "committed model-routing handoff realization is not supported by this runtime adapter"
                .into(),
        ))
    }

    async fn begin_image_operation(
        &self,
        _session_id: &SessionId,
        _request: ImageOperationRoutingRequest,
    ) -> Result<ImageOperationRoutingResult, RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "image operation routing is not supported by this runtime adapter".into(),
        ))
    }

    async fn deny_image_operation_plan(
        &self,
        _session_id: &SessionId,
        _operation_id: meerkat_core::image_generation::ImageOperationId,
        _reason: meerkat_core::image_generation::ImageOperationDenialReason,
    ) -> Result<meerkat_core::image_generation::ImageOperationPhase, RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "image operation plan denial is not supported by this runtime adapter".into(),
        ))
    }

    async fn activate_image_operation_override(
        &self,
        _session_id: &SessionId,
        _operation_id: meerkat_core::image_generation::ImageOperationId,
    ) -> Result<meerkat_core::image_generation::ImageOperationPhase, RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "image operation activation is not supported by this runtime adapter".into(),
        ))
    }

    async fn classify_image_operation_terminal(
        &self,
        _session_id: &SessionId,
        _operation_id: meerkat_core::image_generation::ImageOperationId,
        _observation: meerkat_core::image_generation::ImageProviderTerminalObservation,
        _provider_text: meerkat_core::image_generation::ProviderTextDisposition,
    ) -> Result<meerkat_core::image_generation::ImageOperationTerminalClass, RuntimeDriverError>
    {
        Err(RuntimeDriverError::Internal(
            "image operation terminal classification is not supported by this runtime adapter"
                .into(),
        ))
    }

    async fn complete_image_operation(
        &self,
        _session_id: &SessionId,
        _operation_id: meerkat_core::image_generation::ImageOperationId,
        _terminal: meerkat_core::image_generation::ImageOperationTerminalClass,
    ) -> Result<meerkat_core::image_generation::ImageOperationPhase, RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "image operation completion is not supported by this runtime adapter".into(),
        ))
    }

    async fn restore_image_operation_override(
        &self,
        _session_id: &SessionId,
        _operation_id: meerkat_core::image_generation::ImageOperationId,
    ) -> Result<meerkat_core::image_generation::ImageOperationPhase, RuntimeDriverError> {
        Err(RuntimeDriverError::Internal(
            "image operation restore is not supported by this runtime adapter".into(),
        ))
    }
}

/// Build the shared pre-dequeue realization handle for one runtime-backed
/// session.
///
/// This is the single implementation every runtime-backed surface returns.
/// Duplicating it per surface would let one skin quietly ship a session where a
/// committed handoff is never realized, and that failure is invisible: the
/// session simply keeps answering on the old model as if nothing was ever
/// requested.
///
/// It lives here, beside `MeerkatMachine`, rather than in the facade because it
/// needs only the machine and the session id — the machine already owns the
/// generated lifecycle, the boundary receipts, and the reconfigure host that
/// reads and writes the durable log. Keeping it here is also what lets the mob
/// provisioner return the same handle: mob depends on the runtime, but not on
/// the facade's `session-store` feature. The facade re-exports this function
/// and its `_with_host_runtime_check` variant, so
/// `meerkat::surface::persistent_runtime_pre_dequeue_handle` and that variant
/// remain the names every surface calls.
#[must_use]
pub fn persistent_runtime_pre_dequeue_handle(
    adapter: std::sync::Arc<crate::MeerkatMachine>,
    session_id: SessionId,
) -> std::sync::Arc<dyn meerkat_core::lifecycle::CoreExecutorPreDequeueHandle> {
    std::sync::Arc::new(RuntimeModelRoutingHandoffPreDequeueHandle {
        adapter,
        session_id,
        host_runtime_check: None,
    })
}

/// Build the shared pre-dequeue realization handle for one runtime-backed
/// session, with a surface's lost host runtime check as its precondition.
///
/// This is the handle `persistent_runtime_pre_dequeue_handle` builds, not a
/// second implementation: on every pass it asks `host_runtime_check` first.
/// When the check answers a refusal, the handle returns it as
/// `CoreExecutorError::control_failed_runtime` and realizes nothing.
/// Otherwise it realizes exactly as the handle without a check does. A
/// surface whose sessions run on the host's runtime supplies the check here
/// instead of wrapping the handle (see `PreDequeueHostRuntimeCheck`).
#[must_use]
pub fn persistent_runtime_pre_dequeue_handle_with_host_runtime_check(
    adapter: std::sync::Arc<crate::MeerkatMachine>,
    session_id: SessionId,
    host_runtime_check: std::sync::Arc<dyn PreDequeueHostRuntimeCheck>,
) -> std::sync::Arc<dyn meerkat_core::lifecycle::CoreExecutorPreDequeueHandle> {
    std::sync::Arc::new(RuntimeModelRoutingHandoffPreDequeueHandle {
        adapter,
        session_id,
        host_runtime_check: Some(host_runtime_check),
    })
}

/// A surface's check, asked by the shared pre-dequeue handle before it
/// realizes committed model-routing handoffs: whether the session's task
/// ended with the host's runtime it ran on.
///
/// A realization reconfigures the session's live actor. For a session whose
/// host's runtime stopped, that actor ended with the runtime, so the
/// realization would fail, and the runtime loop's cleanup would then end the
/// queued inputs as stopped. The check degrades the session's registration
/// first, so the loop leaves the queued inputs to the session's next
/// registration. A surface supplies it through
/// `persistent_runtime_pre_dequeue_handle_with_host_runtime_check`.
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
pub trait PreDequeueHostRuntimeCheck: Send + Sync {
    /// `None` while the session's task has not ended with its host's
    /// runtime: the handle then realizes as it does without a check.
    ///
    /// When the task did end with that runtime, the implementation degrades
    /// the session's registration to require a cold reload from durable
    /// state (as `PersistentSessionService::runtime_turn_lost_its_host_runtime`
    /// does) and answers the refusal's message. The handle returns it as
    /// `CoreExecutorError::control_failed_runtime` and realizes nothing.
    async fn lost_host_runtime_refusal(&self) -> Option<String>;
}

struct RuntimeModelRoutingHandoffPreDequeueHandle {
    adapter: std::sync::Arc<crate::MeerkatMachine>,
    session_id: SessionId,
    /// The surface's lost host runtime check, asked before anything else.
    host_runtime_check: Option<std::sync::Arc<dyn PreDequeueHostRuntimeCheck>>,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl meerkat_core::lifecycle::CoreExecutorPreDequeueHandle
    for RuntimeModelRoutingHandoffPreDequeueHandle
{
    async fn realize_committed_handoffs_under_turn_finalization_boundary(
        &self,
    ) -> Result<
        meerkat_core::lifecycle::CorePreDequeueOutcome,
        meerkat_core::lifecycle::CoreExecutorError,
    > {
        use meerkat_core::lifecycle::{CoreExecutorError, CorePreDequeueOutcome};

        // A session whose task ended with its host's runtime has no actor to
        // reconfigure: the surface's check degrades its registration and
        // answers the refusal, and nothing is realized.
        if let Some(check) = &self.host_runtime_check
            && let Some(refusal) = check.lost_host_runtime_refusal().await
        {
            return Err(CoreExecutorError::control_failed_runtime(refusal));
        }

        // One read of the committed log answers both questions: which terminals
        // the machine has not caught up to, and what is still owed. A settled
        // request never appears in the pending list, so reconciliation cannot
        // be gated on there being pending work.
        let pending = self
            .adapter
            .reconcile_and_list_committed_model_routing_handoffs(&self.session_id)
            .await
            .map_err(|error| CoreExecutorError::control_failed_runtime(error.to_string()))?;
        if pending.is_empty() {
            return Ok(CorePreDequeueOutcome::NothingPending);
        }
        let mut realized_any = false;
        for handoff in pending {
            let request_id = handoff.request_id;
            match self
                .adapter
                .realize_committed_model_routing_handoff_under_turn_finalization_boundary(
                    &self.session_id,
                    handoff,
                )
                .await
                .map_err(|error| {
                    // A failed realization must not let the pending input
                    // proceed under an identity the session was told to leave.
                    CoreExecutorError::control_failed_runtime(error.to_string())
                })? {
                crate::ModelRoutingHandoffRealization::Realized { .. }
                | crate::ModelRoutingHandoffRealization::Denied { .. } => realized_any = true,
                crate::ModelRoutingHandoffRealization::AlreadyExact => {}
                crate::ModelRoutingHandoffRealization::Held { reason } => {
                    return Err(CoreExecutorError::control_failed_runtime(format!(
                        "committed model-routing handoff {request_id:?} is held: {reason}"
                    )));
                }
            }
        }
        Ok(if realized_any {
            CorePreDequeueOutcome::Realized
        } else {
            CorePreDequeueOutcome::NothingPending
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Verify trait is object-safe
    fn _assert_object_safe(_: &dyn SessionServiceRuntimeExt) {}
}
