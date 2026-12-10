//! §14 AcceptOutcome — result of accepting an input.

use meerkat_core::lifecycle::InputId;
use meerkat_core::types::HandlingMode;
use serde::{Deserialize, Serialize};
use std::fmt;

use crate::input_state::{InputState, InputStateSeed};
use crate::meerkat_machine::dsl as mm_dsl;
use crate::policy::PolicyDecision;
use crate::runtime_state::RuntimeState;

/// Request-only replay contract. Generic ingress retains first-key-wins;
/// trusted hosts can require proof of the exact original prompt semantics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InputReplayPolicy {
    #[default]
    KeyOnly,
    ExactPrompt,
}

/// What an admission may do when no input was admitted earlier under the
/// input's idempotency key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum AdmissionRequirement {
    /// Admit the input fresh, or deduplicate it against an earlier admission.
    #[default]
    Any,
    /// Only deduplicate against an input admitted earlier under the same
    /// idempotency key. Without one the admission refuses with
    /// [`crate::RuntimeDriverError::NoExistingAdmission`] and admits nothing.
    /// Each driver decides it where it decides deduplication, under its lock.
    ExistingOnly,
}

/// The refusal of an existing-only admission of `input`: no input was
/// admitted earlier under its idempotency key, and nothing was admitted.
pub(crate) fn no_existing_admission(input: &crate::input::Input) -> crate::RuntimeDriverError {
    crate::RuntimeDriverError::NoExistingAdmission {
        key: input
            .header()
            .idempotency_key
            .as_ref()
            .map(std::string::ToString::to_string)
            .unwrap_or_default(),
    }
}

// `AcceptOutcome` is a domain envelope. The wire shape lives in
// `meerkat-contracts::wire::runtime::RuntimeAcceptResult` and is materialized
// by per-surface handlers (see `meerkat-rpc::handlers::runtime`). The envelope
// therefore carries the live `InputState` shell (no Serialize/Deserialize) and
// a typed `RejectReason` that retains its own serde derives because rejection
// payloads are translated into wire-facing strings.

/// Machine-owned queue action for an admitted input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionQueueAction {
    None,
    EnqueueTo { target: HandlingMode },
    EnqueueFront { target: HandlingMode },
}

/// Machine-owned action against an existing queued input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExistingQueuedAdmissionAction {
    Coalesce { existing_id: InputId },
    Supersede { existing_id: InputId },
}

/// The queued input an admission's plan displaces when it commits, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DisplacedQueuedInput {
    /// Coalesced into the admitted input.
    Coalesced(InputId),
    /// Superseded by the admitted input.
    Superseded(InputId),
}

impl DisplacedQueuedInput {
    /// The displaced input.
    pub(crate) fn input_id(&self) -> &InputId {
        match self {
            Self::Coalesced(input_id) | Self::Superseded(input_id) => input_id,
        }
    }
}

/// Machine-owned admission plan for an accepted input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionPlan {
    ConsumedOnAccept,
    Queued {
        persist_and_queue: bool,
        queue_action: AdmissionQueueAction,
        existing_action: Option<ExistingQueuedAdmissionAction>,
    },
}

/// Coarse accept flags used by the MeerkatMachine DSL's
/// `AcceptWithCompletion` branches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoarseAdmissionFlags {
    pub request_immediate_processing: bool,
    pub interrupt_yielding: bool,
    pub wake_if_idle: bool,
}

/// Typed machine input that authorized a live admission resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MachineAdmissionAuthority {
    input_id: String,
    authority_binding: Option<String>,
    authority_batch_key: Option<String>,
    input_kind: mm_dsl::AdmissionInputKind,
    requested_lane: Option<mm_dsl::InputLane>,
    continuation_kind: mm_dsl::AdmissionContinuationKind,
    turn_append_shape: mm_dsl::AdmissionTurnAppendShape,
    silent_intent_match: bool,
    existing_superseded_input_id: Option<String>,
    runtime_running: bool,
    active_turn_boundary_available: bool,
    without_wake: bool,
    /// The input is the continuation a job's end gives the agent that
    /// started the job (`Input::is_starter_job_end`): its plan is asked as
    /// `ResolveStarterJobEndAdmissionPlan`, not as `ResolveAdmissionPlan`.
    starter_job_end: bool,
}

impl MachineAdmissionAuthority {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        input_id: String,
        input_kind: mm_dsl::AdmissionInputKind,
        requested_lane: Option<mm_dsl::InputLane>,
        continuation_kind: mm_dsl::AdmissionContinuationKind,
        turn_append_shape: mm_dsl::AdmissionTurnAppendShape,
        silent_intent_match: bool,
        existing_superseded_input_id: Option<InputId>,
        runtime_running: bool,
        active_turn_boundary_available: bool,
        without_wake: bool,
    ) -> Self {
        Self {
            input_id,
            authority_binding: None,
            authority_batch_key: None,
            input_kind,
            requested_lane,
            continuation_kind,
            turn_append_shape,
            silent_intent_match,
            existing_superseded_input_id: existing_superseded_input_id.map(|id| id.to_string()),
            runtime_running,
            active_turn_boundary_available,
            without_wake,
            starter_job_end: false,
        }
    }

    /// Say whether the input is a job-end continuation, as the caller read
    /// it from the input's typed turn append.
    pub(crate) fn for_starter_job_end(mut self, starter_job_end: bool) -> Self {
        self.starter_job_end = starter_job_end;
        self
    }

    pub(crate) fn with_authority_binding(
        mut self,
        binding: (Option<String>, Option<String>),
    ) -> Self {
        self.authority_binding = binding.0;
        self.authority_batch_key = binding.1;
        self
    }

    pub(crate) fn input_id(&self) -> &str {
        &self.input_id
    }

    pub(crate) fn without_wake(&self) -> bool {
        self.without_wake
    }

    pub(crate) fn active_turn_boundary_available(&self) -> bool {
        self.active_turn_boundary_available
    }

    pub(crate) fn to_dsl_input(&self) -> mm_dsl::MeerkatMachineInput {
        if self.starter_job_end {
            return mm_dsl::MeerkatMachineInput::ResolveStarterJobEndAdmissionPlan {
                input_id: self.input_id.clone(),
                authority_binding: self.authority_binding.clone(),
                authority_batch_key: self.authority_batch_key.clone(),
                existing_superseded_input_id: self.existing_superseded_input_id.clone(),
                runtime_running: self.runtime_running,
                active_turn_boundary_available: self.active_turn_boundary_available,
                without_wake: self.without_wake,
            };
        }
        mm_dsl::MeerkatMachineInput::ResolveAdmissionPlan {
            input_id: self.input_id.clone(),
            authority_binding: self.authority_binding.clone(),
            authority_batch_key: self.authority_batch_key.clone(),
            input_kind: self.input_kind,
            requested_lane: self.requested_lane,
            continuation_kind: self.continuation_kind,
            turn_append_shape: self.turn_append_shape,
            silent_intent_match: self.silent_intent_match,
            existing_superseded_input_id: self.existing_superseded_input_id.clone(),
            runtime_running: self.runtime_running,
            active_turn_boundary_available: self.active_turn_boundary_available,
            without_wake: self.without_wake,
        }
    }
}

/// Runtime-local proof that generated admission authority authorized execution
/// of the accepted input's semantic admission plan.
#[must_use = "runtime ingress execution capability must be consumed by accept_resolved_input"]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RuntimeIngressExecutionCapability {
    input_id: String,
    lane: mm_dsl::InputLane,
    plan: mm_dsl::AdmissionPlanKind,
}

impl RuntimeIngressExecutionCapability {
    fn from_admission_resolved_effect(
        input_id: String,
        lane: mm_dsl::InputLane,
        plan: mm_dsl::AdmissionPlanKind,
    ) -> Self {
        Self {
            input_id,
            lane,
            plan,
        }
    }

    fn validate_for(
        self,
        input_id: &InputId,
        handling_mode: HandlingMode,
        admission_plan: &AdmissionPlan,
    ) -> Result<(), String> {
        if self.input_id != input_id.to_string() {
            return Err(format!(
                "runtime ingress capability id '{}' did not match accepted input '{input_id}'",
                self.input_id
            ));
        }

        let expected_lane = mm_dsl::InputLane::from(handling_mode);
        if self.lane != expected_lane {
            return Err(format!(
                "runtime ingress capability lane {:?} did not match accepted input lane {expected_lane:?}",
                self.lane
            ));
        }

        let expected_plan = match admission_plan {
            AdmissionPlan::ConsumedOnAccept => mm_dsl::AdmissionPlanKind::ConsumedOnAccept,
            AdmissionPlan::Queued { .. } => mm_dsl::AdmissionPlanKind::Queued,
        };
        if self.plan != expected_plan {
            return Err(format!(
                "runtime ingress capability plan {:?} did not match accepted input plan {expected_plan:?}",
                self.plan
            ));
        }

        Ok(())
    }
}

/// Machine-owned resolution of an accepted input's semantic admission path.
// Cannot derive `Eq`: `RuntimeInputProjection` carries a typed
// `peer_response_terminal` fact whose render payload is a `serde_json::Value`.
#[derive(Debug, PartialEq)]
pub struct ResolvedAdmission {
    replay_policy: InputReplayPolicy,
    admission_requirement: AdmissionRequirement,
    /// The delivery marks the claim of a peer message held. They ride with
    /// the admission to the row the accept writes and decide nothing of it.
    peer_message_marks: meerkat_core::comms::PeerMessageMarks,
    policy: PolicyDecision,
    handling_mode: HandlingMode,
    runtime_semantics: crate::ingress_types::RuntimeInputSemantics,
    primitive_projection: crate::ingress_types::RuntimeInputProjection,
    admission_plan: AdmissionPlan,
    coarse_flags: CoarseAdmissionFlags,
    requires_active_pre_admission: bool,
    authority: MachineAdmissionAuthority,
    execution_capability: Option<RuntimeIngressExecutionCapability>,
    /// The host operator's mark, when the input came in through an urgent
    /// operator notice entry. It rides the resolution to the driver, which
    /// admits the notice; no input carries it.
    operator_notice: Option<crate::input::OperatorNoticeMark>,
    /// Request-only context the admission handed the runtime beside the
    /// input, for the row the admission writes. No part of the resolution:
    /// [`Self::semantically_equivalent_to`] does not read it.
    admitted_turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
}

impl ResolvedAdmission {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_machine_resolution(
        policy: PolicyDecision,
        handling_mode: HandlingMode,
        runtime_semantics: crate::ingress_types::RuntimeInputSemantics,
        primitive_projection: crate::ingress_types::RuntimeInputProjection,
        admission_plan: AdmissionPlan,
        coarse_flags: CoarseAdmissionFlags,
        requires_active_pre_admission: bool,
        authority: MachineAdmissionAuthority,
        execution_capability: Option<(String, mm_dsl::InputLane, mm_dsl::AdmissionPlanKind)>,
    ) -> Self {
        Self {
            replay_policy: InputReplayPolicy::KeyOnly,
            admission_requirement: AdmissionRequirement::Any,
            peer_message_marks: meerkat_core::comms::PeerMessageMarks::default(),
            policy,
            handling_mode,
            runtime_semantics,
            primitive_projection,
            admission_plan,
            coarse_flags,
            requires_active_pre_admission,
            authority,
            execution_capability: execution_capability.map(|(input_id, lane, plan)| {
                RuntimeIngressExecutionCapability::from_admission_resolved_effect(
                    input_id, lane, plan,
                )
            }),
            operator_notice: None,
            admitted_turn_context: None,
        }
    }

    /// Admit `input` as an urgent operator notice carrying `mark`. Only the
    /// host's notice entries call this, so it is where the notice is refused
    /// on an input that cannot be one
    /// ([`crate::operator_notice::validate_notice_input`]).
    pub(crate) fn with_operator_notice(
        mut self,
        input: &crate::input::Input,
        mark: crate::input::OperatorNoticeMark,
    ) -> Result<Self, crate::RuntimeDriverError> {
        crate::operator_notice::validate_notice_input(input)
            .map_err(|reason| crate::RuntimeDriverError::ValidationFailed { reason })?;
        self.operator_notice = Some(mark);
        Ok(self)
    }

    pub(crate) fn operator_notice(&self) -> Option<crate::input::OperatorNoticeMark> {
        self.operator_notice
    }

    /// Carry the request-only context an admission handed the runtime
    /// beside its input to the row the admission writes.
    pub(crate) fn with_admitted_turn_context(
        mut self,
        turn_context: Option<meerkat_core::lifecycle::run_primitive::TurnRequestContext>,
    ) -> Self {
        self.admitted_turn_context = turn_context;
        self
    }

    pub(crate) fn admitted_turn_context(
        &self,
    ) -> Option<&meerkat_core::lifecycle::run_primitive::TurnRequestContext> {
        self.admitted_turn_context.as_ref()
    }

    pub(crate) fn with_replay_policy(mut self, replay_policy: InputReplayPolicy) -> Self {
        self.replay_policy = replay_policy;
        self
    }

    pub(crate) fn replay_policy(&self) -> InputReplayPolicy {
        self.replay_policy
    }

    pub(crate) fn with_admission_requirement(
        mut self,
        admission_requirement: AdmissionRequirement,
    ) -> Self {
        self.admission_requirement = admission_requirement;
        self
    }

    pub(crate) fn admission_requirement(&self) -> AdmissionRequirement {
        self.admission_requirement
    }

    /// The same admission with the delivery marks the claim of the peer
    /// message held. The accept keeps them on the input's row.
    pub(crate) fn with_peer_message_marks(
        mut self,
        peer_message_marks: meerkat_core::comms::PeerMessageMarks,
    ) -> Self {
        self.peer_message_marks = peer_message_marks;
        self
    }

    pub(crate) fn peer_message_marks(&self) -> &meerkat_core::comms::PeerMessageMarks {
        &self.peer_message_marks
    }

    pub(crate) fn coarse_flags(&self) -> CoarseAdmissionFlags {
        self.coarse_flags
    }

    pub(crate) fn requires_active_runtime_pre_admission(&self) -> bool {
        self.requires_active_pre_admission
    }

    pub(crate) fn policy(&self) -> &PolicyDecision {
        &self.policy
    }

    /// Exact input rows whose durable lifecycle may change when this
    /// admission is committed. The generated plan can mutate only the newly
    /// admitted input and, for coalesce/supersede, one named queued input.
    pub(crate) fn persistence_changed_input_ids(&self, input_id: &InputId) -> Vec<InputId> {
        let mut input_ids = vec![input_id.clone()];
        if let Some(existing_id) = self.displaced_queued_input_id()
            && existing_id != input_id
        {
            input_ids.push(existing_id.clone());
        }
        input_ids
    }

    /// The queued input the generated plan terminalizes by coalescing or
    /// superseding it when this admission commits. Neither transition stages
    /// a terminal-completion receipt; a superseded input's completion
    /// waiters are answered with the typed supersession, a coalesced
    /// input's are not resolved.
    pub(crate) fn displaced_queued_input_id(&self) -> Option<&InputId> {
        match &self.admission_plan {
            AdmissionPlan::Queued {
                existing_action:
                    Some(
                        ExistingQueuedAdmissionAction::Coalesce { existing_id }
                        | ExistingQueuedAdmissionAction::Supersede { existing_id },
                    ),
                ..
            } => Some(existing_id),
            AdmissionPlan::ConsumedOnAccept | AdmissionPlan::Queued { .. } => None,
        }
    }

    /// The queued input this admission's plan displaces when it commits,
    /// and how.
    pub(crate) fn displaced_queued_input(&self) -> Option<DisplacedQueuedInput> {
        match &self.admission_plan {
            AdmissionPlan::Queued {
                existing_action: Some(ExistingQueuedAdmissionAction::Coalesce { existing_id }),
                ..
            } => Some(DisplacedQueuedInput::Coalesced(existing_id.clone())),
            AdmissionPlan::Queued {
                existing_action: Some(ExistingQueuedAdmissionAction::Supersede { existing_id }),
                ..
            } => Some(DisplacedQueuedInput::Superseded(existing_id.clone())),
            AdmissionPlan::ConsumedOnAccept | AdmissionPlan::Queued { .. } => None,
        }
    }

    pub(crate) fn stages_run_boundary(&self) -> bool {
        self.policy.apply_mode == crate::policy::ApplyMode::StageRunBoundary
    }

    pub(crate) fn authority(&self) -> &MachineAdmissionAuthority {
        &self.authority
    }

    pub(crate) fn semantically_equivalent_to(&self, other: &Self) -> bool {
        self.policy == other.policy
            && self.handling_mode == other.handling_mode
            && self.runtime_semantics == other.runtime_semantics
            && self.primitive_projection == other.primitive_projection
            && self.admission_plan == other.admission_plan
            && self.coarse_flags == other.coarse_flags
            && self.requires_active_pre_admission == other.requires_active_pre_admission
            && self.authority == other.authority
    }

    pub(crate) fn consume_execution_capability(
        self,
        input_id: &InputId,
    ) -> Result<
        (
            PolicyDecision,
            HandlingMode,
            crate::ingress_types::RuntimeInputSemantics,
            crate::ingress_types::RuntimeInputProjection,
            AdmissionPlan,
        ),
        String,
    > {
        let Self {
            policy,
            handling_mode,
            runtime_semantics,
            primitive_projection,
            admission_plan,
            execution_capability,
            ..
        } = self;
        let execution_capability = execution_capability.ok_or_else(|| {
            "runtime ingress execution capability was not minted for this admission resolution"
                .to_string()
        })?;
        execution_capability.validate_for(input_id, handling_mode, &admission_plan)?;
        Ok((
            policy,
            handling_mode,
            runtime_semantics,
            primitive_projection,
            admission_plan,
        ))
    }
}

/// Typed reason why an input was rejected at the accept boundary.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "reject_type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum RejectReason {
    /// Runtime is not in a state that accepts input (e.g. stopped, destroyed).
    NotReady {
        /// The runtime state that caused the rejection.
        state: RuntimeState,
    },
    /// Input failed durability validation.
    DurabilityViolation {
        /// Description of the violation.
        detail: String,
    },
    /// Peer input carried a forbidden handling_mode.
    PeerHandlingModeInvalid {
        /// Description of the violation.
        detail: String,
    },
    /// Peer response terminal fact failed typed validation.
    PeerResponseTerminalInvalid {
        /// Description of the violation.
        detail: String,
    },
}

impl fmt::Display for RejectReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotReady { state } => {
                write!(f, "runtime not accepting input while in state: {state}")
            }
            Self::DurabilityViolation { detail } => write!(f, "{detail}"),
            Self::PeerHandlingModeInvalid { detail } => write!(f, "{detail}"),
            Self::PeerResponseTerminalInvalid { detail } => write!(f, "{detail}"),
        }
    }
}

/// Outcome of `RuntimeDriver::accept_input()`.
///
/// Domain envelope returned to in-process callers. Surface crates translate it
/// into the wire shape (`RuntimeAcceptResult` in `meerkat-contracts`) before
/// emitting it on the network, so this type intentionally has no
/// `Serialize`/`Deserialize` derives.
#[derive(Debug, Clone)]
#[non_exhaustive]
#[allow(clippy::large_enum_variant)]
pub enum AcceptOutcome {
    /// Input was accepted and processing has begun.
    Accepted {
        /// The assigned input ID.
        input_id: InputId,
        /// The policy decision applied to this input.
        policy: PolicyDecision,
        /// Current input state.
        state: InputState,
        /// Machine-owned lifecycle seed paired with `state`.
        seed: InputStateSeed,
    },
    /// Input was deduplicated (idempotency key matched an existing input).
    Deduplicated {
        /// The new input ID that was deduplicated.
        input_id: InputId,
        /// The existing input ID that was matched.
        existing_id: InputId,
        /// Exact machine/store-owned lifecycle seed for the matched input.
        ///
        /// Persistent runtimes may already have archived the terminal input
        /// from live machine state, so consumers must classify this retained
        /// receipt instead of re-reading a live row after admission.
        existing_seed: InputStateSeed,
    },
    /// Input was rejected (validation failed, durability violation, etc.).
    Rejected {
        /// Why the input was rejected.
        reason: RejectReason,
    },
}

impl AcceptOutcome {
    /// Check if the input was accepted.
    pub fn is_accepted(&self) -> bool {
        matches!(self, Self::Accepted { .. })
    }

    /// Check if the input was deduplicated.
    pub fn is_deduplicated(&self) -> bool {
        matches!(self, Self::Deduplicated { .. })
    }

    /// Check if the input was rejected.
    pub fn is_rejected(&self) -> bool {
        matches!(self, Self::Rejected { .. })
    }
}

/// Derive the handling mode from a resolved policy decision.
pub fn handling_mode_from_policy(policy: &PolicyDecision) -> HandlingMode {
    match policy.routing_disposition {
        crate::policy::RoutingDisposition::Steer | crate::policy::RoutingDisposition::Immediate => {
            // Immediate routing must use the steer lane so runtime-owned
            // semantic facts (for example terminal peer responses) cannot get
            // stranded behind ordinary queued prompts before their immediate
            // apply boundary is drained. This preserves the checked-in policy
            // contract without upgrading WakeIfIdle into an active-turn
            // interrupt on this branch.
            HandlingMode::Steer
        }
        _ => HandlingMode::Queue,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::identifiers::PolicyVersion;
    use crate::policy::{
        ApplyMode, ConsumePoint, DrainPolicy, QueueMode, RoutingDisposition, WakeMode,
    };

    #[test]
    fn accepted_classifier() {
        let outcome = AcceptOutcome::Accepted {
            input_id: InputId::new(),
            policy: PolicyDecision {
                apply_mode: ApplyMode::StageRunStart,
                wake_mode: WakeMode::WakeIfIdle,
                queue_mode: QueueMode::Fifo,
                consume_point: ConsumePoint::OnRunComplete,
                drain_policy: DrainPolicy::QueueNextTurn,
                routing_disposition: RoutingDisposition::Queue,
                record_transcript: true,
                emit_operator_content: true,
                policy_version: PolicyVersion(1),
            },
            state: InputState::new_accepted(InputId::new()),
            seed: InputStateSeed::new_accepted(),
        };
        assert!(outcome.is_accepted());
        assert!(!outcome.is_deduplicated());
        assert!(!outcome.is_rejected());
    }

    #[test]
    fn deduplicated_classifier() {
        let outcome = AcceptOutcome::Deduplicated {
            input_id: InputId::new(),
            existing_id: InputId::new(),
            existing_seed: InputStateSeed::new_accepted(),
        };
        assert!(!outcome.is_accepted());
        assert!(outcome.is_deduplicated());
        assert!(!outcome.is_rejected());
    }

    #[test]
    fn rejected_classifier() {
        let outcome = AcceptOutcome::Rejected {
            reason: RejectReason::DurabilityViolation {
                detail: "durability violation".into(),
            },
        };
        assert!(!outcome.is_accepted());
        assert!(!outcome.is_deduplicated());
        assert!(outcome.is_rejected());
    }

    #[test]
    fn reject_reason_display() {
        let not_ready = RejectReason::NotReady {
            state: RuntimeState::Stopped,
        };
        assert_eq!(
            not_ready.to_string(),
            "runtime not accepting input while in state: stopped"
        );

        let durability = RejectReason::DurabilityViolation {
            detail: "Derived durability forbidden for prompt".into(),
        };
        assert_eq!(
            durability.to_string(),
            "Derived durability forbidden for prompt"
        );

        let peer = RejectReason::PeerHandlingModeInvalid {
            detail: "handling_mode is forbidden on ResponseProgress peer inputs".into(),
        };
        assert_eq!(
            peer.to_string(),
            "handling_mode is forbidden on ResponseProgress peer inputs"
        );

        let terminal = RejectReason::PeerResponseTerminalInvalid {
            detail: "correlation id cannot be empty".into(),
        };
        assert_eq!(terminal.to_string(), "correlation id cannot be empty");
    }

    #[test]
    fn reject_reason_serde_round_trip() {
        let reasons = vec![
            RejectReason::NotReady {
                state: RuntimeState::Destroyed,
            },
            RejectReason::DurabilityViolation {
                detail: "external derived".into(),
            },
            RejectReason::PeerHandlingModeInvalid {
                detail: "forbidden".into(),
            },
            RejectReason::PeerResponseTerminalInvalid {
                detail: "bad terminal".into(),
            },
        ];
        for reason in reasons {
            let json = serde_json::to_value(&reason).unwrap();
            let parsed: RejectReason = serde_json::from_value(json).unwrap();
            assert_eq!(parsed, reason);
        }
    }

    #[test]
    fn immediate_routing_uses_steer_handling_mode() {
        let policy = PolicyDecision {
            apply_mode: ApplyMode::InjectNow,
            wake_mode: WakeMode::WakeIfIdle,
            queue_mode: QueueMode::None,
            consume_point: ConsumePoint::OnApply,
            drain_policy: DrainPolicy::Immediate,
            routing_disposition: RoutingDisposition::Immediate,
            record_transcript: true,
            emit_operator_content: true,
            policy_version: PolicyVersion(1),
        };

        assert_eq!(handling_mode_from_policy(&policy), HandlingMode::Steer);
    }
}
