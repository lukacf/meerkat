use crate::error::MobError;
use crate::event::RemoteTurnObligationEvent;
use crate::ids::{AgentIdentity, FenceToken, Generation, RunId, StepId};
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use async_trait::async_trait;
use meerkat_core::service::TurnToolOverlay;
use meerkat_core::time_compat::Instant;
use meerkat_core::types::ContentInput;
use serde_json::Value;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, oneshot};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub struct ActorTurnTicket {
    pub(crate) run_id: RunId,
    pub(crate) completion_rx: Mutex<Option<oneshot::Receiver<FlowTurnOutcome>>>,
    pub(crate) bridge_handle: Mutex<Option<JoinHandle<()>>>,
}

/// Ticket for a REMOTE (placed-member) flow turn (§18 O1/O2, phase 6).
///
/// The terminal is resolved by the `RemoteFlowTicketRegistry` — fed by the
/// poll pump with the member's durable event rows and the journal
/// `turn_outcomes` sidecar — never by a local subscription bridge; there is
/// no `bridge_handle` to join, the watcher IS the registry.
pub struct RemoteTurnTicket {
    pub(crate) run_id: RunId,
    pub(crate) step_id: StepId,
    pub(crate) target: AgentIdentity,
    pub(crate) host_id: String,
    pub(crate) host_binding_generation: u64,
    pub(crate) member_session_id: String,
    pub(crate) generation: Generation,
    pub(crate) fence_token: FenceToken,
    pub(crate) dispatch_sequence: u64,
    /// The delivery / journal / obligation key (caller-minted uuid v7).
    pub(crate) input_id: String,
    pub(crate) completion_rx: Mutex<Option<oneshot::Receiver<FlowTurnOutcome>>>,
}

impl RemoteTurnTicket {
    // Losing the registry sender proves nothing about the host. Leave the
    // original input in custody for reconciliation. A failed turn outcome
    // here would let the flow consume a retry and dispatch a fresh input.
    fn completion_lost(&self) -> MobError {
        MobError::Internal(format!(
            "remote turn completion channel closed before terminal outcome for input {}",
            self.input_id
        ))
    }

    pub(super) async fn await_terminal(
        &self,
        timeout: Duration,
    ) -> Result<FlowTurnOutcome, MobError> {
        let receiver = self.completion_rx.lock().await.take().ok_or_else(|| {
            MobError::Internal("flow turn ticket cannot be awaited twice".to_string())
        })?;
        tokio::time::timeout(timeout, receiver)
            .await
            .map_err(|_| MobError::FlowTurnTimedOut)?
            .map_err(|_| self.completion_lost())
    }
}

#[derive(Clone)]
pub enum FlowTurnTicket {
    Actor(Arc<ActorTurnTicket>),
    Remote(Arc<RemoteTurnTicket>),
}

impl FlowTurnTicket {
    /// A remote delivery can return its terminal with the ticket. In
    /// particular, a certified rejection has no later journal row. Consume
    /// that exact receipt before waiting for anything else. A local ticket
    /// still needs its executor to join the subscription bridge.
    pub(super) async fn wait_for_terminal_or_cancel(
        &self,
        wait: impl Future<Output = Result<FlowTurnOutcome, MobError>>,
        cancel: &CancellationToken,
    ) -> Option<Result<FlowTurnOutcome, MobError>> {
        if let Self::Remote(ticket) = self {
            let mut slot = ticket.completion_rx.lock().await;
            if let Some(receiver) = slot.as_mut() {
                // Both a value and a closed sender consume the receiver.
                // Only Empty may pass the receiver to the ordinary waiter.
                let result = match receiver.try_recv() {
                    Ok(outcome) => Some(Ok(outcome)),
                    Err(oneshot::error::TryRecvError::Closed) => {
                        Some(Err(ticket.completion_lost()))
                    }
                    Err(oneshot::error::TryRecvError::Empty) => None,
                };
                if result.is_some() {
                    *slot = None;
                    return result;
                }
            }
        }
        tokio::select! {
            result = wait => Some(result),
            () = cancel.cancelled() => None,
        }
    }

    #[must_use]
    pub(crate) fn remote_obligation(&self) -> Option<RemoteTurnObligationEvent> {
        match self {
            Self::Actor(_) => None,
            Self::Remote(ticket) => Some(RemoteTurnObligationEvent {
                agent_identity: ticket.target.clone(),
                host_id: ticket.host_id.clone(),
                host_binding_generation: ticket.host_binding_generation,
                member_session_id: ticket.member_session_id.clone(),
                generation: ticket.generation,
                fence_token: ticket.fence_token,
                dispatch_sequence: ticket.dispatch_sequence,
                input_id: ticket.input_id.clone(),
                run_id: ticket.run_id.clone(),
                step_id: ticket.step_id.clone(),
            }),
        }
    }
}

impl fmt::Debug for FlowTurnTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Actor(_) => f.write_str("FlowTurnTicket::Actor(..)"),
            Self::Remote(ticket) => f
                .debug_struct("FlowTurnTicket::Remote")
                .field("target", &ticket.target)
                .field("input_id", &ticket.input_id)
                .finish_non_exhaustive(),
        }
    }
}

#[derive(Debug)]
pub enum FlowTurnOutcome {
    Completed {
        output: String,
        structured_output: Option<Value>,
    },
    Failed {
        reason: String,
        disposition: FlowTurnFailureDisposition,
    },
    Canceled,
}

/// Proof carried by a failed attempt. Only these two classes may consume a
/// retry budget: an observed host/local terminal, or an authenticated
/// rejection whose pre-admission/cancel path certifies no effect. Ambiguous
/// transport loss never becomes a `Failed` outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowTurnFailureDisposition {
    ObservedTerminal,
    CertifiedNoEffect {
        cause: meerkat_contracts::wire::supervisor_bridge::BridgeDeliveryRejectionCause,
    },
}

/// The shared meerkat-core classifier payload lowers 1:1 onto the flow-turn
/// outcome — the trivial From DEC-P6F-8's consumer #1 rides.
impl From<meerkat_core::turn_terminal::TurnTerminalOutcome> for FlowTurnOutcome {
    fn from(outcome: meerkat_core::turn_terminal::TurnTerminalOutcome) -> Self {
        match outcome {
            meerkat_core::turn_terminal::TurnTerminalOutcome::Completed {
                output,
                structured_output,
            } => Self::Completed {
                output,
                structured_output,
            },
            meerkat_core::turn_terminal::TurnTerminalOutcome::Failed { reason } => Self::Failed {
                reason,
                disposition: FlowTurnFailureDisposition::ObservedTerminal,
            },
        }
    }
}

#[derive(Debug)]
pub enum TimeoutDisposition {
    Detached,
    Canceled,
}

/// Live observations for a single target, carried through preparation.
/// Check at the last boundary before handing off work. After that point
/// the ticket or durable obligation owns completion.
#[derive(Clone, Debug)]
pub struct FlowStepAdmission {
    pub(super) run_id: RunId,
    pub(super) step_id: StepId,
    pub(super) target: AgentIdentity,
    deadline: Option<Instant>,
    cancel: Option<CancellationToken>,
}

impl FlowStepAdmission {
    pub(super) fn new(
        run_id: &RunId,
        step_id: &StepId,
        target: &AgentIdentity,
        deadline: Option<Instant>,
        cancel: Option<&CancellationToken>,
    ) -> Self {
        Self {
            run_id: run_id.clone(),
            step_id: step_id.clone(),
            target: target.clone(),
            deadline,
            cancel: cancel.cloned(),
        }
    }

    /// Run that requested this handoff.
    pub fn run_id(&self) -> &RunId {
        &self.run_id
    }

    /// Step within the run.
    pub fn step_id(&self) -> &StepId {
        &self.step_id
    }

    /// Selected member for this attempt.
    pub fn target(&self) -> &AgentIdentity {
        &self.target
    }

    /// Ask MobMachine about this handoff, sampling the clock and the
    /// original run's cancellation token anew on each call.
    pub fn check(&self) -> Result<(), MobError> {
        use crate::machines::mob_machine::FlowStepAdmissionKind;
        match crate::run::mob_machine_flow_step_admission(
            &self.run_id,
            &self.step_id,
            &self.target,
            self.deadline
                .is_some_and(|deadline| Instant::now() >= deadline),
            self.cancel
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled),
        )? {
            FlowStepAdmissionKind::Admit => Ok(()),
            FlowStepAdmissionKind::Canceled => Err(MobError::RunCanceled(self.run_id.clone())),
            FlowStepAdmissionKind::DeadlineElapsed => {
                let deadline = self.deadline.ok_or_else(|| {
                    MobError::Internal(
                        "MobMachine reported an elapsed deadline for an unbounded flow".to_owned(),
                    )
                })?;
                Err(MobError::FlowFailed {
                    run_id: self.run_id.clone(),
                    reason: super::flow::flow_deadline_reason(deadline, &self.run_id),
                })
            }
        }
    }
}

/// A refusal proves no input was sent and no custody was acquired. A
/// delivery error cannot supply that proof.
#[derive(Debug)]
pub enum FlowStepHandoff<T> {
    Admitted(T),
    Refused(MobError),
}

impl<T> FlowStepHandoff<T> {
    pub(super) fn into_result(self) -> Result<T, MobError> {
        match self {
            Self::Admitted(value) => Ok(value),
            Self::Refused(error) => Err(error),
        }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait FlowTurnExecutor: Send + Sync {
    async fn dispatch(
        &self,
        run_id: &RunId,
        step_id: &StepId,
        target: &AgentIdentity,
        message: ContentInput,
        turn_tool_overlay: Option<TurnToolOverlay>,
    ) -> Result<FlowTurnTicket, MobError>;

    /// Dispatch for a flow with a live budget. Executors that await
    /// preparation recheck admission immediately before their handoff.
    async fn dispatch_with_admission(
        &self,
        admission: &FlowStepAdmission,
        message: ContentInput,
        turn_tool_overlay: Option<TurnToolOverlay>,
    ) -> Result<FlowStepHandoff<FlowTurnTicket>, MobError> {
        if let Err(error) = admission.check() {
            return Ok(FlowStepHandoff::Refused(error));
        }
        self.dispatch(
            &admission.run_id,
            &admission.step_id,
            &admission.target,
            message,
            turn_tool_overlay,
        )
        .await
        .map(FlowStepHandoff::Admitted)
    }

    async fn await_terminal(
        &self,
        ticket: FlowTurnTicket,
        timeout: Duration,
    ) -> Result<FlowTurnOutcome, MobError>;

    async fn on_timeout(&self, ticket: FlowTurnTicket) -> Result<TimeoutDisposition, MobError>;
}
