//! DSL-generated machine schemas.
//!
//! These modules contain `machine!` invocations that generate the same
//! `MachineSchema` values as the hand-written catalog entries. They use
//! `rust: "self"` so the generated `schema()` function references
//! `crate::MachineSchema` instead of `meerkat_machine_schema::MachineSchema`.
#![allow(
    dead_code,
    unused_variables,
    unreachable_code,
    clippy::cmp_owned,
    clippy::assign_op_pattern
)]

/// Extension trait providing `.get()` on Option to support the `option_value`
/// schema pattern (`Expr::MapGet { map: Field(...), key: String("value") }`).
/// In the runtime dispatch code, `.get("value")` extracts the inner value.
/// This is only used by the generated dispatch code in this crate (which is
/// dead code — only the `schema()` function is called).
pub trait OptionValueExt<T: Clone> {
    fn get(&self, _key: &str) -> T;
}
impl<T: Clone + Default> OptionValueExt<T> for Option<T> {
    fn get(&self, _key: &str) -> T {
        self.clone().unwrap_or_default()
    }
}

impl<T: Clone + Default> OptionValueExt<T> for Option<&T> {
    fn get(&self, _key: &str) -> T {
        self.cloned().unwrap_or_default()
    }
}

pub mod actor_materialization;
pub mod approval_lifecycle;
pub mod auth_machine;
pub mod detached_job;
pub mod durable_decision;
pub mod file_upload_lifecycle;
pub mod forked_participant_lifecycle;
pub mod grant_authority;
pub mod host_store_writer_fence;
mod meerkat_handoff_tlc;
pub mod meerkat_machine;
pub mod mob_host_binding_authority;
pub mod mob_hosted_set_lifecycle;
pub mod mob_machine;
pub mod mob_store_restore_lifecycle;
pub mod occurrence_lifecycle;
pub mod runtime_delivery;
pub mod schedule_lifecycle;
pub mod session_document;
pub mod session_persistence_version_authority;
pub mod session_turn_admission;
pub mod temporary_council_lifecycle;
pub mod tool_grant_lifecycle;
pub mod work_attention_continuity_witness;
pub mod work_attention_lifecycle;
pub mod work_declared_rows_lifecycle;
pub mod work_exchange_lifecycle;
pub mod work_execution_lifecycle;
pub mod work_item_admission;
pub mod work_order_lifecycle;
pub mod work_responsibility_lifecycle;
pub mod work_ruling_lifecycle;
pub mod work_wait_lifecycle;
pub mod workgraph_lifecycle;

use crate::identity::{EffectVariantId, InputVariantId, SignalVariantId, TransitionId};
use crate::{
    CommandPlanSchema, EffectClosureSchema, MachineSchema, NamedTypeBinding, RustBinding,
    TypePathEnumPayloadField, TypePathEnumStructuralVariant, TypePathStructField, TypeRef,
};

pub struct MachineSchemaMetadata {
    pub named_types: Vec<NamedTypeBinding>,
    pub runtime_internal_inputs: Vec<InputVariantId>,
    pub tlc_representative_inputs: Vec<InputVariantId>,
    pub command_plans: Vec<CommandPlanSchema>,
    pub ci_step_limit: Option<u32>,
    pub tlc_model: Option<crate::MachineTlcModel>,
    pub deep_domain_overrides: std::collections::BTreeMap<String, usize>,
    pub input_field_domains: Vec<crate::InputFieldDomain>,
    /// `(input field, state field)` pairs expanded at attach time into one
    /// [`crate::InputFieldDomainKind::StateField`] declaration per input
    /// variant whose transitions bind that field.
    pub state_bound_input_fields: Vec<(crate::identity::FieldId, crate::identity::FieldId)>,
}

impl MachineSchemaMetadata {
    pub fn attach_to(self, mut schema: MachineSchema) -> MachineSchema {
        schema.named_types = self.named_types;
        schema.runtime_internal_inputs = self.runtime_internal_inputs;
        schema.tlc_representative_inputs = self.tlc_representative_inputs;
        schema.command_plans = self.command_plans;
        schema.ci_step_limit = self.ci_step_limit;
        schema.tlc_model = self.tlc_model;
        schema.deep_domain_overrides = self.deep_domain_overrides;
        schema.input_field_domains = self.input_field_domains;
        for (input_field, state_field) in self.state_bound_input_fields {
            let variants = schema
                .transitions
                .iter()
                .filter_map(|transition| match &transition.on {
                    crate::TriggerMatch::Input { variant, bindings }
                        if bindings.contains(&input_field) =>
                    {
                        Some(variant.clone())
                    }
                    _ => None,
                })
                .collect::<indexmap::IndexSet<_>>();
            for input in variants {
                schema.input_field_domains.push(crate::InputFieldDomain {
                    input,
                    field: input_field.clone(),
                    domain: crate::InputFieldDomainKind::StateField(state_field.clone()),
                });
            }
        }
        schema
    }

    pub fn with_tlc_model(mut self, model: crate::MachineTlcModel) -> Self {
        self.tlc_model = Some(model);
        self
    }

    /// Explore `input_field` of every input that binds it as exactly the
    /// current value of `state_field` (an input that echoes machine state
    /// back, such as `expected_revision` against `revision`).
    pub fn with_state_bound_input_field(
        mut self,
        input_field: crate::identity::FieldId,
        state_field: crate::identity::FieldId,
    ) -> Self {
        self.state_bound_input_fields
            .push((input_field, state_field));
        self
    }

    pub fn with_ci_step_limit(mut self, ci_step_limit: u32) -> Self {
        self.ci_step_limit = Some(ci_step_limit);
        self
    }

    /// Mark one state-independent input for singleton payload sampling in TLC
    /// lifecycle exploration. Runtime codegen and the input alphabet are not
    /// changed by this model-checking-only annotation.
    pub fn with_tlc_representative_input(mut self, input: InputVariantId) -> Self {
        self.tlc_representative_inputs.push(input);
        self
    }

    /// Declare the TLC payload domain of one unsigned input field (model
    /// checking only). See [`crate::InputFieldDomainKind`].
    pub fn with_input_field_domain(
        mut self,
        input: InputVariantId,
        field: crate::identity::FieldId,
        domain: crate::InputFieldDomainKind,
    ) -> Self {
        self.input_field_domains.push(crate::InputFieldDomain {
            input,
            field,
            domain,
        });
        self
    }

    /// Deep-profile TLC sample-cardinality override for one generated
    /// CONSTANT domain (model-checker configuration, not vocabulary).
    pub fn with_deep_domain_override(
        mut self,
        domain: impl Into<String>,
        cardinality: usize,
    ) -> Self {
        self.deep_domain_overrides
            .insert(domain.into(), cardinality);
        self
    }
}

pub const AUTH_MACHINE_PRODUCTION_RUST_CRATE: &str = "meerkat-runtime";
pub const GRANT_AUTHORITY_PRODUCTION_RUST_CRATE: &str = "meerkat-authorization";
pub const GRANT_AUTHORITY_PRODUCTION_RUST_MODULE: &str = "grants::dsl";
pub const AUTH_MACHINE_PRODUCTION_RUST_MODULE: &str = "auth_machine::dsl";
pub const APPROVAL_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-core";
pub const APPROVAL_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "generated::approval_lifecycle";
pub const DURABLE_DECISION_PRODUCTION_RUST_CRATE: &str = "meerkat-runtime";
pub const DURABLE_DECISION_PRODUCTION_RUST_MODULE: &str = "decision::dsl";
pub const DETACHED_JOB_PRODUCTION_RUST_CRATE: &str = "meerkat-jobs";
pub const DETACHED_JOB_PRODUCTION_RUST_MODULE: &str = "machines::detached_job";
pub const FORKED_PARTICIPANT_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-mob";
pub const FORKED_PARTICIPANT_LIFECYCLE_PRODUCTION_RUST_MODULE: &str =
    "machines::forked_participant_lifecycle";
pub const MOB_HOSTED_SET_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-mob";
pub const MOB_HOSTED_SET_LIFECYCLE_PRODUCTION_RUST_MODULE: &str =
    "machines::mob_hosted_set_lifecycle";
pub const MOB_STORE_RESTORE_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-mob";
pub const MOB_STORE_RESTORE_LIFECYCLE_PRODUCTION_RUST_MODULE: &str =
    "machines::mob_store_restore_lifecycle";
pub const HOST_STORE_WRITER_FENCE_PRODUCTION_RUST_CRATE: &str = "meerkat-runtime";
pub const HOST_STORE_WRITER_FENCE_PRODUCTION_RUST_MODULE: &str = "store::spi::writer_fence";
pub const TEMPORARY_COUNCIL_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-mob";
pub const TEMPORARY_COUNCIL_LIFECYCLE_PRODUCTION_RUST_MODULE: &str =
    "machines::temporary_council_lifecycle";
pub const TOOL_GRANT_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-runtime";
pub const TOOL_GRANT_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "tool_grant::dsl";
pub const MEERKAT_MACHINE_PRODUCTION_RUST_CRATE: &str = "meerkat-runtime";
pub const MEERKAT_MACHINE_PRODUCTION_RUST_MODULE: &str = "meerkat_machine::dsl";
pub const RUNTIME_DELIVERY_PRODUCTION_RUST_CRATE: &str = "meerkat-runtime";
pub const RUNTIME_DELIVERY_PRODUCTION_RUST_MODULE: &str = "delivery_inbox::dsl";
pub const MOB_MACHINE_PRODUCTION_RUST_CRATE: &str = "meerkat-mob";
pub const MOB_MACHINE_PRODUCTION_RUST_MODULE: &str = "machines::mob_machine";
pub const SCHEDULE_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-schedule";
pub const SCHEDULE_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "machines::schedule_lifecycle";
pub const OCCURRENCE_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-schedule";
pub const OCCURRENCE_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "machines::occurrence_lifecycle";
pub const SESSION_DOCUMENT_PRODUCTION_RUST_CRATE: &str = "meerkat-core";
pub const SESSION_DOCUMENT_PRODUCTION_RUST_MODULE: &str = "generated::session_document";
pub const SESSION_TURN_ADMISSION_PRODUCTION_RUST_CRATE: &str = "meerkat-session";
pub const SESSION_TURN_ADMISSION_PRODUCTION_RUST_MODULE: &str = "generated::session_turn_admission";
pub const SESSION_PERSISTENCE_VERSION_AUTHORITY_PRODUCTION_RUST_CRATE: &str = "meerkat-core";
pub const SESSION_PERSISTENCE_VERSION_AUTHORITY_PRODUCTION_RUST_MODULE: &str =
    "generated::session_persistence_version_authority";
pub const WORKGRAPH_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORKGRAPH_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "machines::workgraph_lifecycle";
pub const FILE_UPLOAD_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-files";
pub const FILE_UPLOAD_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "lifecycle";
pub const WORK_ITEM_ADMISSION_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_ITEM_ADMISSION_PRODUCTION_RUST_MODULE: &str = "machines::work_item_admission";
pub const WORK_ATTENTION_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_ATTENTION_LIFECYCLE_PRODUCTION_RUST_MODULE: &str =
    "machines::work_attention_lifecycle";
pub const WORK_WAIT_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_WAIT_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "machines::work_wait_lifecycle";
pub const WORK_EXECUTION_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_EXECUTION_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "execution_machine";
pub const MOB_HOST_BINDING_AUTHORITY_PRODUCTION_RUST_CRATE: &str = "meerkat-mob";
pub const MOB_HOST_BINDING_AUTHORITY_PRODUCTION_RUST_MODULE: &str =
    "machines::mob_host_binding_authority";
pub const WORK_ATTENTION_CONTINUITY_WITNESS_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_ATTENTION_CONTINUITY_WITNESS_PRODUCTION_RUST_MODULE: &str =
    "machines::work_attention_continuity_witness";
pub const WORK_ORDER_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_ORDER_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "machines::work_order_lifecycle";
pub const WORK_RULING_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_RULING_LIFECYCLE_PRODUCTION_RUST_MODULE: &str = "machines::work_ruling_lifecycle";
pub const WORK_RESPONSIBILITY_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_RESPONSIBILITY_LIFECYCLE_PRODUCTION_RUST_MODULE: &str =
    "machines::work_responsibility_lifecycle";
pub const WORK_EXCHANGE_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_EXCHANGE_LIFECYCLE_PRODUCTION_RUST_MODULE: &str =
    "machines::work_exchange_lifecycle";
pub const WORK_DECLARED_ROWS_LIFECYCLE_PRODUCTION_RUST_CRATE: &str = "meerkat-workgraph";
pub const WORK_DECLARED_ROWS_LIFECYCLE_PRODUCTION_RUST_MODULE: &str =
    "machines::work_declared_rows_lifecycle";

fn with_production_rust_binding(
    mut schema: MachineSchema,
    crate_name: &str,
    module: &str,
) -> MachineSchema {
    schema.rust = RustBinding {
        crate_name: crate_name.to_owned(),
        module: module.to_owned(),
    };
    schema
}

trait RuntimeInternalInputVariant: Copy {
    fn input_variant_id(self) -> InputVariantId;
}

macro_rules! runtime_internal_inputs {
    (
        $type_name:ident,
        $const_name:ident,
        $variant_module:ident::$variant_type:ident,
        [$($variant:ident),+ $(,)?]
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum $type_name {
            $($variant),+
        }

        const $const_name: &[$type_name] = &[
            $($type_name::$variant),+
        ];

        impl $type_name {
            fn input_variant(self) -> $variant_module::$variant_type {
                match self {
                    $(Self::$variant => $variant_module::$variant_type::$variant,)+
                }
            }
        }

        impl RuntimeInternalInputVariant for $type_name {
            fn input_variant_id(self) -> InputVariantId {
                InputVariantId::from_trusted_catalog_literal(match self {
                    $(Self::$variant => stringify!($variant),)+
                })
            }
        }
    };
}

fn input_variant_ids<T: RuntimeInternalInputVariant>(
    variants: &'static [T],
) -> Vec<InputVariantId> {
    variants
        .iter()
        .copied()
        .map(RuntimeInternalInputVariant::input_variant_id)
        .collect()
}

fn input_variant_id(value: &'static str) -> InputVariantId {
    InputVariantId::from_trusted_catalog_literal(value)
}

fn signal_variant_id(value: &'static str) -> SignalVariantId {
    SignalVariantId::from_trusted_catalog_literal(value)
}

fn transition_id(value: &'static str) -> TransitionId {
    TransitionId::from_trusted_catalog_literal(value)
}

fn transition_id_owned(value: String) -> TransitionId {
    TransitionId::from_trusted_catalog_string(value)
}

fn effect_variant_id(value: &'static str) -> EffectVariantId {
    EffectVariantId::from_trusted_catalog_literal(value)
}

fn machine_schema_metadata(
    named_types: Vec<NamedTypeBinding>,
    runtime_internal_inputs: Vec<InputVariantId>,
) -> MachineSchemaMetadata {
    MachineSchemaMetadata {
        named_types,
        runtime_internal_inputs,
        tlc_representative_inputs: Vec::new(),
        command_plans: Vec::new(),
        ci_step_limit: None,
        tlc_model: None,
        deep_domain_overrides: std::collections::BTreeMap::new(),
        input_field_domains: Vec::new(),
        state_bound_input_fields: Vec::new(),
    }
}

fn meerkat_queue_to_run_command_plans() -> Vec<CommandPlanSchema> {
    let admission_plan_transitions = [
        "ResolveAdmissionPlanRequestedTerminalQueueIdle",
        "ResolveAdmissionPlanRequestedTerminalQueueAttached",
        "ResolveAdmissionPlanRequestedTerminalQueueRunning",
        "ResolveAdmissionPlanRequestedTerminalSteerIdle",
        "ResolveAdmissionPlanRequestedTerminalSteerAttached",
        "ResolveAdmissionPlanRequestedTerminalSteerRunning",
        "ResolveAdmissionPlanRequestedQueueIdle",
        "ResolveAdmissionPlanRequestedQueueAttached",
        "ResolveAdmissionPlanRequestedQueueRunning",
        "ResolveAdmissionPlanRequestedSteerIdle",
        "ResolveAdmissionPlanRequestedSteerAttached",
        "ResolveAdmissionPlanRequestedSteerRunning",
        "ResolveAdmissionPlanDefaultQueueKindIdle",
        "ResolveAdmissionPlanDefaultQueueKindAttached",
        "ResolveAdmissionPlanDefaultQueueKindRunning",
        "ResolveAdmissionPlanDefaultPeerMessageOrRequestIdle",
        "ResolveAdmissionPlanDefaultPeerMessageOrRequestAttached",
        "ResolveAdmissionPlanDefaultPeerMessageOrRequestRunning",
        "ResolveAdmissionPlanPeerResponseProgressIdle",
        "ResolveAdmissionPlanPeerResponseProgressAttached",
        "ResolveAdmissionPlanPeerResponseProgressRunning",
        "ResolveAdmissionPlanDefaultPeerResponseTerminalIdle",
        "ResolveAdmissionPlanDefaultPeerResponseTerminalAttached",
        "ResolveAdmissionPlanDefaultPeerResponseTerminalRunning",
        "ResolveAdmissionPlanDefaultContinuationIdle",
        "ResolveAdmissionPlanDefaultContinuationAttached",
        "ResolveAdmissionPlanDefaultContinuationRunning",
        "ResolveAdmissionPlanWorkgraphAttentionContinuationIdle",
        "ResolveAdmissionPlanWorkgraphAttentionContinuationAttached",
        "ResolveAdmissionPlanWorkgraphAttentionContinuationRunning",
        "ResolveAdmissionPlanStarterJobEndedContinuationIdle",
        "ResolveAdmissionPlanStarterJobEndedContinuationAttached",
        "ResolveAdmissionPlanStarterJobEndedContinuationWithheldIdle",
        "ResolveAdmissionPlanStarterJobEndedContinuationWithheldAttached",
        "ResolveAdmissionPlanStarterJobEndedContinuationWithheldRunning",
        "ResolveAdmissionPlanOperationIdle",
        "ResolveAdmissionPlanOperationAttached",
        "ResolveAdmissionPlanOperationRunning",
        "QueueAcceptedIdle",
        "QueueAcceptedAttached",
        "QueueAcceptedRunning",
        "QueueAcceptedRetired",
        "QueueAcceptedStopped",
        "SteerAcceptedIdle",
        "SteerAcceptedAttached",
        "SteerAcceptedRunning",
        "SteerAcceptedRetired",
        "SteerAcceptedStopped",
    ];
    let stage_transitions = [
        "StageForRunIdle",
        "StageForRunAttached",
        "StageForRunRunning",
        "StageForRunRetired",
        "StageForRunStopped",
    ];
    let run_commit_transitions = [
        "RunCompleted",
        "RunFailed",
        "RunCancelled",
        "CommitRunningToIdle",
        "CommitRunningToAttached",
        "CommitRunningToRetired",
        "FailRunningToIdle",
        "FailRunningToAttached",
        "FailRunningToRetired",
        "CancelRunningToIdle",
        "CancelRunningToAttached",
        "CancelRunningToRetired",
        "RollbackRunRunningToIdle",
        "RollbackRunRunningToAttached",
        "RollbackRunRunningToRetired",
    ];
    let completion_result_phases = [
        "Initializing",
        "Idle",
        "Attached",
        "Running",
        "Retired",
        "Stopped",
    ];
    let completion_result_families = [
        "ResolveRuntimeCompletionResultCompleted",
        "ResolveRuntimeCompletionResultWithoutResult",
        "ResolveRuntimeCompletionResultCallbackPending",
        "ResolveRuntimeCompletionResultCancelled",
        "ResolveRuntimeCompletionResultRuntimeApplyFailed",
        "ResolveRuntimeCompletionResultRuntimeApplyRefused",
        "ResolveRuntimeCompletionResultMachineFailed",
        "ResolveRuntimeCompletionResultFinalizationFailureWithResult",
        "ResolveRuntimeCompletionResultFinalizationFailureWithoutResult",
        "ResolveRuntimeCompletionResultRuntimeTerminated",
        "ResolveRuntimeCompletionResultOutcomeUnknown",
        "ResolveCheckpointCompletionResultSucceeded",
        "ResolveCheckpointCompletionResultFailed",
        "ResolveAbandonedCompletionResultRuntimeApplyFailed",
        "ResolveAbandonedCompletionResultRuntimeApplyRefused",
    ];
    let mut completion_result_transitions = completion_result_families
        .iter()
        .flat_map(|family| {
            completion_result_phases
                .iter()
                .map(move |phase| transition_id_owned(format!("{family}{phase}")))
        })
        .collect::<Vec<_>>();
    completion_result_transitions.push(transition_id(
        "ResolveRuntimeCompletionResultRuntimeTerminatedDestroyedDestroyed",
    ));
    vec![
        CommandPlanSchema {
            name: "AuthorizedAcceptedInputMaterialization".to_owned(),
            authority_type: "AuthorizedAcceptedInputMaterialization".to_owned(),
            source_inputs: vec![
                input_variant_id("ResolveAdmissionPlan"),
                input_variant_id("ResolveStarterJobEndAdmissionPlan"),
                input_variant_id("QueueAccepted"),
                input_variant_id("SteerAccepted"),
            ],
            source_signals: vec![],
            transitions: admission_plan_transitions
                .iter()
                .copied()
                .map(transition_id)
                .collect(),
            effects: vec![
                effect_variant_id("AdmissionResolved"),
                effect_variant_id("IngressAccepted"),
                effect_variant_id("PostAdmissionSignal"),
            ],
            effect_closures: vec![],
        },
        CommandPlanSchema {
            name: "AuthorizeRuntimeLoopBatch".to_owned(),
            authority_type: "AuthorizedRuntimeLoopBatch".to_owned(),
            source_inputs: vec![
                input_variant_id("QueueAccepted"),
                input_variant_id("SteerAccepted"),
                input_variant_id("RecoverAdmittedInput"),
                input_variant_id("RecoverInputLifecycle"),
            ],
            source_signals: vec![],
            transitions: vec![
                transition_id("QueueAcceptedIdle"),
                transition_id("QueueAcceptedAttached"),
                transition_id("QueueAcceptedRunning"),
                transition_id("QueueAcceptedRetired"),
                transition_id("QueueAcceptedStopped"),
                transition_id("SteerAcceptedIdle"),
                transition_id("SteerAcceptedAttached"),
                transition_id("SteerAcceptedRunning"),
                transition_id("SteerAcceptedRetired"),
                transition_id("SteerAcceptedStopped"),
                transition_id("RecoverInputLifecycleIdle"),
                transition_id("RecoverInputLifecycleAttached"),
                transition_id("RecoverInputLifecycleRunning"),
                transition_id("RecoverInputLifecycleRetired"),
                transition_id("RecoverInputLifecycleStopped"),
            ],
            effects: vec![effect_variant_id("IngressAccepted")],
            effect_closures: vec![],
        },
        CommandPlanSchema {
            name: "AuthorizedStageForRun".to_owned(),
            authority_type: "AuthorizedStageForRun".to_owned(),
            source_inputs: vec![input_variant_id("StageForRun")],
            source_signals: vec![],
            transitions: stage_transitions
                .iter()
                .copied()
                .map(transition_id)
                .collect(),
            effects: vec![],
            effect_closures: vec![],
        },
        CommandPlanSchema {
            name: "AuthorizedResumedRun".to_owned(),
            authority_type: "AuthorizedResumedRun".to_owned(),
            source_inputs: vec![
                input_variant_id("MarkRunResumable"),
                input_variant_id("ResumeRun"),
            ],
            source_signals: vec![],
            transitions: vec![
                transition_id("MarkRunResumableInitializing"),
                transition_id("MarkRunResumableIdle"),
                transition_id("MarkRunResumableAttached"),
                transition_id("ResumeRunRunning"),
            ],
            effects: vec![
                effect_variant_id("ResumableRunMarked"),
                effect_variant_id("ResumedRunAuthorized"),
            ],
            effect_closures: vec![],
        },
        CommandPlanSchema {
            name: "AuthorizedRuntimeLoopRunCommit".to_owned(),
            authority_type: "AuthorizedRuntimeLoopRunCommit".to_owned(),
            source_inputs: vec![
                input_variant_id("RunCompleted"),
                input_variant_id("RunFailed"),
                input_variant_id("RunCancelled"),
                input_variant_id("Commit"),
                input_variant_id("Fail"),
                input_variant_id("CancelRun"),
                input_variant_id("RollbackRun"),
            ],
            source_signals: vec![],
            transitions: run_commit_transitions
                .iter()
                .copied()
                .map(transition_id)
                .collect(),
            effects: vec![
                effect_variant_id("TurnRunCompleted"),
                effect_variant_id("TurnRunFailed"),
                effect_variant_id("TurnRunCancelled"),
            ],
            effect_closures: vec![
                EffectClosureSchema {
                    effect: effect_variant_id("TurnRunCompleted"),
                    authority_type: "AuthorizedRuntimeLoopRunCommit".to_owned(),
                    closure_policy: "RuntimeLoopRunCommitEffect".to_owned(),
                    lifecycle: vec![
                        "Authorized".to_owned(),
                        "Attempted".to_owned(),
                        "Realized".to_owned(),
                        "Failed".to_owned(),
                        "Cancelled".to_owned(),
                        "Abandoned".to_owned(),
                    ],
                },
                EffectClosureSchema {
                    effect: effect_variant_id("TurnRunFailed"),
                    authority_type: "AuthorizedRuntimeLoopRunCommit".to_owned(),
                    closure_policy: "RuntimeLoopRunCommitEffect".to_owned(),
                    lifecycle: vec![
                        "Authorized".to_owned(),
                        "Attempted".to_owned(),
                        "Realized".to_owned(),
                        "Failed".to_owned(),
                        "Cancelled".to_owned(),
                        "Abandoned".to_owned(),
                    ],
                },
                EffectClosureSchema {
                    effect: effect_variant_id("TurnRunCancelled"),
                    authority_type: "AuthorizedRuntimeLoopRunCommit".to_owned(),
                    closure_policy: "RuntimeLoopRunCommitEffect".to_owned(),
                    lifecycle: vec![
                        "Authorized".to_owned(),
                        "Attempted".to_owned(),
                        "Realized".to_owned(),
                        "Failed".to_owned(),
                        "Cancelled".to_owned(),
                        "Abandoned".to_owned(),
                    ],
                },
            ],
        },
        CommandPlanSchema {
            name: "AuthorizedInteractionTerminalOutboxAdoption".to_owned(),
            authority_type: "AuthorizedInteractionTerminalOutboxAdoption".to_owned(),
            source_inputs: vec![input_variant_id(
                "AuthorizeInteractionTerminalOutboxAdoption",
            )],
            source_signals: vec![],
            transitions: completion_result_phases
                .iter()
                .map(|phase| {
                    transition_id_owned(format!(
                        "AuthorizeInteractionTerminalOutboxAdoption{phase}"
                    ))
                })
                .collect(),
            effects: vec![effect_variant_id(
                "InteractionTerminalOutboxAdoptionAuthorized",
            )],
            effect_closures: vec![EffectClosureSchema {
                effect: effect_variant_id("InteractionTerminalOutboxAdoptionAuthorized"),
                authority_type: "AuthorizedInteractionTerminalOutboxAdoption".to_owned(),
                closure_policy: "DurableOutboxBindingAdoption".to_owned(),
                lifecycle: vec![
                    "Authorized".to_owned(),
                    "Attempted".to_owned(),
                    "Realized".to_owned(),
                    "Failed".to_owned(),
                    "Abandoned".to_owned(),
                ],
            }],
        },
        CommandPlanSchema {
            name: "AuthorizedRuntimeCompletionResultClosure".to_owned(),
            authority_type: "RuntimeCompletionResultAuthority".to_owned(),
            source_inputs: vec![
                input_variant_id("ResolveRuntimeCompletionResult"),
                input_variant_id("ResolveCheckpointCompletionResult"),
                input_variant_id("ResolveAbandonedCompletionResult"),
            ],
            source_signals: vec![],
            transitions: completion_result_transitions,
            effects: vec![
                effect_variant_id("RuntimeCompletionResultResolved"),
                effect_variant_id("CheckpointCompletionResultResolved"),
                effect_variant_id("AbandonedCompletionResultResolved"),
            ],
            effect_closures: [
                "RuntimeCompletionResultResolved",
                "CheckpointCompletionResultResolved",
                "AbandonedCompletionResultResolved",
            ]
            .into_iter()
            .map(|effect| EffectClosureSchema {
                effect: effect_variant_id(effect),
                authority_type: "RuntimeCompletionResultAuthority".to_owned(),
                closure_policy: "LocalSurfaceResultAlignment".to_owned(),
                lifecycle: vec![
                    "Authorized".to_owned(),
                    "Attempted".to_owned(),
                    "Realized".to_owned(),
                    "Failed".to_owned(),
                    "Cancelled".to_owned(),
                    "Abandoned".to_owned(),
                ],
            })
            .collect(),
        },
    ]
}

pub fn dsl_auth_machine() -> MachineSchema {
    auth_machine_schema_metadata().attach_to(auth_machine::AuthMachineState::schema())
}

pub fn dsl_auth_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_auth_machine(),
        AUTH_MACHINE_PRODUCTION_RUST_CRATE,
        AUTH_MACHINE_PRODUCTION_RUST_MODULE,
    )
}

pub fn dsl_approval_lifecycle_machine() -> MachineSchema {
    approval_lifecycle_schema_metadata()
        .attach_to(approval_lifecycle::ApprovalLifecycleMachineState::schema())
}

pub fn dsl_approval_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_approval_lifecycle_machine(),
        APPROVAL_LIFECYCLE_PRODUCTION_RUST_CRATE,
        APPROVAL_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

pub fn dsl_detached_job_machine() -> MachineSchema {
    detached_job_schema_metadata().attach_to(detached_job::DetachedJobMachineState::schema())
}

pub fn dsl_detached_job_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_detached_job_machine(),
        DETACHED_JOB_PRODUCTION_RUST_CRATE,
        DETACHED_JOB_PRODUCTION_RUST_MODULE,
    )
}

pub fn dsl_runtime_delivery_machine() -> MachineSchema {
    runtime_delivery_schema_metadata()
        .attach_to(runtime_delivery::RuntimeDeliveryMachineState::schema())
}

pub fn runtime_delivery_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "DeliveryRefusalReason",
                &[
                    "NoAdmissibleWorkBinding",
                    "AuthorityDenied",
                    "OperationAuthorizationUnavailable",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DeliveryRecipientOutcome",
                &["Applied", "Refused", "OperationAuthorizationUnavailable"],
            ),
            NamedTypeBinding::string_enum(
                "DeliveryRecipientGroupOutcome",
                &[
                    "AllApplied",
                    "AllRefused",
                    "AllAuthorizationUnavailable",
                    "Mixed",
                ],
            ),
        ],
        vec![],
    )
}

pub fn dsl_runtime_delivery_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_runtime_delivery_machine(),
        RUNTIME_DELIVERY_PRODUCTION_RUST_CRATE,
        RUNTIME_DELIVERY_PRODUCTION_RUST_MODULE,
    )
}

pub fn detached_job_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "DetachedJobRestartClass",
                &[
                    "Adoptable",
                    "CheckpointResumable",
                    "Replayable",
                    "NonResumable",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DetachedJobTerminalKind",
                &[
                    "Succeeded",
                    "Failed",
                    "Cancelled",
                    "WorkerLost",
                    "NeedsAttention",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DetachedJobCapacityWait",
                &["NotWaiting", "Session", "Mob", "Realm"],
            ),
            NamedTypeBinding::string_enum("DetachedJobCancelCause", &["OriginSessionArchived"]),
            NamedTypeBinding::string_enum(
                "DetachedJobEndHostEvent",
                &["Untracked", "NotEmitted", "Emitted"],
            ),
        ],
        vec![],
    )
    // Deep samples the guard literal "terminal" (the terminal outbox key) on
    // top of the generic string pool. Reaching the delivery-apply branch it
    // unlocks multiplies the state space, so keep one generic sample.
    .with_deep_domain_override("StringValues", 1)
}

pub fn approval_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "ApprovalLifecycleStatus",
                &["Pending", "Approved", "Denied", "Expired", "Cancelled"],
            ),
            NamedTypeBinding::string_enum("ApprovalLifecycleDecision", &["Approve", "Deny"]),
            NamedTypeBinding::string_enum(
                "ApprovalLifecycleRejectionReason",
                &[
                    "NotFound",
                    "AlreadyExists",
                    "AlreadyDecided",
                    "Expired",
                    "InvalidDecision",
                    "EmptyAllowedDecisions",
                    "InvalidRestoredRecord",
                    "ReviewRetired",
                    "ReviewNotSatisfied",
                    "ReviewPending",
                    "AuthenticationRequired",
                    "ConsentLinked",
                    "ConsentMismatch",
                    "AlreadyConsumed",
                    "NotConsent",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ReviewAttemptStatus",
                &[
                    "Pending",
                    "Allowed",
                    "Denied",
                    "Escalated",
                    "Unavailable",
                    "Retired",
                    "Used",
                ],
            ),
            NamedTypeBinding::string_enum("ReviewVerdict", &["Allow", "Deny", "Escalate"]),
            NamedTypeBinding::string_enum(
                "ReviewRetirementReason",
                &[
                    "ContextChanged",
                    "AuthorityChanged",
                    "DeadlineExpired",
                    "Abandoned",
                    "RunEnded",
                ],
            ),
            NamedTypeBinding::string_enum("EnteredEffectPhase", &["Open", "Closing"]),
        ],
        Vec::new(),
    )
}

pub fn auth_machine_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "AuthLifecyclePhase",
                &[
                    "Valid",
                    "Expiring",
                    "Expired",
                    "Refreshing",
                    "ReauthRequired",
                    "Released",
                ],
            ),
            NamedTypeBinding::string_enum(
                "CredentialUseIntent",
                &["UseCredential", "HoldAuthority", "BeginRefresh"],
            ),
            NamedTypeBinding::string_enum(
                "CredentialUseDisposition",
                &[
                    "Authorized",
                    "RefreshRequired",
                    "RefreshDisallowed",
                    "ReauthRequired",
                    "LeaseAbsent",
                    "AlreadyRefreshing",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RefreshFailureDisposition",
                &["Transient", "ReauthRequired"],
            ),
            NamedTypeBinding::string_enum(
                "SourceCredentialPublicationDisposition",
                &["Publish", "AlreadyPublished"],
            ),
            NamedTypeBinding::string_enum(
                "StoredPublicationAdoptionDisposition",
                &["Take", "Keep"],
            ),
            NamedTypeBinding::string_enum(
                "FallbackResumeAdmissionDisposition",
                &["HoldNoCredential", "HoldNewSignInRequired", "Admit"],
            ),
        ],
        vec![
            InputVariantId::from_trusted_catalog_literal("RestoreAuthoritySnapshot"),
            InputVariantId::from_trusted_catalog_literal("RestoreCredentialLifecycleSnapshot"),
            InputVariantId::from_trusted_catalog_literal("RestoreOAuthBrowserFlow"),
            InputVariantId::from_trusted_catalog_literal("RestoreOAuthDeviceFlow"),
            InputVariantId::from_trusted_catalog_literal("RestoreOAuthDevicePoll"),
            InputVariantId::from_trusted_catalog_literal("ResolveRefreshFailureDisposition"),
            InputVariantId::from_trusted_catalog_literal("ResolveCredentialUseAdmission"),
            InputVariantId::from_trusted_catalog_literal("ResolveOAuthLoginCredentialDisposition"),
            InputVariantId::from_trusted_catalog_literal("ResolveSourceCredentialPublication"),
            InputVariantId::from_trusted_catalog_literal("ResolveStoredPublicationAdoption"),
            InputVariantId::from_trusted_catalog_literal("ResolveFallbackResumeAdmission"),
        ],
    )
    .with_ci_step_limit(3)
    // A restore's last_refresh and refresh_attempt set only the state fields
    // of the same names, and nothing reads those: no guard, no update of
    // another field and no invariant (a failed refresh only adds one to
    // refresh_attempt). Their other values reach only states that differ
    // from one the sample reaches in those two fields alone, yet they made
    // every restore arm enumerate six times the inputs, and the
    // source-credential publication audit, which derives its config from
    // ci.cfg, generate 140 million states instead of 13 million. The CI
    // profile samples a restore that observed no refresh and counts no
    // failed attempt; the Deep profile and every composition keep the whole
    // domains.
    .with_input_field_domain(
        input_variant_id("RestoreAuthoritySnapshot"),
        crate::identity::FieldId::from_trusted_catalog_literal("last_refresh"),
        crate::InputFieldDomainKind::CiSamples(vec![crate::TlcValue::None]),
    )
    .with_input_field_domain(
        input_variant_id("RestoreAuthoritySnapshot"),
        crate::identity::FieldId::from_trusted_catalog_literal("refresh_attempt"),
        crate::InputFieldDomainKind::CiSamples(vec![crate::TlcValue::U64(0)]),
    )
    .with_input_field_domain(
        input_variant_id("RestoreCredentialLifecycleSnapshot"),
        crate::identity::FieldId::from_trusted_catalog_literal("last_refresh"),
        crate::InputFieldDomainKind::CiSamples(vec![crate::TlcValue::None]),
    )
    .with_input_field_domain(
        input_variant_id("RestoreCredentialLifecycleSnapshot"),
        crate::identity::FieldId::from_trusted_catalog_literal("refresh_attempt"),
        crate::InputFieldDomainKind::CiSamples(vec![crate::TlcValue::U64(0)]),
    )
}

pub fn dsl_meerkat_machine() -> MachineSchema {
    meerkat_machine_schema_metadata().attach_to(meerkat_machine::MeerkatMachineState::schema())
}

/// Canonical SessionDocumentMachine — owns per-session session-document
/// lifecycle truth (currently the first-turn region) in its own `Map` state.
pub fn dsl_session_document_machine() -> MachineSchema {
    session_document_schema_metadata()
        .attach_to(session_document::SessionDocumentMachineState::schema())
}

pub fn dsl_session_document_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_session_document_machine(),
        SESSION_DOCUMENT_PRODUCTION_RUST_CRATE,
        SESSION_DOCUMENT_PRODUCTION_RUST_MODULE,
    )
}

pub fn session_document_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            // String-backed per-session registry key. The DSL declares it as a
            // newtype (`SessionId(pub String)`) so the `Map` key satisfies
            // `Ord + Hash + Clone`; the model domain is the string identity.
            NamedTypeBinding::string("SessionId"),
            NamedTypeBinding::string("RecoveryCandidateId"),
            // WAVE G1 fold (#86): machine-owned transcript edit directive.
            NamedTypeBinding::string_enum("TranscriptEditKind", &["Fork", "Rewrite"]),
            NamedTypeBinding::string_enum(
                "SessionFirstTurnPhase",
                &["Inactive", "Pending", "Consumed"],
            ),
            NamedTypeBinding::string_enum("SessionInitialPromptStageDecision", &["Clear", "Store"]),
            // Realtime-transcript region typed vocabulary (folded from the
            // retired SessionRealtimeTranscriptAuthorityMachine).
            NamedTypeBinding::string_enum("RealtimeTranscriptRoleKind", &["User", "Assistant"]),
            NamedTypeBinding::string_enum(
                "RealtimeTranscriptLaneKind",
                &["Display", "Spoken", "SpokenUnmeasured"],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextCommittedRowKind",
                &[
                    "UserText",
                    "AssistantText",
                    "AssistantTranscript",
                    "NonText",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextCommittedTextProvenance",
                &[
                    "ParentSessionServiceTurn",
                    "LiveRealtimeTranscript",
                    "ExecutorTrace",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextCommittedRowDisposition",
                &[
                    "MirrorParentText",
                    "AlreadyPresentInLiveChannel",
                    "AssistantObservation",
                    "ExcludedFromLiveContext",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RealtimeTranscriptStopReasonKind",
                &["Cancelled", "ToolUse", "Other", "Failed"],
            ),
            NamedTypeBinding::string_enum(
                "RealtimeTranscriptMaterializeDecision",
                &[
                    "Wait",
                    "MarkSkipped",
                    "MaterializeUser",
                    "MaterializeAssistant",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RealtimeUserContentIdentityDisposition",
                &[
                    "RejectInvalidIdentity",
                    "RejectUnmaterializedPredecessor",
                    "RejectConflict",
                    "AlreadyCommitted",
                    "CommitNew",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RealtimeUserContentBlobStageDisposition",
                &["RejectOccupied", "StageNew", "ReuseExact"],
            ),
            NamedTypeBinding::string_enum(
                "RealtimeUserContentBlobRecoveryDisposition",
                &[
                    "NoPending",
                    "RetryExact",
                    "CommitVerifiedBeforeCurrent",
                    "ClearInvalidBeforeCurrent",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveTranscriptReconciliation",
                &["Provisional", "Committed", "Missing"],
            ),
            NamedTypeBinding::string_enum(
                "LiveAssistantPlaybackTerminalObservation",
                &["Unmeasured", "PlaybackComplete", "ReportedPrefix"],
            ),
            NamedTypeBinding::string_enum(
                "LiveAssistantPlaybackTerminalDisposition",
                &[
                    "Unmeasured",
                    "PlaybackComplete",
                    "TruncateToReportedPrefix",
                    "CallerConfirmedSnapshot",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RealtimeUserContentBlobFinalizeDisposition",
                &["RejectMismatch", "NoPending", "ClearCommitted"],
            ),
            // Pending-continuation region typed vocabulary (folded from the
            // retired non-canonical PendingContinuationAdmissionMachine).
            NamedTypeBinding::string_enum(
                "ObservedSessionTailKind",
                &[
                    "Empty",
                    "System",
                    "SystemNotice",
                    "User",
                    "BlockAssistant",
                    "ToolResults",
                ],
            ),
            NamedTypeBinding::string_enum(
                "PendingContinuationDisposition",
                &["RunPending", "NoPendingBoundary"],
            ),
            NamedTypeBinding::string_enum(
                "PendingContinuationPublicTerminal",
                &["NoPendingBoundary"],
            ),
            // Resume-override-admission region typed vocabulary (folded from the
            // handwritten session_recovery.rs resolve_effective_turn_config /
            // resolve_resume_llm_binding shell helpers).
            NamedTypeBinding::string_enum(
                "ResumeOverrideRejection",
                &["ProviderRequiresModel", "BuildOnlyAfterFirstTurn"],
            ),
            NamedTypeBinding::string_enum(
                "ResumeProviderSelection",
                &["RecomputeFromModel", "UseOverride", "UseStored"],
            ),
            NamedTypeBinding::string_enum(
                "ResumeSelfHostedSelection",
                &["Clear", "UseOverride", "Retain"],
            ),
            NamedTypeBinding::string_enum(
                "LiveSessionAuthorityKind",
                &["LiveAuthoritative", "DurableAuthoritative"],
            ),
            NamedTypeBinding::string_enum(
                "RunIdCardinality",
                &["NoRunId", "SingleRunId", "MultipleRunIds", "NoRunRows"],
            ),
            NamedTypeBinding::string_enum(
                "DurableTailStopReason",
                &["Absent", "EndTurn", "ToolUse", "Other"],
            ),
            NamedTypeBinding::string_enum(
                "DurableTailRecoveryClass",
                &[
                    "CompletedCandidate",
                    "InterruptedRepairableCandidate",
                    "Ambiguous",
                    "ContinuableCandidate",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DurableTailRunCursor",
                &["Disagrees", "Absent", "Agrees"],
            ),
            NamedTypeBinding::string_enum(
                "DurableHeadRelation",
                &[
                    "AbsentOrExact",
                    "RuntimeSnapshotAhead",
                    "VerifiedStrictDescendant",
                    "Diverged",
                    "Unverifiable",
                    "VerifiedRewriteDescendant",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCheckpointProjectionDisposition",
                &["IgnoreArchived", "Project"],
            ),
            NamedTypeBinding::string_enum(
                "SessionDocumentLifecycleMerge",
                &["CarryArchived", "CarryAuthority"],
            ),
            NamedTypeBinding::string_enum(
                "LiveSessionAuthorityReason",
                &[
                    "StoredArchived",
                    "LiveUncommittedTranscript",
                    "StoredTranscriptRevisionDiverged",
                ],
            ),
            // Lifecycle-terminal region typed vocabulary (LUC-524 R004 fold:
            // SessionDocumentMachine owns archive lifecycle truth for all
            // profiles).
            NamedTypeBinding::string_enum("SessionDocumentLifecycle", &["Active", "Archived"]),
            NamedTypeBinding::string_enum(
                "SessionArchiveDisposition",
                &["Archive", "AlreadyArchived"],
            ),
            NamedTypeBinding::string_enum(
                "SessionArchiveRuntimeObservation",
                &["Absent", "RetirementRequired", "QuiescentTerminal"],
            ),
            // Operator-instruction region typed vocabulary: the owner of a
            // session's recorded target, a slot's effect, the run start and
            // lowering a turn start observes, and the verdicts the shell
            // mirrors.
            NamedTypeBinding::string_enum("InstructionTargetOwner", &["Unowned", "Session", "Mob"]),
            NamedTypeBinding::string_enum("InstructionEffect", &["Absent", "Active"]),
            NamedTypeBinding::string_enum(
                "InstructionRunStart",
                &["FreshRun", "ResumeRun", "NoRun"],
            ),
            NamedTypeBinding::string_enum(
                "InstructionLowering",
                &["MidConversation", "LeadingPrefixOnly", "Unavailable"],
            ),
            NamedTypeBinding::string_enum("InstructionWriteOutcome", &["Recorded", "Duplicate"]),
            NamedTypeBinding::string_enum(
                "InstructionWriteRefusal",
                &[
                    "StaleRevision",
                    "RevisionConflict",
                    "OwnedByMob",
                    "OwnedBySession",
                    "SlotLimitExceeded",
                    "UnknownSlot",
                    "OwnedByOtherMob",
                    "ActiveSetBudgetExceeded",
                ],
            ),
            NamedTypeBinding::string_enum("InstructionDeferReason", &["LoweringUnavailable"]),
            NamedTypeBinding::string_enum("InstructionFoldSource", &["Effective", "Target"]),
            // Activation-body retirement region typed vocabulary: whether an
            // activation key's newest row is the session's own.
            NamedTypeBinding::string_enum("ActivationHeadOrigin", &["Own", "Copied"]),
            // Product-guidance region typed vocabulary: where a session
            // stands with one guidance, and what a build says of the
            // run-start road.
            NamedTypeBinding::string_enum(
                "GuidanceStatus",
                &[
                    "GivenAtBirth",
                    "GivenAtRunStart",
                    "DeferredAwaitingRunStart",
                    "DeferredFolded",
                    "UnavailableGovernedHost",
                    "UnavailableSkillsUnavailable",
                    "UnavailableUnresolved",
                    "NotApplicable",
                    "DeferredAwaitingFirstRun",
                ],
            ),
            NamedTypeBinding::string_enum(
                "GuidanceBuildRoad",
                &["Open", "GovernedHost", "SkillsUnavailable"],
            ),
        ],
        Vec::new(),
    )
    // CI bound of the TLC sweep (model checking only: the generated machine,
    // the Deep profile and the audits' own arguments are unchanged). Every arm
    // and every invariant works on one region of the state, so the sweep
    // explores products of the regions' states within the step bound: the
    // instruction region next to the live region's six-step chains took it
    // from 18,936 states (249M generated) to about 487,000 (6.5G). These
    // bounds bring it to about 24,700 states and 99M generated.
    // - Step bound 5: TLC checks every successor, also one step past the
    //   bound, so every first-turn, live and lifecycle state (the deepest is
    //   six steps in) and every class of instruction state that a guard or an
    //   invariant tells apart is still checked. The instruction boundary
    //   audit, bound by this config, still reaches each witness and refuses
    //   each mutant within 5 machine steps, in as many states as at 6.
    // - Durable-tail counts {0}: the four stateless classification arms make
    //   most of every state's successors; with both counts at zero each arm
    //   still fires (Ambiguous through its other conditions), and the
    //   durable-tail classification audit checks the arms over all of 0..2
    //   with its own tuples.
    // - Instruction samples, which keep every class of instruction state and
    //   every arm's firing from each:
    //   - target_generation {2}: a recovered mob target at the top of a mob
    //     record's 0..2 input, so a record finds it already recorded; a
    //     release or a rebind leaves generation 0, from which records advance
    //     to 1 and 2.
    //   - entry_sequence {0}: the effective recovery's guard and
    //     instruction_entry_sequence_covers_effective tell only zero from at
    //     least one, which a fold or an application reaches.
    //   - generation {0}: no guard or invariant reads the generation in
    //     effect.
    //   - last_entry_sequence {0, 1}: both sides of its `>= 1` guard and of
    //     the entry-sequence maximum.
    //   - body_bytes {1}: an Active body's size counts only against the
    //     1 MiB active budget, which no CI body nears; an Absent write, which
    //     must carry 0, needs an empty digest, which the CI strings lack.
    // - THE PRODUCT-GUIDANCE REGION IS NOT EXPLORED BY THIS SWEEP. The CI
    //   profile samples a recovery of two guidance records (records {2}),
    //   and a CI map holds at most one key, so no recovery fires here; every
    //   other guidance arm needs a recovered session, so none of them fires
    //   either, and the region's invariant holds here only vacuously.
    //   Exploring it in this sweep costs a third to a half of the whole
    //   sweep (measured on the generated model, 4 workers: 156,393,703
    //   states generated without it; 207,550,466 with its shortest chain;
    //   236,151,573 with every arm from an empty recovery; and at least
    //   three times the sweep with recoveries of every status). What
    //   explores the region is the hand-written audit
    //   specs/machines/session_document/guidance_region_audit.sh, which
    //   drives every arm over two guidance names, two digests and torn
    //   recoveries with its own witnesses and seeded defects; the canonical
    //   TLC lane runs it with `--mutants` as a shard of its own
    //   (`machine_verify_all_tlc_test.sh --part audits-aq`). The
    //   Deep profile's recovery samples records 0..2, but within the lane's
    //   per-run cap its sweep expands no state past a recovery, so it
    //   judges the recovery's guard and invariant and no other arm.
    .with_ci_step_limit(5)
    .with_input_field_domain(
        input_variant_id("RecoverSessionGuidance"),
        crate::identity::FieldId::from_trusted_catalog_literal("records"),
        crate::InputFieldDomainKind::CiValues([2].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("ClassifyDurableTail"),
        crate::identity::FieldId::from_trusted_catalog_literal("dangling_tool_use_count"),
        crate::InputFieldDomainKind::CiValues([0].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("ClassifyDurableTail"),
        crate::identity::FieldId::from_trusted_catalog_literal("orphan_tool_result_count"),
        crate::InputFieldDomainKind::CiValues([0].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("RecoverSessionInstructionState"),
        crate::identity::FieldId::from_trusted_catalog_literal("target_generation"),
        crate::InputFieldDomainKind::CiValues([2].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("RecoverSessionInstructionState"),
        crate::identity::FieldId::from_trusted_catalog_literal("entry_sequence"),
        crate::InputFieldDomainKind::CiValues([0].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("RecoverSessionInstructionEffective"),
        crate::identity::FieldId::from_trusted_catalog_literal("generation"),
        crate::InputFieldDomainKind::CiValues([0].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("RecoverSessionInstructionEffective"),
        crate::identity::FieldId::from_trusted_catalog_literal("last_entry_sequence"),
        crate::InputFieldDomainKind::CiValues([0, 1].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("SetSessionInstruction"),
        crate::identity::FieldId::from_trusted_catalog_literal("body_bytes"),
        crate::InputFieldDomainKind::CiValues([1].into_iter().collect()),
    )
}

/// Canonical SessionTurnAdmissionMachine — the live ephemeral turn-admission
/// gate (`EphemeralSessionService` turn-admission slot). Multi-phase admission
/// lifecycle with a `ShuttingDown` terminal.
pub fn dsl_session_turn_admission_machine() -> MachineSchema {
    session_turn_admission_schema_metadata()
        .attach_to(session_turn_admission::SessionTurnAdmissionMachineState::schema())
}

pub fn dsl_session_turn_admission_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_session_turn_admission_machine(),
        SESSION_TURN_ADMISSION_PRODUCTION_RUST_CRATE,
        SESSION_TURN_ADMISSION_PRODUCTION_RUST_MODULE,
    )
}

pub fn session_turn_admission_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            // The phase enum is referenced as a typed field on the
            // `TurnAdmissionProjected` effect, so it needs a named-type binding.
            NamedTypeBinding::string_enum(
                "TurnAdmissionPhase",
                &["Idle", "Admitted", "Running", "Completing", "ShuttingDown"],
            ),
            // WAVE G1 fold (#345 keep-alive tri-state).
            NamedTypeBinding::string_enum(
                "RuntimeKeepAliveRequest",
                &["Enable", "Disable", "Preserve"],
            ),
            // Dogma K13: machine-resolved persistence decision replaces the
            // former `persist_keep_alive: bool` effect payload that collapsed
            // Disable and Preserve.
            NamedTypeBinding::string_enum(
                "RuntimeKeepAlivePersistenceDecision",
                &["PersistEnabled", "PersistDisabled", "PreserveExisting"],
            ),
            NamedTypeBinding::string_enum(
                "StartTurnExecutionKind",
                &["ContentTurn", "ResumePending", "ResumeRun"],
            ),
            NamedTypeBinding::string_enum(
                "StartTurnDisposition",
                &[
                    "RunContentTurn",
                    "RunPending",
                    "NoPendingBoundary",
                    "ResumeRun",
                ],
            ),
            NamedTypeBinding::string_enum("StartTurnPublicTerminal", &["NoPendingBoundary"]),
            NamedTypeBinding::string_enum(
                "StartTurnDispatchAuthorization",
                &["Authorized", "Cancelled"],
            ),
            // 0.7.2 disciplined shell inputs (D2a): the typed "session
            // archived" terminal for admission inputs that legitimately race
            // archive/discard teardown.
            NamedTypeBinding::string_enum("TurnAdmissionShutdownTerminal", &["SessionArchived"]),
            // Pending-continuation disposition is owned by the canonical
            // SessionDocumentMachine and consumed here as a typed input. The
            // meerkat-session shell drives SessionDocumentMachine first and
            // mirrors the disposition into this machine's input.
            NamedTypeBinding::string_enum(
                "PendingContinuationDisposition",
                &["RunPending", "NoPendingBoundary"],
            ),
        ],
        Vec::new(),
    )
}

/// Non-canonical support schema used only to emit generated session
/// persistence-version authority into `meerkat-core`.
pub fn dsl_session_persistence_version_authority_machine() -> MachineSchema {
    session_persistence_version_authority_schema_metadata().attach_to(
        session_persistence_version_authority::SessionPersistenceVersionAuthorityMachineState::schema(
        ),
    )
}

pub fn dsl_session_persistence_version_authority_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_session_persistence_version_authority_machine(),
        SESSION_PERSISTENCE_VERSION_AUTHORITY_PRODUCTION_RUST_CRATE,
        SESSION_PERSISTENCE_VERSION_AUTHORITY_PRODUCTION_RUST_MODULE,
    )
}

fn registration_phase_binding() -> NamedTypeBinding {
    NamedTypeBinding::string_enum("RegistrationPhase", &["Queuing", "Active", "Draining"])
}

/// A registration-scoped handoff, outside the durable machine registry.
/// Its private runtime expansion is checked against this catalog schema.
pub fn actor_materialization_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::type_path(
                "ClaimId",
                "crate::catalog::dsl::actor_materialization::ClaimId",
            ),
            NamedTypeBinding::type_path_enum(
                "MeerkatPhase",
                "crate::catalog::dsl::meerkat_machine::MeerkatPhase",
                &meerkat_machine::MeerkatMachineState::schema()
                    .state
                    .phase
                    .variants
                    .iter()
                    .map(|variant| variant.name.as_str())
                    .collect::<Vec<_>>(),
            ),
            registration_phase_binding(),
        ],
        Vec::new(),
    )
    .with_tlc_model(crate::MachineTlcModel {
        ci: actor_slot_profile(),
        deep: actor_slot_profile(),
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 10,
            seq_limit: 1,
            set_limit: 2,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    })
}

// A returning builder and a different claimant must both be in the model.
// No claim ID would make almost every transition unreachable.
fn actor_slot_profile() -> crate::MachineTlcProfile {
    crate::MachineTlcProfile {
        named_values: [(
            crate::identity::NamedTypeId::from_trusted_catalog_literal("ClaimId"),
            vec![
                crate::TlcValue::String("red".into()),
                crate::TlcValue::String("green".into()),
            ],
        )]
        .into_iter()
        .collect(),
    }
}

pub fn actor_materialization_production_schema() -> MachineSchema {
    with_production_rust_binding(
        actor_materialization_schema_metadata()
            .attach_to(actor_materialization::ActorMaterializationState::schema()),
        "meerkat-runtime",
        "actor_materialization",
    )
}

pub fn session_persistence_version_authority_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![NamedTypeBinding::string_enum(
            "SessionPersistenceVersionField",
            &[
                "SessionEnvelope",
                "StoredInputState",
                "SessionMetadataSchema",
            ],
        )],
        Vec::new(),
    )
}

runtime_internal_inputs!(
    MobHostBindingAuthorityRuntimeInternalInput,
    MOB_HOST_BINDING_AUTHORITY_RUNTIME_INTERNAL_INPUTS,
    mob_host_binding_authority::MobHostBindingAuthorityInputVariant,
    [
        // Host bind/rebind/revoke + generic host-addressed admission: the host
        // comms acceptor observes envelope facts and feeds them typed; the
        // authority adjudicates (plan §6.3, A11).
        ResolveHostBind,
        ResolveHostRebind,
        RevokeHostBinding,
        ResolveHostCommandAdmission,
        // Materialize dedup/preflight adjudication + success recorder driven
        // by the materialize executor (§14 R7/R8).
        ResolveMaterializeAdmission,
        ResolveMaterializePreflight,
        RecordMaterializedMember,
        // Release admission mirror + disposal recorder (§19.L3).
        ResolveReleaseAdmission,
        RecordMemberRelease,
        // Turn-outcome journal recorder (§18 O2).
        RecordTurnOutcome,
        CancelTrackedInput,
        CompleteTrackedInputCancel,
    ]
);

/// Non-canonical scoped-authority schema (plan §21.5): the member host's
/// mob-keyed binding/admission/dedup authority. Registered for production-
/// schema parity via `crates/meerkat-mob/tests/mob_host_binding_authority.rs`
/// (`production_schema_matches_catalog_schema`), not for canonical gates.
pub fn dsl_mob_host_binding_authority_machine() -> MachineSchema {
    mob_host_binding_authority_schema_metadata()
        .attach_to(mob_host_binding_authority::MobHostBindingAuthorityState::schema())
}

pub fn dsl_mob_host_binding_authority_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_mob_host_binding_authority_machine(),
        MOB_HOST_BINDING_AUTHORITY_PRODUCTION_RUST_CRATE,
        MOB_HOST_BINDING_AUTHORITY_PRODUCTION_RUST_MODULE,
    )
}

pub fn mob_host_binding_authority_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string("MobId"),
            NamedTypeBinding::string("AgentIdentity"),
            NamedTypeBinding::string("SessionId"),
            NamedTypeBinding::string("InputId"),
            NamedTypeBinding::u64("Generation"),
            NamedTypeBinding::u64("FenceToken"),
            NamedTypeBinding::type_path(
                "PeerId",
                "crate::catalog::dsl::mob_host_binding_authority::PeerId",
            ),
            NamedTypeBinding::type_path(
                "PeerSigningKey",
                "crate::catalog::dsl::mob_host_binding_authority::PeerSigningKey",
            ),
            NamedTypeBinding::type_path_struct(
                "MemberKey",
                "crate::catalog::dsl::mob_host_binding_authority::MemberKey",
                vec![
                    TypePathStructField::named("mob_id", "MobId"),
                    TypePathStructField::named("agent_identity", "AgentIdentity"),
                ],
            ),
            // DEC-5: the turn journal key is mob-keyed.
            NamedTypeBinding::type_path_struct(
                "TurnKey",
                "crate::catalog::dsl::mob_host_binding_authority::TurnKey",
                vec![
                    TypePathStructField::named("mob_id", "MobId"),
                    TypePathStructField::named("agent_identity", "AgentIdentity"),
                    TypePathStructField::named("generation", "Generation"),
                    TypePathStructField::named("fence_token", "FenceToken"),
                    TypePathStructField::named("input_id", "InputId"),
                ],
            ),
            NamedTypeBinding::string_enum("HostBindingPhase", &["Bound"]),
            NamedTypeBinding::string_enum(
                "HostAdmissionRejectKind",
                &[
                    "NotBound",
                    "StaleSupervisor",
                    "SenderMismatch",
                    "InvalidBootstrapToken",
                    "AddressMismatch",
                    "StaleFence",
                    "AlreadyBound",
                    "Unsupported",
                    "TurnDirectiveUnsupported",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MaterializeRejectKind",
                &[
                    "NotBound",
                    "StaleFence",
                    "SpecDigestMismatch",
                    "ModelUnresolvable",
                    "AuthBindingUnresolvable",
                    "EnvKeysMissing",
                    "McpCommandMissing",
                    "RealmBackendUnavailable",
                    "MemoryStoreUnavailable",
                    "EngineProtocolUnsupported",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberSessionDisposal",
                &[
                    "Archived",
                    "RuntimeReleasedOnlyHostOwned",
                    "RuntimeReleasedOnlyNoDurableSessions",
                ],
            ),
            NamedTypeBinding::string_enum(
                "FlowTurnOutcomeKind",
                &["Completed", "Failed", "Canceled"],
            ),
            NamedTypeBinding::string_enum(
                "TrackedInputCancelKind",
                &["NoEffect", "Cancelling", "Cancelled"],
            ),
        ],
        input_variant_ids(MOB_HOST_BINDING_AUTHORITY_RUNTIME_INTERNAL_INPUTS),
    )
}

pub fn dsl_meerkat_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_meerkat_machine(),
        MEERKAT_MACHINE_PRODUCTION_RUST_CRATE,
        MEERKAT_MACHINE_PRODUCTION_RUST_MODULE,
    )
}

/// Opt-in structural record metadata for the canonical Meerkat projection.
///
/// The transition DSL and legacy schema remain shared; callers choose this
/// metadata through [`dsl_typed_meerkat_machine`], never through a name lookup.
#[allow(clippy::expect_used)]
fn meerkat_machine_typed_record_metadata() -> crate::TypedRecordMetadata {
    let named_field_type = |name| {
        TypeRef::Named(
            crate::identity::NamedTypeId::parse(name).expect("fixed structural field type"),
        )
    };
    [
        (
            crate::identity::NamedTypeId::parse("SessionLlmCapabilitySurface")
                .expect("fixed typed record name"),
            crate::TypedRecordBinding::new(
                "crate::catalog::dsl::meerkat_machine::SessionLlmCapabilitySurface",
                vec![
                    crate::TypedRecordField::new("supports_temperature", TypeRef::Bool),
                    crate::TypedRecordField::new("supports_thinking", TypeRef::Bool),
                    crate::TypedRecordField::new("supports_reasoning", TypeRef::Bool),
                    crate::TypedRecordField::new("inline_video", TypeRef::Bool),
                    crate::TypedRecordField::new("vision", TypeRef::Bool),
                    crate::TypedRecordField::new("image_input", TypeRef::Bool),
                    crate::TypedRecordField::new("image_tool_results", TypeRef::Bool),
                    crate::TypedRecordField::new("supports_web_search", TypeRef::Bool),
                    crate::TypedRecordField::new("image_generation", TypeRef::Bool),
                    crate::TypedRecordField::new("realtime", TypeRef::Bool),
                    crate::TypedRecordField::new(
                        "call_timeout_secs",
                        TypeRef::Option(Box::new(TypeRef::U64)),
                    ),
                ],
            ),
        ),
        (
            crate::identity::NamedTypeId::parse("SessionLlmIdentity")
                .expect("fixed typed record name"),
            crate::TypedRecordBinding::new(
                "crate::catalog::dsl::meerkat_machine::SessionLlmIdentity",
                vec![
                    crate::TypedRecordField::new("model", TypeRef::String),
                    crate::TypedRecordField::new("provider", named_field_type("Provider")),
                    crate::TypedRecordField::new(
                        "self_hosted_server_id",
                        TypeRef::Option(Box::new(TypeRef::String)),
                    ),
                    crate::TypedRecordField::new(
                        "provider_params_repr",
                        TypeRef::Option(Box::new(TypeRef::String)),
                    ),
                    crate::TypedRecordField::new(
                        "auth_binding",
                        TypeRef::Option(Box::new(named_field_type("AuthBindingRef"))),
                    ),
                ],
            ),
        ),
        (
            crate::identity::NamedTypeId::parse("SessionToolVisibilityDelta")
                .expect("fixed typed record name"),
            crate::TypedRecordBinding::new(
                "crate::catalog::dsl::meerkat_machine::SessionToolVisibilityDelta",
                vec![
                    crate::TypedRecordField::new(
                        "previous_capability_base_filter",
                        named_field_type("ToolFilter"),
                    ),
                    crate::TypedRecordField::new(
                        "current_capability_base_filter",
                        named_field_type("ToolFilter"),
                    ),
                    crate::TypedRecordField::new("committed_visible_set_changed", TypeRef::Bool),
                    crate::TypedRecordField::new("revision_bumped", TypeRef::Bool),
                ],
            ),
        ),
        (
            crate::identity::NamedTypeId::parse("SessionToolVisibilityState")
                .expect("fixed typed record name"),
            crate::TypedRecordBinding::new(
                "crate::catalog::dsl::meerkat_machine::SessionToolVisibilityState",
                vec![
                    crate::TypedRecordField::new(
                        "capability_base_filter",
                        named_field_type("ToolFilter"),
                    ),
                    crate::TypedRecordField::new(
                        "inherited_base_filter",
                        named_field_type("ToolFilter"),
                    ),
                    crate::TypedRecordField::new(
                        "policy_base_filter",
                        named_field_type("ToolFilter"),
                    ),
                    crate::TypedRecordField::new("active_filter", named_field_type("ToolFilter")),
                    crate::TypedRecordField::new("staged_filter", named_field_type("ToolFilter")),
                    crate::TypedRecordField::new(
                        "active_requested_deferred_names",
                        TypeRef::Set(Box::new(named_field_type("ToolName"))),
                    ),
                    crate::TypedRecordField::new(
                        "staged_requested_deferred_names",
                        TypeRef::Set(Box::new(named_field_type("ToolName"))),
                    ),
                    crate::TypedRecordField::new("active_revision", TypeRef::U64),
                    crate::TypedRecordField::new("staged_revision", TypeRef::U64),
                    crate::TypedRecordField::new(
                        "requested_witnesses",
                        TypeRef::Map(
                            Box::new(named_field_type("ToolName")),
                            Box::new(named_field_type("ToolVisibilityWitness")),
                        ),
                    ),
                    crate::TypedRecordField::new(
                        "filter_witnesses",
                        TypeRef::Map(
                            Box::new(named_field_type("ToolName")),
                            Box::new(named_field_type("ToolVisibilityWitness")),
                        ),
                    ),
                ],
            ),
        ),
    ]
    .into_iter()
    .collect()
}

/// The explicitly opted-in structural projection of the same Meerkat DSL.
#[allow(clippy::expect_used)]
pub fn dsl_typed_meerkat_machine() -> crate::TypedMachineSchema {
    let mut schema = dsl_meerkat_machine();
    schema.tlc_model = Some(meerkat_handoff_tlc::model());
    crate::TypedMachineSchema::try_new(schema, meerkat_machine_typed_record_metadata())
        .expect("canonical typed Meerkat schema is valid")
}

pub fn meerkat_machine_schema_metadata() -> MachineSchemaMetadata {
    let mut metadata = machine_schema_metadata(
        vec![
            NamedTypeBinding::u64("BoundarySequence"),
            NamedTypeBinding::u64("FenceToken"),
            NamedTypeBinding::u64("Generation"),
            NamedTypeBinding::string("AgentRuntimeId"),
            NamedTypeBinding::string("AgentIdentity"),
            NamedTypeBinding::string("RuntimeEpochId"),
            NamedTypeBinding::string("CommsRuntimeId"),
            // WAVE G1 fold (#51): machine-owned staged realtime transcript item
            // role/lane classifiers carried on the RealtimeTranscriptAppended effect.
            NamedTypeBinding::string_enum("RealtimeTranscriptRoleKind", &["User", "Assistant"]),
            NamedTypeBinding::string_enum(
                "LiveDelegationReconciliation",
                &["Provisional", "Confirmed", "MaterialConflict", "Missing"],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextAppendObservation",
                &["Delivered", "Rejected", "Ambiguous", "InterruptedByClose"],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextRowDisposition",
                &[
                    "MirrorParentText",
                    "AlreadyPresentInLiveChannel",
                    "AssistantObservation",
                    "ExcludedFromLiveContext",
                    "ReassertCausalTail",
                    "ReplayRuntimeWork",
                    "ReassertAssistantOutput",
                    "ReplayTextChat",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextPayloadAvailability",
                &["NoPayload", "Materializable"],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextRowSource",
                &["Conversation", "RuntimeWork", "TextChat"],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextRowAuthor",
                &["User", "Assistant", "Runtime"],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextPreparationPhase",
                &[
                    "Capturing",
                    "Generating",
                    "Delivering",
                    "ProviderAcknowledged",
                    "Failed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextPreparationFailure",
                &[
                    "Capture",
                    "Generation",
                    "TimedOut",
                    "InputTooLarge",
                    "OutputTooLarge",
                    "Empty",
                    "StaleSnapshot",
                    "Unsupported",
                    "SourceRead",
                    "ProducerPanicked",
                    "DeliveryRejected",
                    "DeliveryAmbiguous",
                    "Cancelled",
                    "AuthorityRejected",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveContextDeliveryReadiness",
                &["Ready", "Pending", "Failed", "Revoked"],
            ),
            NamedTypeBinding::string_enum(
                "LiveConversationStartCause",
                &["UserTurn", "ClientDelegation", "SpokenCanonicalRow"],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationResultDisposition",
                &["OpenTurn", "DeferredContext"],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationResultDeliveryObservation",
                &["Delivered", "Rejected", "Ambiguous", "InterruptedByClose"],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationResultSpeechDisposition",
                &[
                    "Eligible",
                    "SuppressedByNewerUserTurn",
                    "NotDelivered",
                    "Unmeasured",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationWorkerPhase",
                &[
                    "StartAuthorized",
                    "Running",
                    "CancelAuthorized",
                    "Terminal",
                    "RetirementAuthorized",
                    "Retired",
                    "Failed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationWorkerOwnership",
                &["OwnedMember", "ExistingMember"],
            ),
            NamedTypeBinding::string_enum(
                "LiveMemberTurnReasoning",
                &["None", "Low", "Medium", "High", "Xhigh", "Max"],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationCancellationReason",
                &[
                    "Abandoned",
                    "Superseded",
                    "TranscriptConflict",
                    "TranscriptMissing",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationCancellationOutcome",
                &["Cancelled", "AlreadyTerminal", "Failed"],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationWorkerTerminalKind",
                &["Completed", "Cancelled", "Failed", "Blocked"],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationScheduleState",
                &[
                    "Created",
                    "Claimed",
                    "Running",
                    "Completed",
                    "Blocked",
                    "Cancelled",
                    "Failed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveDelegationNarrationKind",
                &[
                    "Queued",
                    "Claimed",
                    "Blocked",
                    "Completed",
                    "SourceBusy",
                    "Failed",
                    "FinishedPending",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveExecutionChannelPhase",
                &["Pending", "Active", "Revoked"],
            ),
            NamedTypeBinding::string_enum(
                "LiveAssistantTurnOrigin",
                &["ForegroundCorrelated", "ProviderInitiated"],
            ),
            NamedTypeBinding::string_enum(
                "LiveExecutionMode",
                &["FunctionBridge", "ClientContext"],
            ),
            NamedTypeBinding::string_enum(
                "LiveBridgeOperationPhase",
                &[
                    "PreFinalInference",
                    "FinalInputAuthorized",
                    "ExecutionRunning",
                    "CancellationAuthorized",
                    "ExecutionTerminal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveBridgeEffectKind",
                &[
                    "ModelComputation",
                    "ReadOnlyMemorySnapshot",
                    "ToolDispatch",
                    "DurableMemoryMutation",
                    "Comms",
                    "HelperSpawn",
                    "ExternalIo",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveBridgeEffectOutcome",
                &["Committed", "Failed", "Unknown"],
            ),
            NamedTypeBinding::string_enum(
                "MeerkatExecutionTerminal",
                &[
                    "Completed",
                    "Rejected",
                    "Failed",
                    "TimedOut",
                    "Unrecoverable",
                    "Cancelled",
                    "Superseded",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveBridgeCancellationReason",
                &["BargeIn", "ChannelClose", "Restart", "ProtocolDrift"],
            ),
            NamedTypeBinding::string_enum(
                "LiveBridgeOutputKind",
                &["Success", "FailureProjection"],
            ),
            NamedTypeBinding::string_enum(
                "LiveBridgeSubmissionState",
                &[
                    "SubmissionAuthorized",
                    "SubmissionAttemptClaimed",
                    "LocalWriteCompletedAwaitingProof",
                    "ProviderProcessed",
                    "ProviderRejected",
                    "SubmissionAmbiguous",
                    "CallExpired",
                    "CallAbandonedByClose",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveBridgeSubmissionObservation",
                &[
                    "ProviderProcessed",
                    "ProviderRejected",
                    "SubmissionAmbiguous",
                    "CallExpired",
                    "CallAbandonedByClose",
                ],
            ),
            // Durable-tail recovery authorization vocabulary. The class
            // mirrors SessionDocumentMachine's classification (same wire
            // strings); the disposition is this machine's verdict.
            NamedTypeBinding::string_enum(
                "DurableTailRecoveryClass",
                &[
                    "CompletedCandidate",
                    "InterruptedRepairableCandidate",
                    "Ambiguous",
                    "ContinuableCandidate",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DurableTailRecoveryDisposition",
                &[
                    "RefuseRecovery",
                    "CommitCompleted",
                    "RepairAndCommitInterrupted",
                    "CommitCompletedRetainInputs",
                    "HoldIntact",
                    "ContinueRun",
                    "OperatorRepairAndCommitInterrupted",
                ],
            ),
            // Typed projections of the persisted machine-lifecycle row and
            // its current-run fact, observed by the shell at recovery
            // authorization time and judged by the machine guards.
            NamedTypeBinding::string_enum(
                "DurableRecoveryObservedLifecycle",
                &[
                    "MissingRow",
                    "Idle",
                    "Retired",
                    "NonQuiescent",
                    "Undecodable",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DurableRecoveryObservedRun",
                &["NoRun", "CandidateRun", "OtherRun"],
            ),
            // Durable evidence the recovery guards judge instead of a shell
            // predicate: what the committed receipts say about the candidate's
            // own content, and whether durable identity can attribute the
            // input rows the recovered boundary would terminalize. The
            // fail-closed variant is listed FIRST so the generated kernel's
            // first-variant default lands on it too.
            NamedTypeBinding::string_enum(
                "DurableRecoveryPriorCommit",
                &[
                    "DivergesFromCandidate",
                    "NoPriorCommit",
                    "PrecedesCandidate",
                    "MatchesCandidate",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DurableRecoveryInputEvidence",
                &["Unfenceable", "UnboundContentInput", "AllBoundOrInert"],
            ),
            NamedTypeBinding::string_enum(
                "OperatorTailRoute",
                &["OrdinaryProbe", "Ambiguous", "InspectStranded"],
            ),
            NamedTypeBinding::string_enum(
                "OperatorTailRowAction",
                &[
                    "Hold",
                    "Consume",
                    "Retain",
                    "InspectReceipts",
                    "Requeue",
                    "Unbound",
                ],
            ),
            // The recovery drive's store-proven exclusive write authority over
            // the session, and its role. The fail-closed NotProven is FIRST,
            // as above.
            NamedTypeBinding::string_enum(
                "DurableRecoveryOwnership",
                &["NotProven", "ExclusiveHost", "ExclusiveWriter"],
            ),
            NamedTypeBinding::string_enum("RealtimeTranscriptLaneKind", &["Display", "Spoken"]),
            NamedTypeBinding::string("AuthBindingRef"),
            NamedTypeBinding::string_enum(
                meerkat_core::turn_execution_authority::ContentShape::SCHEMA_TYPE_NAME,
                &meerkat_core::turn_execution_authority::ContentShape::SCHEMA_VARIANTS,
            ),
            NamedTypeBinding::string_enum(
                "DrainExitReason",
                &[
                    "IdleTimeout",
                    "Dismissed",
                    "Failed",
                    "Aborted",
                    "SessionShutdown",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DrainMode",
                &["Timed", "AttachedSession", "PersistentHost"],
            ),
            NamedTypeBinding::string_enum(
                "DrainPhase",
                &["Inactive", "Running", "Stopped", "ExitedRespawnable"],
            ),
            NamedTypeBinding::string_enum(
                "ExternalToolSurfaceBaseState",
                &["Absent", "Active", "Removing", "Removed"],
            ),
            NamedTypeBinding::string_enum(
                "ExternalToolSurfaceDeltaOperation",
                &["None", "Add", "Remove", "Reload"],
            ),
            NamedTypeBinding::string_enum(
                "ExternalToolSurfaceDeltaPhase",
                &["None", "Pending", "Applied", "Draining", "Failed", "Forced"],
            ),
            NamedTypeBinding::string_enum(
                "ExternalToolSurfaceFailureCause",
                &["PendingFailed", "SurfaceDraining", "SurfaceUnavailable"],
            ),
            NamedTypeBinding::string_enum("InboundPeerRequestState", &["Received", "Replied"]),
            NamedTypeBinding::string("InputId"),
            NamedTypeBinding::string_enum(
                "AdmissionInputKind",
                &[
                    "Prompt",
                    "PeerMessage",
                    "PeerRequest",
                    "PeerResponseProgress",
                    "PeerResponseTerminal",
                    "FlowStep",
                    "ExternalEvent",
                    "Continuation",
                    "Operation",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionContinuationKind",
                &["Ordinary", "WorkgraphAttention"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionTurnAppendShape",
                &["FollowUpOnly", "Untyped", "InTurnEligible"],
            ),
            NamedTypeBinding::string_enum(
                "LiveBoundaryDelivery",
                &["FollowUpOnly", "RequestOnly", "DurableAppend"],
            ),
            NamedTypeBinding::string_enum("LiveBoundaryJoinPhase", &["Published", "Retained"]),
            NamedTypeBinding::string_enum(
                "LiveBoundaryJoinObservation",
                &["NotApplied", "AppliedRetained", "AppliedDiscarded"],
            ),
            NamedTypeBinding::string_enum(
                "InputDurabilityKind",
                &["Durable", "Ephemeral", "Derived", "Missing"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionInputOriginKind",
                &["Operator", "Peer", "Flow", "System", "External"],
            ),
            NamedTypeBinding::string_enum("StarterWorkKind", &["Unbound", "Retained"]),
            NamedTypeBinding::string_enum(
                "StarterJobEndKind",
                &[
                    "Completed",
                    "Failed",
                    "Cancelled",
                    "WorkerLost",
                    "NeedsAttention",
                ],
            ),
            NamedTypeBinding::string_enum(
                "StarterJobEndApplier",
                &["LiveAttempt", "RecoveryPass", "CancelEntry", "StartCall"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionPolicyApplyMode",
                &["StageRunStart", "StageRunBoundary", "InjectNow", "Ignore"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionPolicyWakeMode",
                &["WakeIfIdle", "InterruptYielding", "None"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionPolicyQueueMode",
                &["None", "Fifo", "Coalesce", "Supersede", "Priority"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionPolicyConsumePoint",
                &[
                    "OnAccept",
                    "OnApply",
                    "OnRunStart",
                    "OnRunComplete",
                    "ExplicitAck",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionPolicyDrainPolicy",
                &["QueueNextTurn", "SteerBatch", "Immediate", "Ignore"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionRoutingDisposition",
                &["Queue", "Steer", "Immediate", "Drop"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionRunApplyBoundary",
                &["RunStart", "RunCheckpoint", "Immediate"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionRuntimeExecutionKind",
                &["ContentTurn", "ResumePending"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionPeerResponseTerminalApplyIntent",
                &["AppendContentAndRun"],
            ),
            NamedTypeBinding::string_enum("AdmissionPlanKind", &["ConsumedOnAccept", "Queued"]),
            NamedTypeBinding::string_enum(
                "AdmissionQueueActionKind",
                &["None", "EnqueueTo", "EnqueueFront"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionExistingQueuedActionKind",
                &["None", "Coalesce", "Supersede"],
            ),
            NamedTypeBinding::string_enum("AdmissionValidationResultKind", &["Accept", "Reject"]),
            NamedTypeBinding::string_enum(
                "PeerResponseTerminalObservedStatus",
                &["NotPeerTerminal", "Completed", "Failed", "Cancelled"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionRejectReasonKind",
                &[
                    "DurabilityMissing",
                    "ExternalDerivedDurabilityForbidden",
                    "DerivedDurabilityForbiddenForInputKind",
                    "PeerHandlingModeInvalid",
                    "PeerResponseTerminalInvalid",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionIdempotencyResultKind",
                &["Accept", "Deduplicated"],
            ),
            NamedTypeBinding::string_enum(
                "OpRegistrationAdmissionResultKind",
                &["Accept", "Reject"],
            ),
            NamedTypeBinding::string_enum(
                "OpRegistrationRejectReasonKind",
                &["AlreadyRegistered", "MaxConcurrentExceeded"],
            ),
            NamedTypeBinding::string_enum(
                "SessionRegistrationRejectReasonKind",
                &["RuntimeEpochConflict", "UnregisterTeardownInProgress"],
            ),
            NamedTypeBinding::string_enum(
                "OperationPublicResultClass",
                &[
                    "MissingAuthority",
                    "Running",
                    "Completed",
                    "Failed",
                    "Cancelled",
                ],
            ),
            NamedTypeBinding::type_path("OperationResult", "meerkat_core::ops::OperationResult"),
            // K8b fold: the ops terminal payload is the domain type itself —
            // `meerkat_core::ops_lifecycle::OperationTerminalOutcome` — carried
            // typed through the machine (no JSON-string codec). The structural
            // variant declarations give the model/oracle a faithful finite
            // domain for variant-matches-kind guards.
            NamedTypeBinding::type_path_enum_with_structural_variants(
                "OpTerminalPayload",
                "meerkat_core::ops_lifecycle::OperationTerminalOutcome",
                &["Retired"],
                vec![
                    TypePathEnumStructuralVariant::with_fields(
                        "Completed",
                        vec![TypePathEnumPayloadField::named("result", "OperationResult")],
                    ),
                    TypePathEnumStructuralVariant::with_fields(
                        "Failed",
                        vec![TypePathEnumPayloadField::string("error")],
                    ),
                    TypePathEnumStructuralVariant::with_fields(
                        "Aborted",
                        vec![TypePathEnumPayloadField::optional_string("reason")],
                    ),
                    TypePathEnumStructuralVariant::with_fields(
                        "Cancelled",
                        vec![TypePathEnumPayloadField::optional_string("reason")],
                    ),
                    TypePathEnumStructuralVariant::with_fields(
                        "Terminated",
                        vec![TypePathEnumPayloadField::string("reason")],
                    ),
                ],
            ),
            NamedTypeBinding::string_enum("OperationCompletionFeedClass", &["Emit", "Suppress"]),
            NamedTypeBinding::string_enum("OperationCompletionWakeClass", &["Wake", "Ignore"]),
            NamedTypeBinding::string_enum("OperationDurabilityClass", &["Retain", "Discard"]),
            NamedTypeBinding::string_enum(
                "OpLifecycleActionKind",
                &[
                    "Start",
                    "Fail",
                    "PeerReady",
                    "ProgressReported",
                    "Complete",
                    "Abort",
                    "Cancel",
                    "RetireRequested",
                    "RetireCompleted",
                    "Terminate",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OpLifecycleRejectReasonKind",
                &[
                    "OperationNotFound",
                    "InvalidTransition",
                    "PeerNotExpected",
                    "AlreadyPeerReady",
                ],
            ),
            NamedTypeBinding::string_enum("WaitAllAdmissionResultKind", &["Accept", "Reject"]),
            NamedTypeBinding::string_enum(
                "WaitAllRejectReasonKind",
                &[
                    "DuplicateOperation",
                    "WaitAlreadyActive",
                    "OperationNotFound",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RecoveredInputObservedPhase",
                &[
                    "Accepted",
                    "Queued",
                    "Staged",
                    "Applied",
                    "AppliedPendingConsumption",
                    "Consumed",
                    "Superseded",
                    "Coalesced",
                    "Abandoned",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RecoveredInputNormalizationReasonKind",
                &[
                    "QueueAccepted",
                    "RollbackStaged",
                    "BoundaryReceiptCommitted",
                    "MissingBoundaryReceipt",
                    "ResumableRun",
                ],
            ),
            NamedTypeBinding::string_enum(
                "InputAbandonReason",
                &[
                    "Retired",
                    "Reset",
                    "Stopped",
                    "Destroyed",
                    "Cancelled",
                    "MaxAttemptsExhausted",
                    "NeverExecuted",
                    "ToolProcessInterrupted",
                    "RequeueExpired",
                    "ResumeRefused",
                    "ResumedRunFailed",
                ],
            ),
            NamedTypeBinding::string_enum("InputLane", &["Queue", "Steer"]),
            NamedTypeBinding::string_enum(
                "RunStartHoldReason",
                &[
                    "MobStop",
                    "ToolsNotPublished",
                    "HostPreparation",
                    "HostRecovery",
                ],
            ),
            NamedTypeBinding::string_enum("SessionResidencyOwner", &["Session", "Composition"]),
            NamedTypeBinding::string_enum(
                "EmptyResumeRetirementVerdict",
                &["Retire", "KeepServing"],
            ),
            NamedTypeBinding::string_enum(
                "RetainedRunSettleVerdict",
                &["Accepted", "Busy", "NotRetained"],
            ),
            NamedTypeBinding::string_enum(
                "CompactionRequestVerdict",
                &["Requested", "AlreadyRequested", "NotServing"],
            ),
            NamedTypeBinding::string_enum(
                "QueuedInputAbandonDisposition",
                &["Abandoned", "NotQueued", "AlreadyTerminal", "Untracked"],
            ),
            NamedTypeBinding::string_enum("OperatorNoticePhase", &["Pending", "Told"]),
            NamedTypeBinding::string_enum(
                "InputAcknowledgeDisposition",
                &[
                    "Acknowledged",
                    "AlreadyAcknowledged",
                    "NotTold",
                    "Untracked",
                    "Closed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "InputPhase",
                &[
                    "Queued",
                    "Staged",
                    "Applied",
                    "AppliedPendingConsumption",
                    "Consumed",
                    "Superseded",
                    "Coalesced",
                    "Abandoned",
                ],
            ),
            NamedTypeBinding::string_enum(
                "InputTerminalKind",
                &["Consumed", "Superseded", "Coalesced", "Abandoned"],
            ),
            NamedTypeBinding::string_enum(
                "InputPublicLifecycleState",
                &[
                    "Accepted",
                    "Queued",
                    "Staged",
                    "Applied",
                    "AppliedPendingConsumption",
                    "Consumed",
                    "Superseded",
                    "Coalesced",
                    "Abandoned",
                ],
            ),
            NamedTypeBinding::string_enum(
                "InputPublicTerminalOutcome",
                &[
                    "Completed",
                    "Abandoned",
                    "Superseded",
                    "Coalesced",
                    "Cancelled",
                ],
            ),
            NamedTypeBinding::string_enum(
                "InteractionStreamState",
                &[
                    "Reserved",
                    "Attached",
                    "Completed",
                    "Expired",
                    "ClosedEarly",
                    "Abandoned",
                ],
            ),
            NamedTypeBinding::string_enum(
                "InteractionStreamAbandonReason",
                &[
                    "SendFailed",
                    "AdmissionRejected",
                    "ResponseRejected",
                    "TerminalDeliveryFailed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LlmRetryFailureKind",
                &[
                    "RateLimited",
                    "NetworkTimeout",
                    "CallTimeout",
                    "RetryableProviderError",
                ],
            ),
            NamedTypeBinding::string_enum("CallTimeoutSource", &["CallBudget", "TurnBudget"]),
            NamedTypeBinding::string_enum(
                "CallTimeoutVerdict",
                &["RetryableCallTimeout", "TerminalTurnBudget"],
            ),
            NamedTypeBinding::string_enum(
                "LiveOpenAdmissionRejection",
                &[
                    "AlreadyBound",
                    "ChannelAlreadyBound",
                    "LifecycleClosed",
                    "RevokedChannelId",
                ],
            ),
            NamedTypeBinding::string_enum("LiveRefreshPublicStatus", &["Queued"]),
            NamedTypeBinding::string_enum("LiveClosePublicStatus", &["Closed"]),
            NamedTypeBinding::string_enum(
                "LiveCloseReplayOutcome",
                &["Clean", "RowsUnrecorded", "Interrupted"],
            ),
            NamedTypeBinding::string_enum(
                "LiveCommandPublicKind",
                &[
                    "SendInput",
                    "CommitInput",
                    "Interrupt",
                    "TruncateAssistantOutput",
                    "CompleteAssistantPlayback",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveCommandRejectionReason",
                &[
                    "ChannelNotFound",
                    "NoAdapter",
                    "ChannelNotReady",
                    "UnsupportedCommand",
                    "AdapterError",
                    "InternalHostError",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveCommandRejectionPublicErrorClass",
                &["InvalidParams", "InternalError"],
            ),
            NamedTypeBinding::string_enum(
                "LiveChannelRequestPublicKind",
                &["Status", "Close", "Refresh", "WebrtcAnswer"],
            ),
            NamedTypeBinding::string_enum(
                "LiveChannelRequestRejectionReason",
                &[
                    "ChannelNotFound",
                    "NoAdapter",
                    "InvalidToken",
                    "InvalidPayload",
                    "WebrtcAnswerError",
                    "InternalHostError",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveChannelRequestRejectionPublicErrorClass",
                &["InvalidParams", "InternalError"],
            ),
            NamedTypeBinding::string_enum(
                "LiveWebrtcAnswerAdmissionRejection",
                &[
                    "TokenNotFound",
                    "TokenExpired",
                    "TokenChannelMismatch",
                    "TokenAlreadyConsumed",
                    "ChannelNotBound",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveWebsocketTokenAdmissionRejection",
                &[
                    "TokenNotFound",
                    "TokenExpired",
                    "TokenChannelMismatch",
                    "TokenAlreadyConsumed",
                    "ChannelNotBound",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LiveWebsocketTokenAdmissionPublicErrorClass",
                &["InvalidToken"],
            ),
            NamedTypeBinding::string_enum("LiveWebrtcAnswerPublicStatus", &["Answered"]),
            NamedTypeBinding::string_enum(
                "RpcEventStreamTerminalReason",
                &["RemoteEnd", "TerminalError", "ExplicitClose"],
            ),
            NamedTypeBinding::string_enum(
                "RpcEventStreamTerminalObservationKind",
                &[
                    "TransportEnded",
                    "NotificationQueueOverflow",
                    "NotificationReceiverGone",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RpcEventStreamTerminalErrorCode",
                &["StreamQueueOverflow", "StreamReceiverGone"],
            ),
            NamedTypeBinding::string_enum(
                "LiveChannelPublicStatus",
                &["Idle", "Opening", "Ready", "Degraded", "Closing", "Closed"],
            ),
            NamedTypeBinding::string_enum(
                "LiveChannelDegradationReason",
                &[
                    "Unknown",
                    "RateLimited",
                    "ProviderThrottled",
                    "NetworkUnstable",
                    "Other",
                ],
            ),
            NamedTypeBinding::string("McpServerId"),
            NamedTypeBinding::string_enum(
                "McpServerState",
                &["PendingConnect", "Connected", "Failed", "Disconnected"],
            ),
            NamedTypeBinding::string("MeerkatPhase"),
            NamedTypeBinding::string("MobId"),
            NamedTypeBinding::string("OperationId"),
            NamedTypeBinding::string("DetachedJobRealmId"),
            NamedTypeBinding::string("DetachedJobId"),
            NamedTypeBinding::string_enum(
                "OperationKind",
                &[
                    "MobMemberChild",
                    "BackgroundToolOp",
                    "BackgroundToolCapacitySlot",
                    "DetachedJobWait",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OperationSourceKind",
                &["SessionChild", "BackendPeer", "DetachedJob"],
            ),
            NamedTypeBinding::type_path_struct(
                "OperationSource",
                "crate::catalog::dsl::meerkat_machine::OperationSource",
                vec![
                    TypePathStructField::named("kind", "OperationSourceKind"),
                    TypePathStructField::optional_named("session_id", "SessionId"),
                    TypePathStructField::optional_named("peer_id", "PeerId"),
                    TypePathStructField::optional_named("address", "PeerAddress"),
                    TypePathStructField::optional_named("realm_id", "DetachedJobRealmId"),
                    TypePathStructField::optional_named("job_id", "DetachedJobId"),
                ],
            ),
            NamedTypeBinding::string_enum(
                "OperationStatus",
                &[
                    "Absent",
                    "Provisioning",
                    "Running",
                    "Retiring",
                    "Completed",
                    "Failed",
                    "Aborted",
                    "Cancelled",
                    "Retired",
                    "Terminated",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OperationTerminalOutcomeKind",
                &[
                    "Completed",
                    "Failed",
                    "Aborted",
                    "Cancelled",
                    "Retired",
                    "Terminated",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OutboundPeerRequestState",
                &[
                    "Sent",
                    "AcceptedProgress",
                    "Completed",
                    "Failed",
                    "TimedOut",
                ],
            ),
            NamedTypeBinding::string("PeerCorrelationId"),
            NamedTypeBinding::string_enum(
                "PeerIngressAdmittedKind",
                &["Message", "Request", "Response", "Ack", "PlainEvent"],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressAuthClass",
                &["Required", "SupervisorBridgeExempt"],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressEnvelopeClass",
                &["Message", "Request", "Lifecycle", "Response", "Ack"],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressInputClass",
                &[
                    "ActionableMessage",
                    "ActionableRequest",
                    "ResponseProgress",
                    "ResponseTerminal",
                    "PeerLifecycleAdded",
                    "PeerLifecycleRetired",
                    "PeerLifecycleUnwired",
                    "SilentRequest",
                    "Ack",
                    "PlainEvent",
                    "PeerLifecycleKickoff",
                ],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressLifecycleClass",
                &[
                    "PeerAdded",
                    "PeerRetired",
                    "PeerUnwired",
                    "KickoffPending",
                    "KickoffStarting",
                    "KickoffStarted",
                    "KickoffCallbackPending",
                    "KickoffFailed",
                    "KickoffCancelled",
                ],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressAuthorityPhaseClass",
                &["Absent", "Received", "Dropped", "Delivered"],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressReceiveOutcomeClass",
                &[
                    "Admitted",
                    "DroppedUntrustedSender",
                    "DroppedSessionClosed",
                    "DroppedInboxFull",
                ],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressAdmissionDiagnosticClass",
                &["TrustedAtAdmission", "UntrustedAtAdmission"],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressOwnerKind",
                &["Unattached", "SessionOwned", "MobOwned"],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressResponseStatus",
                &["Accepted", "Completed", "Failed"],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressRequestClass",
                &[
                    "Other",
                    "MobPeerAdded",
                    "MobPeerRetired",
                    "MobPeerUnwired",
                    "SupervisorBridge",
                ],
            ),
            NamedTypeBinding::string_enum(
                "PeerIngressResponseTerminality",
                &["Progress", "TerminalCompleted", "TerminalFailed"],
            ),
            NamedTypeBinding::string_enum(
                "PeerResponseAddresseeVerdict",
                &["UnknownRequest", "Requester", "NotRequester"],
            ),
            NamedTypeBinding::string_enum(
                "PeerInputEndOutcome",
                &["EndedWithoutRun", "EndedUnfinished"],
            ),
            NamedTypeBinding::string_enum(
                "InboundPeerIdClaimVerdict",
                &["Unclaimed", "ClaimedBySender", "ClaimedByAnother"],
            ),
            NamedTypeBinding::string_enum(
                "PeerResponseSenderVerdict",
                &["UnknownRequest", "Addressee", "NotAddressee"],
            ),
            NamedTypeBinding::string_enum(
                "PeerSendState",
                &[
                    "Queued",
                    "Running",
                    "Finished",
                    "RunFailed",
                    "EndedWithoutRun",
                    "EndedUnfinished",
                    "Superseded",
                    "Coalesced",
                    "OutcomeUnknown",
                ],
            ),
            NamedTypeBinding::string_enum("PeerTerminalDisposition", &["Completed", "Failed"]),
            NamedTypeBinding::string_enum(
                "PostAdmissionSignalKind",
                &[
                    "WakeLoop",
                    "InterruptYielding",
                    "RequestImmediateProcessing",
                ],
            ),
            NamedTypeBinding::string_enum("PreRunPhase", &["Idle", "Attached", "Retired"]),
            NamedTypeBinding::string_enum(
                "StagedSessionPhase",
                &["NotStaged", "Staged", "Promoting", "Closing"],
            ),
            NamedTypeBinding::string_enum(
                "MobOperatorAccessRequestKind",
                &["Inherit", "Enable", "Disable"],
            ),
            NamedTypeBinding::type_path(
                "MobIncarnationId",
                "meerkat_core::service::MobIncarnationId",
            ),
            NamedTypeBinding::type_path(
                "MobToolCallerProvenance",
                "meerkat_core::service::MobToolCallerProvenance",
            ),
            NamedTypeBinding::type_path(
                "OpaquePrincipalToken",
                "meerkat_core::service::OpaquePrincipalToken",
            ),
            NamedTypeBinding::string_enum(
                "Provider",
                &["Anthropic", "OpenAI", "Gemini", "SelfHosted", "Other"],
            ),
            registration_phase_binding(),
            NamedTypeBinding::string_enum(
                "RoutingApprovalParentKind",
                &["SwitchTurn", "ImageOperation"],
            ),
            NamedTypeBinding::string_enum(
                "RoutingApprovalPhase",
                &[
                    "Pending",
                    "PresentedToUser",
                    "Approved",
                    "Denied",
                    "SurfaceDetached",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingDenialReason",
                &[
                    "CapabilityPolicy",
                    "ApprovalRequiredButUnavailable",
                    "DeniedDuringApproval",
                    "ScopedOverrideConflict",
                    "RealtimeTransportConflict",
                ],
            ),
            NamedTypeBinding::string_enum(
                "TargetReasoningEffortVerdict",
                &[
                    "NoHeldEffort",
                    "HeldEffortAccepted",
                    "LegacyUnverified",
                    "Refused",
                    "LevelsUnreadable",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingSwitchApprovalReason",
                &[
                    "CrossProvider",
                    "CostExceedsThreshold",
                    "SafetyHold",
                    "UntilChangedFromModelOrigin",
                    "RealtimeDetachRequired",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingImageApprovalReason",
                &[
                    "CrossProvider",
                    "CostExceedsThreshold",
                    "SafetyHold",
                    "RealtimeDetachRequired",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingImagePlanDenialReason",
                &[
                    "UnsupportedTarget",
                    "UnsupportedCount",
                    "CapabilityPolicy",
                    "CostPolicy",
                    "SafetyPolicy",
                    "ApprovalRequiredButUnavailable",
                    "DeniedDuringApproval",
                    "ScopedOverrideConflict",
                    "RealtimeTransportConflict",
                    "ProjectionUnsupported",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingImageOperationPhase",
                &[
                    "Requested",
                    "PlanResolved",
                    "ScopedOverrideActive",
                    "ProviderCallInFlight",
                    "ResultCommitted",
                    "RestoringScopedOverride",
                    "Terminal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingImageTerminal",
                &[
                    "Generated",
                    "Denied",
                    "EmptyResult",
                    "RefusedByProvider",
                    "SafetyFiltered",
                    "Failed",
                    "Cancelled",
                    "Timeout",
                    "ScopedRestoreFailed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingImageTerminalObservation",
                &[
                    "Generated",
                    "EmptyResult",
                    "ProviderHttpError",
                    "ProviderNativeError",
                    "ExecutionFailed",
                    "BlobCommitFailed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingImageProviderErrorCode",
                &[
                    "Unknown",
                    "OpenAiContentFilter",
                    "OpenAiModelRefusal",
                    "GeminiSafety",
                    "GeminiModelRefusal",
                    "GeminiDeadlineExceeded",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingProviderTextDisposition",
                &["NotEmitted", "Captured", "EmittedButNotStored"],
            ),
            NamedTypeBinding::string_enum("MobPeerOverlayCommandKind", &["Wire", "Unwire"]),
            NamedTypeBinding::string_enum(
                "SupervisorBridgeCommandAdmissionResultKind",
                &["Accept", "ResumePendingRevoke", "Reject"],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorBridgeCommandRejectionKind",
                &[
                    "NotBound",
                    "StaleSupervisor",
                    "SenderMismatch",
                    "CommandNotAllowed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorCleanupCommandKind",
                &["Retire", "Observe", "Destroy", "Revoke"],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorBindAdmissionResultKind",
                &["Bootstrap", "IdempotentAck", "Reject"],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorBindRejectionKind",
                &["AlreadyBound", "SenderMismatch", "RevocationPending"],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorBindMaterialAdmissionKind",
                &[
                    "Accept",
                    "AddressMismatch",
                    "SenderMismatch",
                    "InvalidPeerSpec",
                    "InvalidBootstrapToken",
                ],
            ),
            NamedTypeBinding::string_enum(
                "TranscriptEditAdmissionKind",
                &["Admissible", "DeniedBusy"],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorAuthorizeAdmissionResultKind",
                &["Proceed", "IdempotentAck", "Reject"],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorRotationPhase",
                &[
                    "PreviousRevokePending",
                    "NextPublishPending",
                    "Completed",
                    "Rejected",
                ],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorRotationSubmissionResultKind",
                &[
                    "New",
                    "ExistingPending",
                    "ExistingTerminal",
                    "Rejected",
                    "Conflict",
                ],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorRotationObservationStatusKind",
                &[
                    "NotFound",
                    "PreviousRevokePending",
                    "NextPublishPending",
                    "Completed",
                    "Rejected",
                ],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorRotationRejectionKind",
                &[
                    "OperationConflict",
                    "NotBound",
                    "SenderMismatch",
                    "TargetEpochNotAdvanced",
                    "InvalidTarget",
                    "UnsupportedProtocolVersion",
                ],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorAuthorizeRejectionKind",
                &[
                    "NotBound",
                    "StaleSupervisor",
                    "SenderMismatch",
                    "RotationNotAllowed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingHandoffPhase",
                &["Imported", "Claimed", "Realized", "Denied", "Archived"],
            ),
            NamedTypeBinding::string("RoutingAppliedModel"),
            // One record per committed handoff request.
            //
            // Deliberately a single keyed record rather than five parallel
            // maps keyed by the same request id. Parallel maps make partial
            // writes representable — a phase without its run, a target without
            // its phase — and every one of those maps costs a slot in the
            // machine state that is copied into every future carrying it.
            // `applied_model` and `denial_reason` are optional because they
            // are outcome facts: exactly one of them is set, and only at the
            // terminal that produces it.
            NamedTypeBinding::type_path_struct(
                "ModelRoutingHandoffRecord",
                "crate::catalog::dsl::meerkat_machine::ModelRoutingHandoffRecord",
                vec![
                    TypePathStructField::named("phase", "RoutingHandoffPhase"),
                    TypePathStructField::string("originating_run"),
                    TypePathStructField::string("target_model"),
                    TypePathStructField::optional_named("applied_model", "RoutingAppliedModel"),
                    TypePathStructField::optional_named("denial_reason", "RoutingDenialReason"),
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingSwitchTurnPhase",
                &[
                    "Requested",
                    "PendingForBoundary",
                    "ActiveFiniteOverride",
                    "ApplyingPersistentReconfigure",
                    "Terminal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RoutingSwitchTurnTerminal",
                &[
                    "Denied",
                    "ConsumedAndRestored",
                    "PersistentReconfigureApplied",
                ],
            ),
            NamedTypeBinding::string("RunId"),
            NamedTypeBinding::string_enum(
                "RunFailureSourceKind",
                &[
                    "Unknown",
                    "Llm",
                    "StoreError",
                    "ToolError",
                    "McpError",
                    "SessionNotFound",
                    "TokenBudgetExceeded",
                    "TimeBudgetExceeded",
                    "ToolCallBudgetExceeded",
                    "MaxTokensReached",
                    "ContentFiltered",
                    "MaxTurnsReached",
                    "Cancelled",
                    "InvalidStateTransition",
                    "OperationNotFound",
                    "DepthLimitExceeded",
                    "ConcurrencyLimitExceeded",
                    "ConfigError",
                    "InvalidToolAccess",
                    "SkillResolutionFailed",
                    "InternalError",
                    "BuildError",
                    "AuthReauthRequired",
                    "CallbackPending",
                    "StructuredOutputValidationFailed",
                    "InvalidOutputSchema",
                    "HookDenied",
                    "HookTimeout",
                    "HookExecutionFailed",
                    "HookConfigInvalid",
                    "TerminalFailure",
                    "NoPendingBoundary",
                    "LlmRetryExhausted",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeApplyFailureCause",
                &[
                    "Unknown",
                    "PrimitiveRejected",
                    "RuntimeContextApply",
                    "RuntimeTurn",
                    "HookDenied",
                    "HookRuntimeFailure",
                    "ExecutorStopped",
                    "ExecutorControlFailed",
                    "ExecutorInternal",
                    "RequestRefused",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeNoticeKind",
                &["Drain", "Reset", "Stop", "Exit", "Recover"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeEventKind",
                &[
                    "InputLifecycle",
                    "RunLifecycle",
                    "RuntimeStateChange",
                    "Topology",
                    "Projection",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeEffectKind",
                &["CancelAfterBoundary", "StopRuntimeExecutor"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionObservedOutcome",
                &[
                    "Completed",
                    "CompletedWithoutResult",
                    "CallbackPending",
                    "Cancelled",
                    "Abandoned",
                    "RuntimeApplyFailed",
                    "FinalizationFailed",
                    "RuntimeTerminated",
                    "OutcomeUnknown",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionTerminalObservation",
                &[
                    "RunResult",
                    "NoResult",
                    "CallbackPending",
                    "MachineTerminal",
                    "RuntimeTerminated",
                    "OutcomeUnknown",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionFinalizationObservation",
                &["Succeeded", "Failed"],
            ),
            NamedTypeBinding::string_enum(
                "TerminalCompletionCorrelation",
                &["Run", "CheckpointInput", "AbandonedInput"],
            ),
            NamedTypeBinding::string_enum(
                "UserInterruptObservationKind",
                &[
                    "Accepted",
                    "IdleNoop",
                    "AttachedNoop",
                    "StagedNoop",
                    "Destroyed",
                    "NotInterruptible",
                ],
            ),
            NamedTypeBinding::string_enum(
                "UserInterruptPublicResultKind",
                &[
                    "Interrupted",
                    "StagedNoop",
                    "NotFound",
                    "SessionBusy",
                    "Conflict",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionResultClass",
                &[
                    "Completed",
                    "CompletedWithoutResult",
                    "CallbackPending",
                    "Cancelled",
                    "AbandonedWithError",
                    "CompletedWithFinalizationFailure",
                    "RuntimeTerminated",
                    "OutcomeUnknown",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionLiveSessionObservation",
                &["NotObserved", "Present", "Absent"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionCleanupAction",
                &["RetainRuntime", "CleanupRuntime", "CleanupArchivedSession"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionPreAdmissionAction",
                &["RetainPreAdmission", "ReleasePreAdmission"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionWaitFailureObservation",
                &[
                    "ChannelClosed",
                    "AuthorityUnavailable",
                    "RequeuedAcrossStop",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionWaitFailurePublicErrorClass",
                &["InternalError", "SessionNotRunning"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionWaitFailurePublicReason",
                &[
                    "CompletionChannelClosed",
                    "CompletionAuthorityUnavailable",
                    "RequeuedAcrossStop",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeOpsLifecycleDurabilityAction",
                &["RetainSnapshot", "DeleteSnapshot"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeLifecycleObservedState",
                &[
                    "Initializing",
                    "Idle",
                    "Attached",
                    "Running",
                    "Retired",
                    "Stopped",
                    "Destroyed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeAuthorityObservationKind",
                &[
                    "Missing",
                    "Decoded",
                    "Unsupported",
                    "Malformed",
                    "Unavailable",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeAuthorityReconcileDecision",
                &[
                    "RepairBlocked",
                    "Converged",
                    "NormalizeOrReplace",
                    "Quarantine",
                    "Backoff",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeLifecycleTerminality",
                &["NonTerminal", "Terminal"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeInputAdmission",
                &["RejectsInput", "AcceptsInput"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeQueueAdmission",
                &["BlocksQueue", "ProcessesQueue"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimePrepareAdmission",
                &["NotReady", "Ready", "Destroyed"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeIngressAdmission",
                &["Open", "NotReady", "Destroyed"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeLoopRunBinding",
                &["Blocked", "AllocateNew", "UsePrebound"],
            ),
            NamedTypeBinding::string_enum(
                "RecoveredInputKind",
                &[
                    "Prompt",
                    "PeerMessage",
                    "PeerRequest",
                    "PeerResponseProgress",
                    "PeerResponseTerminal",
                    "FlowStep",
                    "ExternalEvent",
                    "Continuation",
                    "Operation",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RecoveredInputRecoveryDisposition",
                &["Retain", "Discard"],
            ),
            NamedTypeBinding::string_enum(
                "UnregisterQueuedInputsDisposition",
                &["Stop", "Requeue", "Keep"],
            ),
            NamedTypeBinding::string_enum("RunSuspensionCause", &["RequeueStop", "FenceGap"]),
            NamedTypeBinding::string_enum("StopInputDisposition", &["Abandon", "Retain", "Keep"]),
            NamedTypeBinding::string_enum(
                "RecoveredTerminalCompletionDisposition",
                &["Recover", "DiscardUnrecoverable", "Blocked"],
            ),
            NamedTypeBinding::string_enum(
                "RecoveredTerminalCompletionUnrecoverableReasonKind",
                &[
                    "UncorrelatableRun",
                    "OwnerCandidatePayloadLost",
                    "DirectedPublicationUnresolved",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RecoveredRunApplyBoundary",
                &["RunStart", "RunCheckpoint", "Immediate"],
            ),
            NamedTypeBinding::string_enum(
                "RecoveredRuntimeExecutionKind",
                &["ContentTurn", "ResumePending"],
            ),
            NamedTypeBinding::string_enum(
                "RecoveredPeerResponseTerminalApplyIntent",
                &["AppendContentAndRun"],
            ),
            NamedTypeBinding::string("SessionId"),
            NamedTypeBinding::string("SessionLlmCapabilitySurface"),
            NamedTypeBinding::string_enum(
                "SessionLlmCapabilitySurfaceStatus",
                &["Unresolved", "Resolved"],
            ),
            NamedTypeBinding::string("SessionLlmIdentity"),
            NamedTypeBinding::string("SessionToolVisibilityDelta"),
            NamedTypeBinding::string("SessionToolVisibilityState"),
            NamedTypeBinding::string_enum("SupervisorBindingKind", &["Unbound", "Bound"]),
            NamedTypeBinding::string("SurfaceDeltaOperation"),
            NamedTypeBinding::string("SurfaceDeltaPhase"),
            NamedTypeBinding::string_enum("SurfacePhase", &["Operating", "Shutdown"]),
            NamedTypeBinding::string("SurfaceId"),
            NamedTypeBinding::string_enum("SurfacePendingOp", &["None", "Add", "Reload"]),
            NamedTypeBinding::string_enum(
                "SurfaceRequestPhase",
                &["Pending", "Published", "Cancelled", "Completed"],
            ),
            NamedTypeBinding::string_enum(
                "SurfaceRequestTerminalPolicy",
                &["RespondWithoutPublish", "PublishOnSuccess"],
            ),
            NamedTypeBinding::string_enum("SurfaceStagedOp", &["None", "Add", "Remove", "Reload"]),
            NamedTypeBinding::type_path_enum_with_structural_variants(
                "ToolFilter",
                "crate::catalog::dsl::meerkat_machine::ToolFilter",
                &["All"],
                vec![
                    TypePathEnumStructuralVariant::named_set("Allow", "names", "ToolName"),
                    TypePathEnumStructuralVariant::named_set("Deny", "names", "ToolName"),
                ],
            ),
            // K8a fold: the tool-visibility name domain is the canonical
            // `meerkat_core::types::ToolName` newtype, threaded through the
            // machine as a named value domain (overlay sets, deferred name
            // sets, witness/catalog map keys, and ToolFilter payloads).
            NamedTypeBinding::type_path("ToolName", "meerkat_core::types::ToolName"),
            NamedTypeBinding::type_path_struct(
                "ToolProvenance",
                "crate::catalog::dsl::meerkat_machine::ToolProvenance",
                vec![
                    TypePathStructField::named("kind", "ToolSourceKind"),
                    TypePathStructField::string("source_id"),
                ],
            ),
            NamedTypeBinding::string_enum(
                "ToolSourceKind",
                &[
                    "Builtin",
                    "Shell",
                    "Comms",
                    "Memory",
                    "Schedule",
                    "WorkGraph",
                    "Mob",
                    "Callback",
                    "Mcp",
                    "RustBundle",
                ],
            ),
            NamedTypeBinding::string_enum("TurnCancellationReason", &["Observed"]),
            NamedTypeBinding::string_enum(
                "NoActionReason",
                &[
                    "NothingToDo",
                    "AlreadyDone",
                    "NotAddressedToMe",
                    "WaitingOnAnother",
                    "Superseded",
                ],
            ),
            NamedTypeBinding::type_path_field_presence_set(
                "ToolVisibilityWitness",
                "crate::catalog::dsl::meerkat_machine::ToolVisibilityWitness",
                &["last_seen_provenance"],
            ),
            NamedTypeBinding::string_enum(
                "TurnPhase",
                &[
                    "Ready",
                    "ApplyingPrimitive",
                    "CallingLlm",
                    "WaitingForOps",
                    "DrainingBoundary",
                    "Extracting",
                    "ErrorRecovery",
                    "Cancelling",
                    "Completed",
                    "Failed",
                    "Cancelled",
                ],
            ),
            NamedTypeBinding::string_enum(
                "TurnPrimitiveKind",
                &["None", "ConversationTurn", "ImmediateAppend"],
            ),
            NamedTypeBinding::string_enum(
                "TurnTerminalOutcome",
                &[
                    "None",
                    "Completed",
                    "Failed",
                    "Cancelled",
                    "BudgetExhausted",
                    "TimeBudgetExceeded",
                    "StructuredOutputValidationFailed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "TurnTerminalCauseKind",
                &[
                    "Unknown",
                    "HookDenied",
                    "HookFailure",
                    "LlmFailure",
                    "ToolFailure",
                    "StructuredOutputValidationFailed",
                    "BudgetExhausted",
                    "TimeBudgetExceeded",
                    "RetryExhausted",
                    "TurnLimitReached",
                    "RuntimeApplyFailure",
                    "FatalFailure",
                ],
            ),
            NamedTypeBinding::string_enum(
                "TerminalCauseClass",
                &[
                    "Missing",
                    "Unknown",
                    "BudgetExhausted",
                    "TimeBudgetExceeded",
                    "RetryExhausted",
                    "StructuredOutputValidationFailed",
                    "OtherFailure",
                ],
            ),
            NamedTypeBinding::string_enum(
                "SurfaceResultClass",
                &["Success", "HardFailure", "Cancelled", "MissingTerminal"],
            ),
            NamedTypeBinding::string_enum(
                "LlmFailureRecoveryKind",
                &["Fatal", "Recover", "Exhausted"],
            ),
            NamedTypeBinding::u64("TurnNumber"),
            NamedTypeBinding::string("WaitRequestId"),
            NamedTypeBinding::string("WorkId"),
            NamedTypeBinding::string_enum("WorkOrigin", &["External", "Internal", "Ingest"]),
            // Wave-c C-6r: typed PeerEndpoint twin.
            NamedTypeBinding::type_path_struct(
                "PeerEndpoint",
                "crate::catalog::dsl::meerkat_machine::PeerEndpoint",
                vec![
                    TypePathStructField::named("name", "PeerName"),
                    TypePathStructField::named("peer_id", "PeerId"),
                    TypePathStructField::named("address", "PeerAddress"),
                    TypePathStructField::named("signing_key", "PeerSigningKey"),
                ],
            ),
            NamedTypeBinding::type_path(
                "PeerName",
                "crate::catalog::dsl::meerkat_machine::PeerName",
            ),
            NamedTypeBinding::type_path("PeerId", "crate::catalog::dsl::meerkat_machine::PeerId"),
            NamedTypeBinding::type_path(
                "PeerAddress",
                "crate::catalog::dsl::meerkat_machine::PeerAddress",
            ),
            NamedTypeBinding::type_path(
                "PeerSigningKey",
                "crate::catalog::dsl::meerkat_machine::PeerSigningKey",
            ),
        ],
        input_variant_ids(MEERKAT_MACHINE_RUNTIME_INTERNAL_INPUTS),
    )
    .with_ci_step_limit(1)
    // The current serial can exceed the default unsigned sample. Both
    // settlement guards require this exact ticket, even after a reset.
    .with_input_field_domain(
        input_variant_id("SettleStarterJobEndedTurnReservation"),
        crate::identity::FieldId::from_trusted_catalog_literal("reservation"),
        crate::InputFieldDomainKind::StateField(
            crate::identity::FieldId::from_trusted_catalog_literal(
                "starter_turn_reservation_serial",
            ),
        ),
    );
    metadata.command_plans = meerkat_queue_to_run_command_plans();
    metadata
}

runtime_internal_inputs!(
    MeerkatMachineRuntimeInternalInput,
    MEERKAT_MACHINE_RUNTIME_INTERNAL_INPUTS,
    meerkat_machine::MeerkatMachineInputVariant,
    [
        AbandonInput,
        AbandonLiveOpenAdmission,
        AbortCancelAfterBoundaryDispatch,
        CancelAfterBoundaryForRun,
        HoldRunStarts,
        ReleaseRunStarts,
        AbortOp,
        AcknowledgeTerminal,
        AddDirectPeerEndpoint,
        AdvanceSessionContext,
        ApplyMobPeerOverlay,
        AttachMobIngress,
        AttachSessionIngress,
        AuthorizeSupervisor,
        // Archive handoff terminalization is runtime-internal by construction:
        // only the archive-lease choke invokes it after the durable Retired
        // commit, then mirrors the exact generated verdict into the Session
        // log. A caller-facing command would be a forgeable archive capability.
        ArchiveUnresolvedModelRoutingHandoff,
        PrepareTerminalSupervisorCleanupBindings,
        RecoverSupervisorBinding,
        RecoverSupervisorRevocationPending,
        RecoverSupervisorRotationOperation,
        RecoverSupervisorRotationTerminalReceipt,
        RecoverRevokedSupervisorReceipt,
        RefreshSupervisorBindingRoute,
        SubmitSupervisorRotation,
        ResumeSupervisorRotation,
        SupervisorRotationPreviousRevoked,
        SupervisorRotationNextPublished,
        ObserveSupervisorRotation,
        ResolveSupervisorCleanupCommandAdmission,
        AuthorizeDurableTailRecovery,
        // Recovered-terminal-completion disposition. Dispatched by the runtime
        // itself from meerkat_machine/driver.rs during durable-tail recovery -
        // there is no caller-facing command for either, which is exactly what
        // this list is for. Declared here rather than given command variants
        // because a caller cannot ask for them: they exist only while the
        // runtime is reconciling a recovered batch against durable truth.
        ClassifyRecoveredTerminalCompletionBatch,
        ClassifyTerminalCompletionCorrelation,
        RecoverInputCompletionBoundary,
        ResolveCheckpointCompletionResult,
        ResolveAbandonedCompletionResult,
        DeclareRecoveredTerminalCompletionUnrecoverable,
        BeginUnregisterSession,
        BeginUnregisterUnservedAttachment,
        BindInputAuthority,
        BindInputContextTarget,
        BindInputRequesterBatchKey,
        BindScopedContext,
        BindSupervisor,
        BoundaryComplete,
        BoundaryContinue,
        BudgetExhausted,
        CallbackPending,
        CancelNow,
        CancelOp,
        CancelRun,
        CancelWaitAll,
        CancellationObserved,
        ChangeLane,
        ClearLocalEndpoint,
        CoalesceInput,
        CommitStickyModelFallback,
        Commit,
        CommitTerminalBoundarySequence,
        CommitDeferredNames,
        CommitVisibilityFilter,
        CommsDrainExitedForUnregister,
        CompleteOp,
        CompleteUntilChangedSwitchTurnReconfigure,
        CompletionWaitersResolvedForUnregister,
        ConsumeInput,
        ConsumeOnAccept,
        DetachIngress,
        EnterExtraction,
        ExtractionFailed,
        ExtractionStart,
        ExtractionValidationFailed,
        ExtractionValidationPassed,
        Fail,
        FailOp,
        FatalFailure,
        ForceCancelNoRun,
        IncrementAttemptCount,
        InterruptCurrentRun,
        InterruptCurrentRunForRun,
        InteractionStreamAbandoned,
        InteractionStreamAttached,
        InteractionStreamClosedEarly,
        InteractionStreamCompleted,
        InteractionStreamExpired,
        InteractionStreamReserved,
        JoinLiveBoundaryDurableAppend,
        LiveBoundaryUnavailable,
        LlmReturnedTerminal,
        LlmReturnedToolCalls,
        MarkApplied,
        MarkAppliedPendingConsumption,
        McpServerConnectPending,
        McpServerConnected,
        McpServerDisconnected,
        McpServerFailed,
        McpServerReload,
        ModelRoutingStatus,
        OpsBarrierSatisfied,
        PeerReadyOp,
        PeerRequestReceived,
        PeerRequestSendFailed,
        PeerRequestSent,
        PeerRequestTimedOut,
        PeerResponseProgressArrived,
        PeerResponseReplied,
        PeerResponseTerminalArrived,
        Prepare,
        PrimitiveApplied,
        ProgressReportedOp,
        QueueAccepted,
        RecordBoundarySeq,
        RecordLiveChannelStatus,
        RecordLiveChannelRequestRejected,
        RecordLiveCloseClosed,
        DeferLiveCloseSettlement,
        ResolveLiveCloseSettlement,
        BeginLiveCloseReplay,
        EndLiveCloseReplay,
        RecordLiveCommandAccepted,
        RecordLiveCommandRejected,
        RecordLiveRefreshQueued,
        RecordMobEventStreamOpened,
        RecordMobEventStreamTerminated,
        RecordSessionEventStreamOpened,
        RecordSessionEventStreamTerminated,
        RecoverAdmittedInput,
        PrioritizeInput,
        DeferInputBehindBacklog,
        PublishLocalEndpoint,
        RecoverableFailure,
        RecoverInputLifecycle,
        ClassifyRuntimeAuthorityReconciliation,
        RecoverRuntimeCompletionResultCorrelation,
        RegisterOp,
        RegisterPendingOps,
        RemoveDirectPeerEndpoint,
        RequestCancelAfterBoundary,
        RequestFiniteSwitchTurn,
        RequestUntilChangedSwitchTurn,
        RequestWaitAll,
        RequireScopedContext,
        ResolveLiveOpenAdmission,
        ResolveMobEventStreamClose,
        ResolveSessionEventStreamClose,
        ResolveStagedRollback,
        ResolveUnstageableQueuedInput,
        RetireCompletedOp,
        RetireRequestedOp,
        RetireScopedContext,
        RetryRequested,
        RevokeSupervisor,
        RollbackRun,
        RollbackUnreturnedOp,
        RollbackStaged,
        ReplayAppliedRunContributor,
        RunCancelled,
        RunCompleted,
        RunFailed,
        RuntimeExecutorExited,
        CloseStandaloneTurn,
        ServiceTurnCommitted,
        RuntimeLoopStoppedForUnregister,
        SatisfyWaitAll,
        SetModelRoutingBaseline,
        SpawnDrain,
        StageDeferredNames,
        StageForRun,
        StageVisibilityFilter,
        StartConversationRun,
        StartImmediateAppend,
        StartOp,
        SteerAccepted,
        StopCurrentRunForRun,
        StopDrain,
        SupersedeInput,
        SurfaceApplyBoundary,
        SurfaceCallFinished,
        SurfaceCallStarted,
        SurfaceFinalizeRemovalClean,
        SurfaceFinalizeRemovalForced,
        SurfaceMarkPendingFailed,
        SurfaceMarkPendingSucceeded,
        SurfaceSnapshotAligned,
        SurfaceShutdown,
        SurfaceRelease,
        SurfaceRegister,
        SurfaceStageAdd,
        SurfaceStageReload,
        SurfaceStageRemove,
        ReplaceVisibilityState,
        SupervisorTrustEdgePublishFailed,
        SupervisorTrustEdgePublished,
        SupervisorTrustEdgeRevokeFailed,
        SupervisorTrustEdgeRevoked,
        TerminateOp,
        TimeBudgetExceeded,
        ToolCallsResolved,
        TurnLimitReached,
        AdmitSurfaceRequest,
        AbandonDeferredSessionPromotion,
        AdvanceAgentCompletionCursor,
        AdvanceRuntimeInjectedCompletionCursor,
        AdvanceRuntimeObservedCompletionCursor,
        AuthorizeDeferredSessionMachineArchivedResume,
        AuthorizeInteractionTerminalOutboxAdoption,
        AuthorizeStoredInputStateSeed,
        AuthorizeSupervisorMobPeerOverlay,
        ArchiveTerminalInput,
        BeginDeferredSessionArchive,
        BeginDeferredSessionPromotion,
        CancelSurfaceRequest,
        ClassifyAssistantOutput,
        ClassifyCallTimeout,
        ClassifyInputTerminality,
        ClassifyOperationTerminality,
        ClassifyOperationPublicResult,
        ClassifyOperationTransitionIdempotence,
        ClassifyLlmFailureRecovery,
        ClassifyOperationCompletionFeed,
        ClassifyOperationCompletionWake,
        ClassifyOperationStarterContinuation,
        DeclareOperationStarterJob,
        SettleOperationStarterJob,
        ResetStarterContinuationChain,
        ClassifyOperationStarterOutstanding,
        ClassifyOperationStarterResume,
        ReserveStarterJobEndedTurn,
        SettleStarterJobEndedTurnReservation,
        ReleaseOperationStarterDelivery,
        ResolveStarterJobEndAdmissionPlan,
        KeepEmptyResumeForStarterJob,
        ClassifyAgentCompletionToldThrough,
        CarryAgentCompletionCursor,
        CommitAgentCarriedCompletions,
        ClassifyAgentCompletionCarryOutstanding,
        KeepEmptyResumeForCarriedJobEnd,
        ClassifyCompletionNoticeOwed,
        ResolveRuntimeOpsLifecycleDurabilityForUntoldEnd,
        ClassifyOperationDurability,
        ClassifyRecoveredInputDurability,
        ClassifyStopInputDisposition,
        ClassifyRecoveredOperationRecord,
        ClassifyRuntimeLifecycleDurability,
        ClassifyRuntimeLifecycleState,
        ClassifyRuntimeLoopQueueAdmission,
        ClassifySurfaceRequestTerminal,
        ClassifyTurnTerminality,
        ClassifyTurnTerminalCauseClass,
        ClearSessionLlmState,
        ClearTurnToolOverlay,
        CollectCompletedOp,
        DropDeferredSession,
        EvictCompletedOp,
        FinishDeferredSessionArchive,
        FinishDeferredSessionPromotion,
        FinishSurfaceRequestUnpublished,
        GrantMobOperatorManageMob,
        HydrateSessionLlmState,
        NormalizeRecoveredInputLifecycle,
        PeerResponseRejected,
        PublishOrCancelSurfaceRequest,
        PublishSurfaceRequest,
        RecordLiveWebrtcAnswerAccepted,
        RecordLiveWebrtcTokenIssued,
        RecordLiveWebsocketTokenIssued,
        RecoverCompletionConsumerCursors,
        RecoverCompletionFeedEntry,
        RecoverOpRecord,
        RecoverOpsCompletionCursor,
        RegisterAcceptedIdempotency,
        ReplaceDeferredToolAuthorityCatalog,
        ReplaceFilterToolAuthorityCatalog,
        RequestSupervisorTrustPublish,
        ResolveAdmissionIdempotency,
        ResolveAdmissionPlan,
        ResolveAdmissionValidation,
        ResolveInputPublicLifecycle,
        ResolveInputPublicTerminalOutcome,
        ResolveLiveBoundaryContextReceipt,
        ResolveLiveBoundaryOwnerContextReceipt,
        ResolveLiveBoundaryDurableAppendJoin,
        ResolveLiveWebrtcAnswerAdmission,
        ResolveLiveWebsocketTokenAdmission,
        ResolveMobOperatorCreateAuthority,
        ResolveOpLifecycleTransitionRejection,
        ResolvePeerIngressDequeue,
        ResolvePeerIngressReceive,
        ResolveRuntimeCompletionCleanup,
        ResolveRuntimeCompletionResult,
        ResolveRuntimeCompletionWaitFailure,
        ResolveRuntimeOpsLifecycleDurability,
        ResolveSupervisorAuthorizeAdmission,
        ResolveSupervisorBindAdmission,
        ResolveSupervisorBindMaterialAdmission,
        ResolveSupervisorBridgeCommandAdmission,
        ResolveTranscriptEditAdmission,
        ResolveTurnSurfaceResult,
        ResolveUserInterruptPublicResult,
        ResolveVisibleRuntimePhase,
        ResolveWaitAllAdmission,
        RestoreDeferredSessionArchive,
        RestoreMobOperatorAuthority,
        SetMobOperatorCreateAuthority,
        SetMobOperatorProfileMutation,
        SetMobOperatorSpawnProfilesInMob,
        SetTurnToolOverlay,
        StageDeferredSession,
        SurfaceSetRemovalTimeout,
        UpdateDeferredSessionKeepAlive,
        UpdateDeferredSessionLlmIdentity,
        BindLiveExecutionChannel,
        StageExperimentalLiveExecution,
        AdvanceLiveExperimentalStagedSeed,
        ResolveLiveExecutionModeAdmission,
        RegisterLivePlaybackOwner,
        AuthorizeLiveActiveChannelControl,
        ConsumeLiveActiveChannelControl,
        RevokeLivePlaybackOwner,
        RevokeLiveChannelCloseCustody,
        ObserveLiveProviderTurnStarted,
        ObserveLiveAssistantTurnStarted,
        AdvanceLiveAssistantPlaybackSegment,
        AdmitLiveInteraction,
        AdmitLiveDelegation,
        AdmitLiveInteractionDelegation,
        ReconcileLiveDelegationTranscript,
        AuthorizeLiveDelegationWorkerStart,
        ResolveLiveDelegationWorkerStart,
        AuthorizeLiveDelegationTranscriptTerminalCancellation,
        SupersedeLiveInteraction,
        RequeueLiveDelegation,
        CancelQueuedLiveDelegation,
        AuthorizeLiveDelegationNarration,
        AuthorizeLiveDelegationSteer,
        ReconcileLiveDelegationSteer,
        ResolveLiveDelegationSteerDelivery,
        RequestLiveMediaHealth,
        ObserveLiveChannelMediaHealth,
        ResolveLiveDelegationCancellation,
        RecordLiveDelegationWorkerTerminal,
        ReconcileRevokedLiveDelegationWorkerAfterRestart,
        AuthorizeLiveDelegationWorkerRetirement,
        ResolveLiveDelegationWorkerRetirement,
        AbandonLiveInteraction,
        CompleteLiveInteraction,
        AuthorizeLiveConsequentialEffect,
        AuthorizeLiveDelegationResultRelease,
        AuthorizeLiveDelegationResultDelivery,
        ResolveLiveDelegationResultDelivery,
        BindLiveDelegationResultRecoveryChannel,
        AdmitLiveBridgeOperation,
        ConfirmLiveBridgeFinalInput,
        AuthorizeLiveBridgeExecutionStart,
        AuthorizeLiveBridgeEffect,
        ConsumeLiveBridgeEffectAuthority,
        RecordLiveBridgeEffectOutcome,
        RecordLiveBridgeOutcomeReceipt,
        RetireSettledLiveBridgeOperation,
        CancelLiveBridgeOperation,
        RecordLiveBridgeExecutionTerminal,
        ReconcileRevokedLiveBridgeExecutionTerminal,
        FenceRestoredLiveBridgeOperationForRestart,
        AuthorizeLiveBridgeSubmission,
        ClaimLiveBridgeSubmissionAttempt,
        RecordLiveBridgeSubmissionLocalWrite,
        ResolveLiveBridgeSubmission,
        RecoverLiveBridgeSubmission,
        BeginLiveContextPreparation,
        RecordLiveContextObservation,
        RecordLiveContextBootstrapAckCut,
        GenerateLiveContextPreparation,
        AuthorizeLiveContextBootstrapAppend,
        ResolveLiveContextBootstrapAppend,
        FailLiveContextPreparation,
        ObserveLiveContextDeliveryReadiness,
        AuthorizeLiveContextAppend,
        AuthorizeLiveContextCausalTailBatch,
        EnqueueLiveContextRow,
        AdvanceLiveContextCanonicalCoverage,
        ResolveLiveContextAppend,
        BindLiveContextRecoveryChannel,
        CancelLiveRecoveryObligation,
        RecordLiveWebrtcAnswerAcceptedAndBindExecution,
        // Same-run resume after a restart: the runtime marks, resumes,
        // releases or settles the run a stored cursor names. No caller can
        // ask for any of them.
        MarkRunResumable,
        ResumeRun,
        ReleaseResumableRun,
        SettleResumableRun,
        SuspendRunForStop,
        // The operator's held-tail repair, driven by recovery's
        // resolve-held-tail primitive on its own fresh authority.
        AuthorizeOperatorDurableTailRepair,
        // The runtime loop's empty-resume verdict (a composition-owned
        // registration keeps serving), and the composition's boot re-claim
        // of a recovered registration it placed.
        ResolveEmptyResumeRetirement,
        ClaimCompositionResidency,
        // A kept governed input held while its host cannot say yet whether it
        // supplies its controller client again, and released once it does:
        // registration recovery and the runtime loop's re-ask apply them. No
        // caller can ask for either.
        HoldInputController,
        ReleaseInputController,
        // The scoped tool grant gate: the visibility owner installs each
        // build's gate and applies the open set the grant service
        // adjudicated at each model-request boundary. No caller can ask for
        // either.
        ReplaceToolGrantGate,
        ApplyToolGrantOpenSet,
        // A failed until-changed switch-turn reconfigure withdraws the
        // request it staged: the switch-turn chain applies it beside
        // CompleteUntilChangedSwitchTurnReconfigure. No caller can ask for it.
        AbortUntilChangedSwitchTurnReconfigure,
        // A host's settle of the run its session retained, applied directly
        // by `MeerkatMachine::settle_retained_run`, which answers the
        // machine's verdict.
        SettleRetainedRun,
        // The run marked resumable whose resumed-run admission could not
        // decide, held until a later answer releases it: the runtime loop
        // applies them. No caller can ask for either.
        HoldResumedRunForAdmission,
        ReleaseResumedRunAdmission,
        // The scoped tool grant gate's server gate: a model-request boundary
        // extends the gate with a gated server's names, and a grant-time
        // live attach stages a gated server through the surface owner. No
        // caller can ask for either.
        ExtendToolGrantGate,
        SurfaceStageGatedAdd,
        // A channel's close sweep closes its delegation intake under the
        // channel's exact binding, so nothing is admitted on it past the
        // close. No caller can ask for it.
        CloseLiveDelegationIntake,
        // A host's compaction request, applied directly by
        // `MeerkatMachine::request_compaction`, which answers the machine's
        // verdict, and its consumption by the agent's compaction check
        // through the session's turn-state handle.
        RequestCompaction,
        ConsumeCompactionRequest,
        // The exact queued-input abandon, applied by the session's driver
        // (`abandon_queued_input`, and `MeerkatMachine::recall_queued_input`
        // through it), which reads the machine's answer.
        AbandonQueuedInput,
        // The outcome of an accepted peer input that ended unfinished.
        // The session's peer interaction handle applies the sender's record
        // of a plain message, the answer's arrival, the receiver's record
        // of a message's sender, the claim of an owed answer and a
        // message's settlement; the session's driver reports the end where
        // it abandons the input. No caller can ask for any.
        PeerMessageSent,
        PeerMessageEndAnswerArrived,
        PeerMessageReceived,
        PeerInputEnded,
        PeerEndAnswerClaimed,
        PeerMessageInputSettled,
        PeerMarkedInputSessionEnded,
        // A failed live-context bootstrap forgoes its reserved history
        // prefix: the channel's context drain applies it before the rows
        // queued during the call. No caller can ask for it.
        ForgoLiveContextBootstrap,
        // An agent's declaration that it takes no action, applied by the
        // session's turn-state handle: the record for the running turn, and
        // a resumed run that had declared going to its boundary without a
        // model request. No caller can ask for either.
        DeclareNoAction,
        ResumeDeclaredNoAction,
        // The urgent operator notice and the acknowledgement of an input,
        // applied by the session's driver: the notice's admission beside
        // the queue admission, the acknowledgement
        // (`MeerkatMachine::acknowledge_input`), and the two recovery
        // inputs when a stored row carries the facts.
        AdmitUrgentOperatorNotice,
        AcknowledgeInput,
        RecoverOperatorNotice,
        RecoverInputAcknowledgement,
        // A sender's record of its own peer sends and of what their
        // addressees reported, applied by the session's comms runtime
        // through the peer-interaction handle. No caller can ask for either.
        PeerSendRecorded,
        PeerSendStateObserved,
        // A registration's input recovery records an input of the stored
        // run cursor that it discarded while the cursor's run was marked
        // resumable. No caller can ask for it.
        RecordRecoveryDiscardedCursorInput,
        // The reload of a registration records, on the operations registry
        // of the registration it replaces, an operation that the
        // registration in its place does not hold. No caller can ask for it.
        RecordOperationLeftAtOwnerReload,
        // The turn driver delivers commands and receives the hook plan.
        ObserveBoundaryCancellation,
        PlanBoundaryCompletion,
        ClassifyBuildReleaseIngress,
        RouteOperatorTailRepair,
        ClassifyOperatorTailRow,
        AuthorizeArchiveTailRecovery,
        AuthorizeStrandedTailRepair,
        CheckToolGrantRun,
    ]
);

pub fn meerkat_machine_runtime_internal_input_variants()
-> Vec<meerkat_machine::MeerkatMachineInputVariant> {
    MEERKAT_MACHINE_RUNTIME_INTERNAL_INPUTS
        .iter()
        .copied()
        .map(MeerkatMachineRuntimeInternalInput::input_variant)
        .collect()
}

pub fn dsl_mob_machine() -> MachineSchema {
    mob_machine_schema_metadata().attach_to(mob_machine::MobMachineState::schema())
}

pub fn dsl_mob_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_mob_machine(),
        MOB_MACHINE_PRODUCTION_RUST_CRATE,
        MOB_MACHINE_PRODUCTION_RUST_MODULE,
    )
}

fn mob_spawn_command_plans() -> Vec<CommandPlanSchema> {
    let spawn_closure_lifecycle = || {
        vec![
            "Authorized".to_owned(),
            "Attempted".to_owned(),
            "Realized".to_owned(),
            "Failed".to_owned(),
            "Cancelled".to_owned(),
            "Abandoned".to_owned(),
        ]
    };
    let full_spawn_transitions = || {
        vec![
            transition_id("StageSpawnRunning"),
            transition_id("CompleteSpawnRunning"),
            transition_id("CompleteSpawnStopped"),
            transition_id("CompleteSpawnLateArrivalRunning"),
            transition_id("CompleteSpawnLateArrivalStopped"),
            transition_id("CompleteSpawnLateArrivalCompleted"),
            transition_id("CompleteSpawnDestroyed"),
            transition_id("CancelPendingSpawnPresentRunning"),
            transition_id("CancelPendingSpawnPresentStopped"),
            transition_id("CancelPendingSpawnPresentCompleted"),
            transition_id("CancelPendingSpawnAbsentRunning"),
            transition_id("CancelPendingSpawnAbsentStopped"),
            transition_id("CancelPendingSpawnAbsentCompleted"),
            transition_id("CancelPendingSpawnDestroyed"),
        ]
    };
    vec![
        CommandPlanSchema {
            name: "AuthorizedMobSpawnStart".to_owned(),
            authority_type: "PendingSpawnOperationOwnerAuthorized".to_owned(),
            source_inputs: vec![input_variant_id("CancelPendingSpawn")],
            source_signals: vec![
                signal_variant_id("StageSpawn"),
                signal_variant_id("CompleteSpawn"),
            ],
            transitions: full_spawn_transitions(),
            effects: vec![
                effect_variant_id("PendingSpawnOperationOwnerAuthorized"),
                effect_variant_id("ExposePendingSpawn"),
                effect_variant_id("EmitMemberLifecycleNotice"),
            ],
            effect_closures: vec![
                EffectClosureSchema {
                    effect: effect_variant_id("PendingSpawnOperationOwnerAuthorized"),
                    authority_type: "PendingSpawnOperationOwnerAuthorized".to_owned(),
                    closure_policy: "LocalPendingSpawnOwner".to_owned(),
                    lifecycle: spawn_closure_lifecycle(),
                },
                EffectClosureSchema {
                    effect: effect_variant_id("EmitMemberLifecycleNotice"),
                    authority_type: "CompleteSpawn".to_owned(),
                    closure_policy: "LocalSpawnCompletion".to_owned(),
                    lifecycle: spawn_closure_lifecycle(),
                },
            ],
        },
        CommandPlanSchema {
            name: "CanStartSpawn".to_owned(),
            authority_type: "CanStartSpawn".to_owned(),
            source_inputs: vec![],
            source_signals: vec![signal_variant_id("StageSpawn")],
            transitions: vec![transition_id("StageSpawnRunning")],
            effects: vec![effect_variant_id("PendingSpawnOperationOwnerAuthorized")],
            effect_closures: vec![EffectClosureSchema {
                effect: effect_variant_id("PendingSpawnOperationOwnerAuthorized"),
                authority_type: "CanStartSpawn".to_owned(),
                closure_policy: "LocalPendingSpawnOwner".to_owned(),
                lifecycle: spawn_closure_lifecycle(),
            }],
        },
        CommandPlanSchema {
            name: "SpawnStarted".to_owned(),
            authority_type: "SpawnStarted".to_owned(),
            source_inputs: vec![],
            source_signals: vec![signal_variant_id("StageSpawn")],
            transitions: vec![transition_id("StageSpawnRunning")],
            effects: vec![effect_variant_id("ExposePendingSpawn")],
            effect_closures: vec![EffectClosureSchema {
                effect: effect_variant_id("ExposePendingSpawn"),
                authority_type: "SpawnStarted".to_owned(),
                closure_policy: "LocalSpawnStarted".to_owned(),
                lifecycle: spawn_closure_lifecycle(),
            }],
        },
        CommandPlanSchema {
            name: "SpawnEffect".to_owned(),
            authority_type: "SpawnEffect".to_owned(),
            source_inputs: vec![input_variant_id("CancelPendingSpawn")],
            source_signals: vec![signal_variant_id("CompleteSpawn")],
            transitions: full_spawn_transitions(),
            effects: vec![effect_variant_id("EmitMemberLifecycleNotice")],
            effect_closures: vec![EffectClosureSchema {
                effect: effect_variant_id("EmitMemberLifecycleNotice"),
                authority_type: "SpawnEffect".to_owned(),
                closure_policy: "LocalSpawnCompletion".to_owned(),
                lifecycle: spawn_closure_lifecycle(),
            }],
        },
        CommandPlanSchema {
            name: "FailSpawn".to_owned(),
            authority_type: "FailSpawn".to_owned(),
            source_inputs: vec![input_variant_id("CancelPendingSpawn")],
            source_signals: vec![],
            transitions: vec![
                transition_id("CancelPendingSpawnPresentRunning"),
                transition_id("CancelPendingSpawnPresentStopped"),
                transition_id("CancelPendingSpawnPresentCompleted"),
                transition_id("CancelPendingSpawnAbsentRunning"),
                transition_id("CancelPendingSpawnAbsentStopped"),
                transition_id("CancelPendingSpawnAbsentCompleted"),
                transition_id("CancelPendingSpawnDestroyed"),
            ],
            effects: vec![effect_variant_id("EmitMemberLifecycleNotice")],
            effect_closures: vec![EffectClosureSchema {
                effect: effect_variant_id("EmitMemberLifecycleNotice"),
                authority_type: "FailSpawn".to_owned(),
                closure_policy: "LocalSpawnFailure".to_owned(),
                lifecycle: spawn_closure_lifecycle(),
            }],
        },
    ]
}

pub fn mob_machine_schema_metadata() -> MachineSchemaMetadata {
    let mut metadata = machine_schema_metadata(
        vec![
            // WAVE G2 machine folds (#14/#260/#261/#293/#314/#320): typed
            // verdict/fault/policy/capability/timeout classifiers owned by MobMachine.
            NamedTypeBinding::string_enum(
                "MemberAdmissionVerdictKind",
                &[
                    "Admitted",
                    "DuplicateRejected",
                    "IdentityMemberRejected",
                    "IdentityMemberOfAnotherOrigin",
                    "IdentityNameReserved",
                ],
            ),
            NamedTypeBinding::string_enum(
                "FlowStepAdmissionKind",
                &["Admit", "DeadlineElapsed", "Canceled"],
            ),
            NamedTypeBinding::string_enum(
                "StepOutputFaultKind",
                &["MalformedJson", "ObservedTurnFailure", "CertifiedNoEffect"],
            ),
            NamedTypeBinding::string_enum(
                "StepFaultDispositionKind",
                &["Retry", "Terminal", "DeadlineElapsed", "Canceled"],
            ),
            NamedTypeBinding::string_enum(
                "SupervisorEscalationFailureCause",
                &["NoEligibleSupervisor", "TimeoutExceeded"],
            ),
            NamedTypeBinding::string_enum("PolicyDecision", &["Allow", "Deny"]),
            NamedTypeBinding::string_enum(
                "ExternalMemberRebindCapability",
                &["Unavailable", "Available"],
            ),
            NamedTypeBinding::string_enum(
                "TurnTimeoutDisposition",
                &["Detached", "Canceled", "Retryable"],
            ),
            NamedTypeBinding::string_enum(
                "IdentityAuthorityCondition",
                &[
                    "Unavailable",
                    "Missing",
                    "Malformed",
                    "PresentCreateIfAbsent",
                    "PresentRequireExisting",
                    "Absent",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentityLeaseCondition",
                &[
                    "Unavailable",
                    "Missing",
                    "Malformed",
                    "HeldByCurrentIncarnation",
                    "HeldByOtherLiveIncarnation",
                    "HeldByExpiredIncarnation",
                    "HeldByEndedIncarnation",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentityResourceCondition",
                &[
                    "Unavailable",
                    "Missing",
                    "Matching",
                    "Divergent",
                    "Malformed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentitySessionCondition",
                &[
                    "Unavailable",
                    "Missing",
                    "Matching",
                    "RecoverableDivergence",
                    "AmbiguousDivergence",
                    "Malformed",
                    "IrrecoverablyCorrupt",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentityReceiptCondition",
                &[
                    "NotRequired",
                    "Unavailable",
                    "Missing",
                    "Matching",
                    "Conflicting",
                    "Malformed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentityExternalTrustCondition",
                &[
                    "NotRequired",
                    "Unavailable",
                    "Matching",
                    "Absent",
                    "Contradictory",
                    "Indeterminate",
                    "Malformed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentityExternalCeremonyCondition",
                &[
                    "NotRequired",
                    "FreshAvailable",
                    "TemporarilyUnavailable",
                    "AwaitFresh",
                    "SpentOrUnknown",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentityInitialDeliveryCondition",
                &[
                    "NotRequired",
                    "Unavailable",
                    "ProvenAbsent",
                    "AcceptedPendingExact",
                    "CommittedExact",
                    "ContentOnlyMatch",
                    "OperationCollision",
                    "Contradictory",
                    "Indeterminate",
                    "Malformed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentityReplacementCondition",
                &[
                    "NotRequired",
                    "AdmissionOpen",
                    "Draining",
                    "DrainBlocked",
                    "CancelActive",
                    "Ready",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentityReconcileDecision",
                &[
                    "Backoff",
                    "RepairBlocked",
                    "AcquireLease",
                    "AwaitLease",
                    "CloseMemberAdmission",
                    "AwaitMemberDrain",
                    "DrainBlocked",
                    "CancelActiveMember",
                    "SealRetirementProven",
                    "SealSessionCreationConsumed",
                    "EnsureSessionAuthority",
                    "EnsureRuntimeRegistration",
                    "AwaitExternalBindingCeremony",
                    "EnsureExternalBindingReceipt",
                    "EnsureExternalBinding",
                    "EnsureMemberMaterialization",
                    "EnsureInitialDeliveryReceipt",
                    "EnsureInitialDelivery",
                    "AwaitInitialDelivery",
                    "ReconcileWiring",
                    "RetireMemberMaterialization",
                    "RetireRuntimeRegistration",
                    "ReleaseSessionAuthority",
                    "Converged",
                    "Tombstoned",
                    "Quarantined",
                ],
            ),
            NamedTypeBinding::string_enum(
                "CancelAllWorkRejectReasonKind",
                &["MobNotRunning", "MemberNotFound", "StaleFenceToken"],
            ),
            NamedTypeBinding::string_enum("CollectionPolicyKind", &["All", "Any", "Quorum"]),
            NamedTypeBinding::string_enum("DependencyMode", &["All", "Any"]),
            NamedTypeBinding::string_enum(
                "EventSubscriptionRejectReasonKind",
                &["MemberNotFound", "NoSessionBinding"],
            ),
            NamedTypeBinding::u64("FenceToken"),
            NamedTypeBinding::string_enum(
                "FlowFrameReducerCommandKind",
                &[
                    "StartRootFrame",
                    "StartBodyFrame",
                    "AdmitNextReadyNode",
                    "CompleteNode",
                    "RecordNodeOutput",
                    "FailNode",
                    "SkipNode",
                    "CancelNode",
                    "SealFrame",
                ],
            ),
            NamedTypeBinding::u64("Generation"),
            NamedTypeBinding::string("AgentIdentity"),
            NamedTypeBinding::string("AgentRuntimeId"),
            NamedTypeBinding::string("AdaptiveRunId"),
            NamedTypeBinding::string("AdaptiveLayerId"),
            NamedTypeBinding::string_enum(
                "AdaptiveRunPhase",
                &[
                    "Active",
                    "CleanupRequired",
                    "EvidenceMissing",
                    "Finished",
                    "Failed",
                    "Canceled",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AdaptiveStopReason",
                &[
                    "FinishDecision",
                    "DepthLimit",
                    "PlanLimit",
                    "RepairLimit",
                    "FailureLimit",
                    "BudgetExhausted",
                    "DeadlineExceeded",
                    "HostCancel",
                ],
            ),
            NamedTypeBinding::string_enum("AdaptiveDecisionKind", &["RunLayer", "Finish"]),
            NamedTypeBinding::string_enum(
                "AdaptiveLayerPhase",
                &[
                    "Validating",
                    "Admitted",
                    "Provisioning",
                    "Running",
                    "Collecting",
                    "Completed",
                    "SetupFailed",
                    "RunFailed",
                    "ResultInvalid",
                    "Canceled",
                ],
            ),
            NamedTypeBinding::string_enum("AdaptiveLayerAdmissionKind", &["Denied", "Allowed"]),
            NamedTypeBinding::string_enum(
                "AdaptiveLayerSetupFaultKind",
                &[
                    "MobCreateFailed",
                    "SpawnFailed",
                    "WiringFailed",
                    "CanceledDuringSetup",
                    "Interrupted",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AdaptiveLayerDispositionKind",
                &["Destroyed", "Retained", "RetainedAsEvidence"],
            ),
            NamedTypeBinding::string("BranchId"),
            NamedTypeBinding::type_path_struct(
                "ExternalPeerEdge",
                "crate::catalog::dsl::mob_machine::ExternalPeerEdge",
                vec![
                    TypePathStructField::named("local", "AgentIdentity"),
                    TypePathStructField::named("endpoint", "ExternalPeerEndpoint"),
                ],
            ),
            NamedTypeBinding::type_path_struct(
                "ExternalPeerEndpoint",
                "crate::catalog::dsl::mob_machine::ExternalPeerEndpoint",
                vec![
                    TypePathStructField::named("name", "PeerName"),
                    TypePathStructField::named("peer_id", "PeerId"),
                    TypePathStructField::named("address", "PeerAddress"),
                    TypePathStructField::named("signing_key", "PeerSigningKey"),
                ],
            ),
            NamedTypeBinding::type_path_struct(
                "MemberPeerEndpoint",
                "crate::catalog::dsl::mob_machine::MemberPeerEndpoint",
                vec![
                    TypePathStructField::named("name", "PeerName"),
                    TypePathStructField::named("peer_id", "PeerId"),
                    TypePathStructField::named("address", "PeerAddress"),
                    TypePathStructField::named("signing_key", "PeerSigningKey"),
                    // Derived from the parsed address; the boot plan
                    // wakes a network (Tcp or Uds) member.
                    TypePathStructField::named("transport", "PeerTransportKind"),
                ],
            ),
            NamedTypeBinding::type_path_struct(
                "ExternalPeerKey",
                "crate::catalog::dsl::mob_machine::ExternalPeerKey",
                vec![
                    TypePathStructField::named("local", "AgentIdentity"),
                    TypePathStructField::named("name", "PeerName"),
                ],
            ),
            NamedTypeBinding::string_enum("FlowNodeFailurePolicy", &["Escalate", "Continue"]),
            NamedTypeBinding::string("FlowNodeId"),
            NamedTypeBinding::string_enum("FlowNodeKind", &["Step", "Loop"]),
            NamedTypeBinding::string_enum(
                "FlowRunReducerCommandKind",
                &[
                    "CreateRun",
                    "StartRun",
                    "DispatchStep",
                    "CompleteStep",
                    "RecordStepOutput",
                    "ConditionPassed",
                    "ConditionRejected",
                    "FailStep",
                    "SkipStep",
                    "ProjectFrameStepStatus",
                    "CancelStep",
                    "RegisterTargets",
                    "RecordTargetSuccess",
                    "RecordTargetTerminalFailure",
                    "RecordTargetCanceled",
                    "RecordTargetFailure",
                    "RegisterReadyFrame",
                    "PumpNodeScheduler",
                    "RegisterPendingBodyFrame",
                    "PumpFrameScheduler",
                    "NodeExecutionReleased",
                    "FrameTerminated",
                    "TerminalizeCompleted",
                    "TerminalizeFailed",
                    "TerminalizeCanceled",
                ],
            ),
            NamedTypeBinding::string_enum(
                "FlowRunStatus",
                &[
                    "Absent",
                    "Pending",
                    "Running",
                    "Completed",
                    "Failed",
                    "Canceled",
                ],
            ),
            NamedTypeBinding::string_enum("FlowRunPublicResultClassKind", &["Failure", "Success"]),
            NamedTypeBinding::string("FrameId"),
            NamedTypeBinding::string_enum("FrameScope", &["Root", "Body"]),
            NamedTypeBinding::string_enum(
                "FrameStatus",
                &["Running", "Completed", "Failed", "Canceled"],
            ),
            NamedTypeBinding::string_enum(
                "KickoffIntent",
                &[
                    "Pending",
                    "Starting",
                    "Started",
                    "CallbackPending",
                    "Failed",
                    "Cancelled",
                ],
            ),
            NamedTypeBinding::string_enum(
                "KickoffPhase",
                &[
                    "Pending",
                    "Starting",
                    "CallbackPending",
                    "Started",
                    "Failed",
                    "Cancelled",
                ],
            ),
            NamedTypeBinding::string_enum(
                "SpawnExecPhase",
                &[
                    "Opened",
                    "MaterializePending",
                    "MembershipCommitted",
                    "Activated",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LoopIterationReducerCommandKind",
                &[
                    "StartLoop",
                    "BodyFrameStarted",
                    "BodyFrameCompleted",
                    "BodyFrameFailed",
                    "BodyFrameCanceled",
                    "UntilConditionMet",
                    "UntilConditionFailed",
                    "CancelLoop",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LoopIterationStage",
                &[
                    "AwaitingBodyFrame",
                    "BodyFrameActive",
                    "AwaitingUntilEvaluation",
                ],
            ),
            NamedTypeBinding::string("LoopId"),
            NamedTypeBinding::string("LoopInstanceId"),
            NamedTypeBinding::string_enum(
                "LoopStatus",
                &["Running", "Completed", "Exhausted", "Failed", "Canceled"],
            ),
            NamedTypeBinding::string_enum(
                "MemberLifecycleKind",
                &[
                    "Spawned",
                    "Retiring",
                    "Retired",
                    "Reset",
                    "Respawned",
                    "Completed",
                    "Destroyed",
                ],
            ),
            NamedTypeBinding::string("MobId"),
            NamedTypeBinding::string_enum(
                "MobLifecycleJournalKind",
                &[
                    "Completed",
                    "Stopped",
                    "Resumed",
                    "Destroying",
                    "DestroyStorageFinalizing",
                    "MemberSpawned",
                    "MemberRetirementStartedReleasing",
                    "MemberRetirementStartedPreservingBinding",
                    "MemberRetirementStartedPeerOnly",
                    "RemoteMemberRuntimeRetired",
                    "RemoteMemberSupervisorRevoked",
                    "MemberRetired",
                    "RespawnTopologyAbandoned",
                    "Reset",
                    "MemberRetirementStarted",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MobFlowDelegationEdgeRuleVerdictKind",
                &["Allow", "Deny"],
            ),
            NamedTypeBinding::string_enum("MobFlowDelegationEdgeModeKind", &["Advisory", "Strict"]),
            NamedTypeBinding::string_enum(
                "MobFlowDelegationEdgeAdmissionKind",
                &["Admitted", "DeniedStrict", "DeniedAdvisory"],
            ),
            NamedTypeBinding::string_enum(
                "MobRemoteMemberRuntimeObservedState",
                &[
                    "Initializing",
                    "Idle",
                    "Attached",
                    "Running",
                    "Retired",
                    "Stopped",
                    "Destroyed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MobRemoteMemberRuntimeTerminality",
                &["NonTerminal", "Terminal"],
            ),
            NamedTypeBinding::string_enum(
                "MobSpawnMemberAdmissionKind",
                &[
                    "Denied",
                    "Allowed",
                    "NonPortableRustBundles",
                    "NonPortablePerSpawnExternalTools",
                    "NonPortableMobDefaultExternalTools",
                    "NonPortableDefaultLlmClientOverride",
                    "NonPortableHostSurfaceMcpAllowlist",
                    "NonPortableInheritedToolFilter",
                    "NonPortableWorkgraphTools",
                    "SecretBearingShellEnv",
                    "SecretBearingMcpStdioEnv",
                    "SecretBearingMcpHttpHeaders",
                    "MissingHostCapabilityAutonomousMembers",
                    "MissingHostCapabilityDurableSessions",
                    "MissingHostCapabilityTrackedInputCancel",
                    "MissingHostCapabilityProtocolV4",
                    "MissingHostCapabilityMemoryStore",
                    "MissingHostCapabilityMcp",
                    "HostNotBound",
                    "OwnerBridgeSessionAbsent",
                    "LaunchModePlacementMismatch",
                    "ResolvedSpecDigestAbsent",
                ],
            ),
            NamedTypeBinding::string_enum("MobCurrentMobAdmissionKind", &["Denied", "Allowed"]),
            NamedTypeBinding::string_enum("MobSpawnToolAdmissionKind", &["Denied", "Allowed"]),
            NamedTypeBinding::string_enum("MobCreateMobAdmissionKind", &["Denied", "Allowed"]),
            NamedTypeBinding::string_enum(
                "MobProfileMutationAdmissionKind",
                &["Denied", "Allowed"],
            ),
            NamedTypeBinding::string_enum(
                "MobMemberOperationEligibilityKind",
                &["DeniedNotRunning", "Admitted"],
            ),
            NamedTypeBinding::string_enum(
                "MobBridgeRejectionCause",
                &[
                    "NotBound",
                    "StaleSupervisor",
                    "SenderMismatch",
                    "AlreadyBound",
                    "InvalidBootstrapToken",
                    "UnsupportedProtocolVersion",
                    "InvalidSupervisorSpec",
                    "InvalidPeerSpec",
                    "AddressMismatch",
                    "Unsupported",
                    "Internal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MobBridgeRejectionRecovery",
                &["FatalBubbleUp", "RebindRecover"],
            ),
            NamedTypeBinding::string_enum(
                "MobPendingSupervisorAcceptanceKind",
                &["Fatal", "NotConfirmedReattempt", "StalePendingAuthority"],
            ),
            NamedTypeBinding::string_enum("MobFrameSeedDisposition", &["Seeded", "AlreadySeeded"]),
            NamedTypeBinding::string_enum(
                "MemberLiveMaterializationObservationKind",
                &["DurableSnapshotPresent", "DurableSnapshotMissing"],
            ),
            NamedTypeBinding::string_enum(
                "MemberRevivalVerdictKind",
                &["ReviveAuthorized", "BrokenRecorded"],
            ),
            // Member residency (Dormant / Waking / Live).
            NamedTypeBinding::string_enum(
                "MemberMaterializationPhase",
                &["Dormant", "Waking", "Live"],
            ),
            NamedTypeBinding::string_enum(
                "MemberWakeCause",
                &[
                    "Boot",
                    "HostDelivery",
                    "PeerDelivery",
                    "Operator",
                    "PlacedPeerWired",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberWakeVerdictKind",
                &["Authorized", "Joined", "AlreadyLive", "Refused"],
            ),
            NamedTypeBinding::string_enum(
                "MemberWakeRefusalKind",
                &[
                    "Broken",
                    "Retiring",
                    "NotAMember",
                    "HostOwned",
                    "MobNotRunning",
                    "LifecycleOriginFenced",
                    "NonAuthoritativeComposition",
                    "HostPreparationPending",
                    "ResumeGateUnavailable",
                    "SuppressedLifecycleNotice",
                    "SenderWaking",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberWakeRetryableKind",
                &[
                    "ResumeGateUnavailable",
                    "HostingClaimHeld",
                    "WakeTimedOut",
                    "BuildPreparationRefused",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberCustodyRestoreKind",
                &["StartupBinding", "CleanupDelivery"],
            ),
            NamedTypeBinding::string_enum(
                "MemberCustodyCauseKind",
                &[
                    "ServedElsewhere",
                    "HostingUnavailable",
                    "DurableTailUnprovable",
                    "StoreUnavailable",
                    "StoreUnreadable",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberWakeAbandonKind",
                &[
                    "NotCurrent",
                    "ReloadRefused",
                    "Unsettled",
                    "ReadinessFailed",
                    "TopologyFailed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberWakeAbandonCause",
                &["MobStopping", "MobCompleting", "MobDestroying"],
            ),
            NamedTypeBinding::string_enum(
                "MemberWakeFeedbackVerdict",
                &["Applied", "StaleAttempt"],
            ),
            NamedTypeBinding::string_enum(
                "MemberMaterializationLossCause",
                &[
                    "RegistrationReleased",
                    "ExecutorRetired",
                    "ActorDiscarded",
                    "DurabilityReload",
                    "ReconfigureRollback",
                    "ObservedMissing",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberMaterializationReleaseOutcome",
                &["Released", "Stale"],
            ),
            NamedTypeBinding::string_enum(
                "CompositionAuthorityKind",
                &["Authoritative", "NonAuthoritative"],
            ),
            NamedTypeBinding::string_enum(
                "MemberRecoveryObligationKind",
                &["None", "RuntimeWork", "PendingDelivery", "Unobserved"],
            ),
            NamedTypeBinding::string_enum(
                "BootMaterializationKind",
                &["Wake", "StayDormant", "VerifyThenDormant"],
            ),
            NamedTypeBinding::string_enum(
                "MemberRestorePolicyKind",
                &["OnDemand", "OnDemandVerified", "Eager"],
            ),
            NamedTypeBinding::string_enum("PeerInputClass", &["Content", "Lifecycle"]),
            NamedTypeBinding::string_enum("PeerNoticeDisposition", &["Deliver", "Suppressed"]),
            NamedTypeBinding::string_enum("PeerTransportKind", &["Inproc", "Tcp", "Uds"]),
            NamedTypeBinding::string_enum(
                "MemberBootObligationCause",
                &["Obligation", "EndpointPending", "PlacedPeerWired"],
            ),
            NamedTypeBinding::string_enum(
                "PlacedRetirementQuiesce",
                &[
                    "Requested",
                    "Settled",
                    "SendsOutstanding",
                    "NotLive",
                    "HostDoesNotServe",
                    "HostUnavailable",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberReleaseVerdict",
                &[
                    "Release",
                    "NothingMaterialized",
                    "WakeInFlight",
                    "HostOwned",
                    "NotAMember",
                    "NotYetReleasable",
                    "PinnedByPlacedPeer",
                    "Stale",
                    "OperationOwnerInUse",
                ],
            ),
            // Identity entries (0.9.9).
            NamedTypeBinding::string_enum("IdentityEntryOrigin", &["Declared", "Created"]),
            // Rotation targets (0.9.8): a new session, or the member's own.
            NamedTypeBinding::string_enum("RotationTarget", &["FreshSession", "SameSession"]),
            // Why the machine refuses a fresh-life respawn (0.9.8).
            NamedTypeBinding::string_enum("RespawnRefusalReason", &["IdentityEntryKeepsSession"]),
            // Operator instructions (0.9.9): a record's slot effect and
            // target kind, why a member's delivery is blocked or deferred,
            // and why a write is refused.
            NamedTypeBinding::string_enum("InstructionEffect", &["Absent", "Active"]),
            NamedTypeBinding::string_enum(
                "InstructionTargetKind",
                &["Mob", "Profile", "Member", "MemberAndForks"],
            ),
            NamedTypeBinding::string_enum(
                "MemberInstructionBlock",
                &[
                    "MemberHostUnsupported",
                    "SlotManagedByActivation",
                    "DurabilityUnavailable",
                    "OwnedBySession",
                    "OwnedByOtherMob",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberInstructionDeferReason",
                &[
                    "NotOwed",
                    "SessionUnborn",
                    "SessionUnbound",
                    "Retiring",
                    "MobNotRunning",
                    "SpawnInFlight",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OperatorInstructionRefusal",
                &[
                    "StaleRevision",
                    "RevisionConflict",
                    "UnknownSlot",
                    "SlotLimitExceeded",
                    "BodyTooLarge",
                    "ActiveSetBudgetExceeded",
                    "MobTerminal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "LegacyIdentityEntryAdoptionKind",
                &[
                    "Adopted",
                    "AlreadyAnEntry",
                    "NameHeldByWorker",
                    "NotAdoptable",
                    "StaleObservation",
                    "NotSeated",
                    "NonAuthoritative",
                    "MobNotRunning",
                    "RetireUnadopted",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AgentLaneMemberAdmissionKind",
                &["Admitted", "IdentityMember"],
            ),
            // The declared apply (0.9.9): unseated causes, host preparation
            // causes, declared placements, verdicts, the seal's verdict and
            // why an archived session record is let go.
            NamedTypeBinding::string_enum(
                "UnseatedEntryCause",
                &[
                    "SeatOwed",
                    "HostedOnFirstUse",
                    "HeldCreation",
                    "PreparationPending",
                    "Archived",
                ],
            ),
            NamedTypeBinding::string_enum(
                "HostPreparationCause",
                &[
                    "FirstBootRow",
                    "RoleMigrationUndeclared",
                    "BuildPreparationRetry",
                ],
            ),
            NamedTypeBinding::string_enum("EntryPlacementKind", &["Local", "Placed", "External"]),
            NamedTypeBinding::string_enum(
                "IdentityEntryVerdict",
                &[
                    "Kept",
                    "SeatOwed",
                    "HostedOnFirstUse",
                    "AwaitHeldCreation",
                    "PreparationPending",
                    "RuntimeModeRestamp",
                    "RoleMigrate",
                    "RoleRotate",
                    "RoleMigrationHeld",
                    "LifecycleInFlight",
                    "RefusedNameHeldByWorker",
                    "RefusedHostAdopted",
                    "RefusedNonAuthoritative",
                    "MobNotRunning",
                    "RefusedNameOwnedByCreated",
                    "RefusedNameTombstoned",
                    "RefusedNameUnreadable",
                    "RecordOnly",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DeclaredRosterSealVerdict",
                &["Sealed", "NonAuthoritative", "MobNotRunning"],
            ),
            NamedTypeBinding::string_enum(
                "ArchivedSessionForgetReason",
                &["SessionAbsent", "FreshLifeRequested"],
            ),
            NamedTypeBinding::string_enum("FirstBootRequestKind", &["None", "Resume", "Fresh"]),
            NamedTypeBinding::string_enum(
                "DeclaredApplyOpenVerdict",
                &["Opened", "Busy", "MobNotRunning"],
            ),
            // Created identity entries (0.9.9): the presence a created
            // entry's row records, as the boot's scan read it.
            NamedTypeBinding::string_enum(
                "RecoveredPresence",
                &[
                    "Present",
                    "PresentUnseated",
                    "PendingConstruction",
                    "Tombstone",
                    "Unreadable",
                    "Archived",
                ],
            ),
            // Identity changes (0.9.9): a change's receipt and consent as its
            // commit step observed them, its admission verdict, and the
            // verdict of a new store-owned entry's record.
            NamedTypeBinding::string_enum(
                "IdentityChangeReceiptKind",
                &["Absent", "Same", "Other"],
            ),
            NamedTypeBinding::string_enum(
                "IdentityChangeConsentKind",
                &["Policy", "Decided", "Imported"],
            ),
            NamedTypeBinding::string_enum(
                "IdentityChangeAdmissionKind",
                &[
                    "Admitted",
                    "Replayed",
                    "OperationReused",
                    "NonAuthoritative",
                    "ChangesHeld",
                    "DecisionUnbound",
                    "DecisionExpired",
                    "ImportedNotHostOperator",
                    "GrantRevoked",
                    "MobNotRunning",
                    "StaleSpec",
                    "RowsPurged",
                ],
            ),
            NamedTypeBinding::string_enum(
                "CreatedIdentityRecordVerdict",
                &[
                    "Recorded",
                    "NameHeldByIdentity",
                    "NameHeldByWorker",
                    "NameTombstoned",
                    "NameUnreadable",
                    "NonAuthoritative",
                    "ChangesHeld",
                    "MobNotRunning",
                ],
            ),
            // One identity's removal, archive or unarchive, and its verdict.
            NamedTypeBinding::string_enum(
                "IdentityEntryChangeKind",
                &["Remove", "Archive", "Unarchive"],
            ),
            NamedTypeBinding::string_enum(
                "IdentityEntryChangeVerdict",
                &[
                    "Retiring",
                    "Removed",
                    "AlreadyRemoved",
                    "Archiving",
                    "Archived",
                    "AlreadyArchived",
                    "Restored",
                    "NotArchived",
                    "OwnedByRoster",
                    "Unknown",
                    "InFlight",
                    "NameUnreadable",
                    "NonAuthoritative",
                    "ChangesHeld",
                    "MobNotRunning",
                    "PreparationPending",
                ],
            ),
            // Held constructions (0.9.9): the verdicts of a construction's
            // start, of a settle and of an attempt's end, and how an attempt
            // ended.
            NamedTypeBinding::string_enum(
                "PreparationConstructionVerdict",
                &[
                    "Held",
                    "NotPending",
                    "NotConstructed",
                    "ConstructionOpen",
                    "NonAuthoritative",
                    "MobNotRunning",
                ],
            ),
            NamedTypeBinding::string_enum(
                "PreparationSettleVerdict",
                &[
                    "Seat",
                    "ActivationAccepted",
                    "NotPending",
                    "ConstructionRequired",
                    "ConstructionOpen",
                    "StaleAttempt",
                    "Expired",
                    "Mismatch",
                    "ActivationPending",
                    "NonAuthoritative",
                    "MobNotRunning",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ConstructionEndKind",
                &["Aborted", "Expired", "Refused", "PublicationFailed"],
            ),
            NamedTypeBinding::string_enum(
                "ConstructionEndVerdict",
                &["Ended", "NotOpen", "ActivationPending"],
            ),
            // The one-entry unlist of a roster-owned identity (0.9.9).
            NamedTypeBinding::string_enum(
                "UnlistEntryVerdict",
                &[
                    "Retiring",
                    "Removed",
                    "Deferred",
                    "NotADeclaredEntry",
                    "NonAuthoritative",
                    "MobNotRunning",
                ],
            ),
            // A host's adoption over a declared identity entry (0.9.11).
            NamedTypeBinding::string_enum(
                "HostAdoptionEntryVerdict",
                &[
                    "Adopting",
                    "Ended",
                    "Deferred",
                    "NotADeclaredEntry",
                    "NonAuthoritative",
                    "MobNotRunning",
                ],
            ),
            // Owned edges (0.9.11): why an owned edge ends, and the verdicts
            // of a declaration, of an end and of a plain unwire's admission.
            NamedTypeBinding::string_enum("OwnedEdgeEndCause", &["OwnerChange", "PolicyDenied"]),
            NamedTypeBinding::string_enum(
                "OwnedEdgeDeclareVerdict",
                &[
                    "Declared",
                    "AlreadyOwned",
                    "PeerUnknown",
                    "OwnerInvalid",
                    "MobNotRunning",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OwnedEdgeEndVerdict",
                &[
                    "Ended",
                    "NotOwner",
                    "Absent",
                    "NonAuthoritative",
                    "ChangesHeld",
                    "MobNotRunning",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberUnwireAdmission",
                &["Admitted", "OwnedIdentityEdge"],
            ),
            // Owned edges (0.9.11): the verdicts of an owned edge's
            // realization and of an import's restoration of one.
            NamedTypeBinding::string_enum(
                "OwnedEdgeRealization",
                &["Realize", "NotOwned", "EndNotAnIdentity"],
            ),
            NamedTypeBinding::string_enum(
                "OwnedEdgeRestoreVerdict",
                &["Restored", "Skipped", "MobNotRunning"],
            ),
            // Adoption into store custody (0.9.11): its source, its verdict
            // and why an identity is not adoptable.
            NamedTypeBinding::string_enum("IdentityAdoptionSource", &["Roster", "Worker"]),
            NamedTypeBinding::string_enum(
                "IdentityAdoptionVerdict",
                &[
                    "Adopted",
                    "NotAdoptable",
                    "PredecessorMismatch",
                    "AdmissionUnsettled",
                    "DeclaredApplyOpen",
                    "NameUnreadable",
                    "NameTombstoned",
                    "NonAuthoritative",
                    "ChangesHeld",
                    "MobNotRunning",
                ],
            ),
            NamedTypeBinding::string_enum(
                "IdentityNotAdoptableReason",
                &[
                    "StoreOwned",
                    "NotAnIdentity",
                    "RosterOwned",
                    "NotAMember",
                    "Placed",
                    "NoSession",
                    "HostedOnFirstUse",
                    "AwaitingHeldCreation",
                    "AwaitingHostPreparation",
                    "ProfileOverride",
                ],
            ),
            // The downgrade cycle (0.9.11): the purge's verdict, an imported
            // record's kind and its name's row, and the record's verdict.
            NamedTypeBinding::string_enum(
                "IdentityRowsPurgeVerdict",
                &[
                    "Purged",
                    "NonAuthoritative",
                    "Replayed",
                    "OperationReused",
                    "RowsPurged",
                    "NotHostOperator",
                    "ChangesNotHeld",
                    "MobNotRunning",
                    "NothingToPurge",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ImportedRecordKind",
                &["Present", "PendingPreparation", "Archived", "Tombstone"],
            ),
            NamedTypeBinding::string_enum("ImportedRowState", &["Absent", "Same", "Other"]),
            NamedTypeBinding::string_enum(
                "IdentityImportVerdict",
                &[
                    "RestoredInPlace",
                    "RestoredOwedSeat",
                    "RestoredPending",
                    "RestoredArchived",
                    "RestoredTombstone",
                    "RestoredByAdoption",
                    "Unchanged",
                    "NameTakenMeanwhile",
                    "Unsettled",
                    "NonAuthoritative",
                    "ChangesHeld",
                    "RowsPurged",
                    "MobNotRunning",
                ],
            ),
            NamedTypeBinding::string("RuntimeEpochId"),
            NamedTypeBinding::string("ResumeAttemptId"),
            NamedTypeBinding::u64("MobDefinitionEpoch"),
            NamedTypeBinding::type_path_struct(
                "ResumeMemberBinding",
                "crate::catalog::dsl::mob_machine::ResumeMemberBinding",
                vec![
                    TypePathStructField::named("agent_runtime_id", "AgentRuntimeId"),
                    TypePathStructField::named("fence_token", "FenceToken"),
                    TypePathStructField::named("session_id", "SessionId"),
                    TypePathStructField::named("definition_epoch", "MobDefinitionEpoch"),
                ],
            ),
            NamedTypeBinding::string_enum(
                "ResumeMemberOutcomeDisposition",
                &["Current", "RollbackRequired"],
            ),
            NamedTypeBinding::string_enum(
                "MobSpawnManyFailureObservationKind",
                &[
                    "ProfileNotFound",
                    "MemberNotFound",
                    "MemberAlreadyExists",
                    "NotExternallyAddressable",
                    "InvalidTransition",
                    "WiringError",
                    "SupervisorRotationIncomplete",
                    "BridgeCommandRejected",
                    "MemberRestoreFailed",
                    "KickoffWaitTimedOut",
                    "ReadyWaitTimedOut",
                    "DefinitionError",
                    "FlowNotFound",
                    "FlowFailed",
                    "RunNotFound",
                    "RunCanceled",
                    "FlowTurnTimedOut",
                    "FrameDepthLimitExceeded",
                    "FrameAtomicPersistenceUnavailable",
                    "SpecRevisionConflict",
                    "SchemaValidation",
                    "InsufficientTargets",
                    "TopologyViolation",
                    "BridgeDeliveryRejected",
                    "SupervisorEscalation",
                    "UnsupportedForMode",
                    "MissingMemberCapability",
                    "ResetBarrier",
                    "StorageError",
                    "SessionError",
                    "CommsError",
                    "CallbackPending",
                    "StaleFenceToken",
                    "StaleEventCursor",
                    "WorkNotFound",
                    "Internal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MobSpawnManyFailureCauseKind",
                &[
                    "ProfileNotFound",
                    "MemberNotFound",
                    "MemberAlreadyExists",
                    "NotExternallyAddressable",
                    "InvalidTransition",
                    "WiringError",
                    "BridgeCommandRejected",
                    "MemberRestoreFailed",
                    "KickoffWaitTimedOut",
                    "ReadyWaitTimedOut",
                    "DefinitionError",
                    "FlowNotFound",
                    "FlowFailed",
                    "RunNotFound",
                    "RunCanceled",
                    "FlowTurnTimedOut",
                    "FrameDepthLimitExceeded",
                    "FrameAtomicPersistenceUnavailable",
                    "SpecRevisionConflict",
                    "SchemaValidation",
                    "InsufficientTargets",
                    "TopologyViolation",
                    "BridgeDeliveryRejected",
                    "SupervisorEscalation",
                    "UnsupportedForMode",
                    "MissingMemberCapability",
                    "ResetBarrier",
                    "StorageError",
                    "SessionError",
                    "CommsError",
                    "CallbackPending",
                    "StaleFenceToken",
                    "StaleEventCursor",
                    "WorkNotFound",
                    "Internal",
                ],
            ),
            NamedTypeBinding::type_path(
                "MobToolCallerProvenance",
                "meerkat_core::service::MobToolCallerProvenance",
            ),
            NamedTypeBinding::string_enum("MobMemberState", &["Active", "Retiring"]),
            NamedTypeBinding::string_enum(
                "AutonomousShutdownMemberActionKind",
                &["Interrupt", "SkipTerminalRetirementAnchor", "KeepForResume"],
            ),
            NamedTypeBinding::string_enum(
                "MemberWaitClassificationKind",
                &["RuntimeMaterialPresent", "MissingRuntimeMaterial"],
            ),
            NamedTypeBinding::string_enum(
                "MemberHealthClass",
                &["Healthy", "Degraded", "Wedged", "Unknown"],
            ),
            NamedTypeBinding::string_enum(
                "MemberProgressEventKind",
                &["ExecutionAdvanced", "BecameIdle", "Unchanged"],
            ),
            NamedTypeBinding::string_enum(
                "MobPhase",
                &["Running", "Stopped", "Completed", "Destroyed"],
            ),
            NamedTypeBinding::string_enum(
                "SubmitWorkRejectReasonKind",
                &[
                    "MobNotRunning",
                    "MemberNotFound",
                    "StaleFenceToken",
                    "NotExternallyAddressable",
                    "StaleSessionBinding",
                    "IdentityMember",
                ],
            ),
            NamedTypeBinding::string_enum(
                "NodeRunStatus",
                &[
                    "Pending",
                    "Ready",
                    "Running",
                    "Completed",
                    "Failed",
                    "Skipped",
                    "Canceled",
                ],
            ),
            NamedTypeBinding::string("RunId"),
            NamedTypeBinding::string("SessionId"),
            NamedTypeBinding::string("StepId"),
            NamedTypeBinding::type_path(
                "OpaquePrincipalToken",
                "meerkat_core::service::OpaquePrincipalToken",
            ),
            NamedTypeBinding::string_enum(
                "StepRunStatus",
                &["Dispatched", "Completed", "Failed", "Skipped", "Canceled"],
            ),
            NamedTypeBinding::string_enum(
                "SpawnPolicyRuntimeMode",
                &["AutonomousHost", "TurnDriven"],
            ),
            NamedTypeBinding::type_path(
                "SupervisorProtocolVersion",
                "crate::catalog::dsl::mob_machine::SupervisorProtocolVersion",
            ),
            NamedTypeBinding::string_enum(
                "RespawnTopologyRestoreResultKind",
                &["Completed", "TopologyRestoreFailed"],
            ),
            NamedTypeBinding::string("RespawnTopologyPeerId"),
            NamedTypeBinding::string("WiringEdge"),
            NamedTypeBinding::string_enum("WiringLifecycleKind", &["Wired", "Unwired"]),
            NamedTypeBinding::string("WorkId"),
            NamedTypeBinding::string_enum("WorkOrigin", &["External", "Internal", "Ingest"]),
            NamedTypeBinding::string_enum(
                "WorkContentAttribution",
                &["Conversational", "InjectedExecutionContext", "HostHuman"],
            ),
            NamedTypeBinding::type_path(
                "PeerAddress",
                "crate::catalog::dsl::mob_machine::PeerAddress",
            ),
            NamedTypeBinding::type_path("PeerId", "crate::catalog::dsl::mob_machine::PeerId"),
            NamedTypeBinding::type_path("PeerName", "crate::catalog::dsl::mob_machine::PeerName"),
            NamedTypeBinding::type_path(
                "PeerSigningKey",
                "crate::catalog::dsl::mob_machine::PeerSigningKey",
            ),
            // Multi-host mobs (§6.1/§6.2/§6.5/§15/§18) named types.
            NamedTypeBinding::type_path("HostId", "crate::catalog::dsl::mob_machine::HostId"),
            NamedTypeBinding::u64("HostBindingGeneration"),
            NamedTypeBinding::type_path_struct(
                "HostBindingGenerationTombstone",
                "crate::catalog::dsl::mob_machine::HostBindingGenerationTombstone",
                vec![
                    TypePathStructField::named("host_id", "HostId"),
                    TypePathStructField::named("binding_generation", "HostBindingGeneration"),
                ],
            ),
            NamedTypeBinding::string("PlacedSpawnId"),
            NamedTypeBinding::string_enum(
                "PlacedSpawnCarrierExpectedPhase",
                &["Pending", "Committed"],
            ),
            NamedTypeBinding::type_path_struct(
                "PlacedCarrierCleanupObligation",
                "crate::catalog::dsl::mob_machine::PlacedCarrierCleanupObligation",
                vec![
                    TypePathStructField::named("agent_identity", "AgentIdentity"),
                    TypePathStructField::named("spawn_id", "PlacedSpawnId"),
                    TypePathStructField::named("generation", "Generation"),
                    TypePathStructField::named("fence_token", "FenceToken"),
                    TypePathStructField::string("provision_operation_id"),
                    TypePathStructField::named("operation_owner_session_id", "SessionId"),
                    TypePathStructField::named("expected_phase", "PlacedSpawnCarrierExpectedPhase"),
                ],
            ),
            NamedTypeBinding::string_enum("HostBindPhase", &["Requested", "Bound"]),
            NamedTypeBinding::type_path(
                "LiveWsEndpointUrl",
                "crate::catalog::dsl::mob_machine::LiveWsEndpointUrl",
            ),
            NamedTypeBinding::type_path(
                "PrincipalId",
                "crate::catalog::dsl::mob_machine::PrincipalId",
            ),
            // String binding (not type_path): MeerkatMachine already declares
            // `InputId` as String and the meerkat_mob_seam composition requires
            // one binding per name — it is the same delivery-input-id fact
            // (SessionId follows the same newtype-in-tail/string-in-metadata
            // pattern).
            NamedTypeBinding::string("InputId"),
            NamedTypeBinding::string_enum(
                "ControlScope",
                &[
                    "List",
                    "ReadHistory",
                    "SubscribeEvents",
                    "SendCommand",
                    "Cancel",
                    "Retire",
                    "WireTopology",
                    "Live",
                    "AdminHost",
                    "AdminGrants",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberSessionDisposal",
                &[
                    "Archived",
                    "RuntimeReleasedOnlyHostOwned",
                    "RuntimeReleasedOnlyNoDurableSessions",
                    "KeptForSuccessor",
                ],
            ),
            NamedTypeBinding::string_enum(
                "FlowStepDispatchKind",
                &[
                    "Local",
                    "RemoteTurnDirective",
                    "RejectedOverlayAutonomous",
                    "RejectedHostIncapable",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberOperatorRejectKind",
                &[
                    "UnknownIdentity",
                    "SenderKeyMismatch",
                    "StaleGeneration",
                    "StaleFence",
                    "StaleSession",
                    "StaleHost",
                    "StaleHostBindingGeneration",
                    "HostRevoked",
                    "NoPlacement",
                ],
            ),
            NamedTypeBinding::string_enum("RouteObligationKind", &["Install", "Remove"]),
            NamedTypeBinding::u64("RemoteTurnDispatchSequence"),
            NamedTypeBinding::type_path_struct(
                "RouteInstallObligation",
                "crate::catalog::dsl::mob_machine::RouteInstallObligation",
                vec![
                    TypePathStructField::named("edge", "WiringEdge"),
                    TypePathStructField::named("host", "HostId"),
                    TypePathStructField::named("kind", "RouteObligationKind"),
                ],
            ),
            NamedTypeBinding::type_path_struct(
                "ExternalRouteObligation",
                "crate::catalog::dsl::mob_machine::ExternalRouteObligation",
                vec![
                    TypePathStructField::named("edge", "ExternalPeerEdge"),
                    TypePathStructField::named("host", "HostId"),
                    TypePathStructField::named("kind", "RouteObligationKind"),
                ],
            ),
            NamedTypeBinding::type_path_struct(
                "RemoteTurnObligation",
                "crate::catalog::dsl::mob_machine::RemoteTurnObligation",
                vec![
                    TypePathStructField::named("agent_identity", "AgentIdentity"),
                    TypePathStructField::named("host_id", "HostId"),
                    TypePathStructField::named("host_binding_generation", "HostBindingGeneration"),
                    TypePathStructField::named("member_session_id", "SessionId"),
                    TypePathStructField::named("generation", "Generation"),
                    TypePathStructField::named("fence_token", "FenceToken"),
                    TypePathStructField::named("dispatch_sequence", "RemoteTurnDispatchSequence"),
                    TypePathStructField::named("input_id", "InputId"),
                    TypePathStructField::named("run_id", "RunId"),
                    TypePathStructField::named("step_id", "StepId"),
                ],
            ),
            NamedTypeBinding::string_enum(
                "PlacedCompletionLifecycleIntentKind",
                &["Stop", "Reset", "Complete", "RetireAll", "Destroy"],
            ),
            NamedTypeBinding::type_path_struct(
                "PlacedCompletionObligation",
                "crate::catalog::dsl::mob_machine::PlacedCompletionObligation",
                vec![
                    TypePathStructField::named("agent_identity", "AgentIdentity"),
                    TypePathStructField::named("host_id", "HostId"),
                    TypePathStructField::named("host_binding_generation", "HostBindingGeneration"),
                    TypePathStructField::named("member_session_id", "SessionId"),
                    TypePathStructField::named("generation", "Generation"),
                    TypePathStructField::named("fence_token", "FenceToken"),
                    TypePathStructField::named("dispatch_sequence", "RemoteTurnDispatchSequence"),
                    TypePathStructField::named("input_id", "InputId"),
                ],
            ),
            NamedTypeBinding::type_path_struct(
                "PlacedKickoffObligation",
                "crate::catalog::dsl::mob_machine::PlacedKickoffObligation",
                vec![
                    TypePathStructField::named("agent_identity", "AgentIdentity"),
                    TypePathStructField::named("host_id", "HostId"),
                    TypePathStructField::named("host_binding_generation", "HostBindingGeneration"),
                    TypePathStructField::named("member_session_id", "SessionId"),
                    TypePathStructField::named("generation", "Generation"),
                    TypePathStructField::named("fence_token", "FenceToken"),
                    TypePathStructField::named("input_id", "InputId"),
                    TypePathStructField::string("objective_id"),
                ],
            ),
            NamedTypeBinding::string_enum(
                "PlacedKickoffOutcomeKind",
                &[
                    "Started",
                    "CallbackPending",
                    "Failed",
                    "Cancelled",
                    "RejectedNoEffect",
                    "Disposed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "PlacedKickoffClosureKind",
                &["Acknowledged", "Disposed", "RejectedNoEffect"],
            ),
            // Mob coordination board types (folded from the former standalone
            // MobCoordinationLifecycleAuthorityMachine).
            NamedTypeBinding::string("WorkIntentId"),
            NamedTypeBinding::string("ResourceClaimId"),
            NamedTypeBinding::string("CoordinationResourceRef"),
            NamedTypeBinding::string_enum(
                "MobCoordinationWorkIntentStatus",
                &["Planned", "Active", "Blocked", "Completed", "Cancelled"],
            ),
            NamedTypeBinding::string_enum(
                "MobCoordinationResourceClaimStatus",
                &["Active", "Released", "Expired", "Cancelled"],
            ),
            NamedTypeBinding::string_enum(
                "MobCoordinationResourceClaimKind",
                &["Advisory", "SoftReservation", "Exclusive"],
            ),
            NamedTypeBinding::string_enum(
                "MobCoordinationEventKind",
                &[
                    "WorkIntentRecorded",
                    "WorkIntentStatusChanged",
                    "ResourceClaimRecorded",
                    "ResourceClaimStatusChanged",
                    "ResourceClaimOverlapObserved",
                ],
            ),
            NamedTypeBinding::string_enum(
                "RetireAtScopeVerdictKind",
                &[
                    "Current",
                    "NoCurrentIncarnation",
                    "StaleFenceToken",
                    "StaleSessionBinding",
                    "MobNotRunning",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberDispatchAdmissionLineage",
                &[
                    "NoneRecorded",
                    "Recorded",
                    "SourceBuiltGated",
                    "SourceBuiltUngated",
                    "SourceRebuildGated",
                    "SourceRebuildUngated",
                    "Unknown",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MemberDispatchAdmissionHostAnswer",
                &["NotAsked", "Derived", "NoneDerived"],
            ),
            NamedTypeBinding::string_enum(
                "MemberDispatchAdmissionVerdict",
                &["AskHost", "Inherit", "Refused", "NoneRequired"],
            ),
        ],
        input_variant_ids(MOB_MACHINE_RUNTIME_INTERNAL_INPUTS),
    )
    .with_ci_step_limit(1)
    // Identity classification is a stateless pure projection. TLC proves its
    // lifecycle integration with one typed payload representative per field;
    // the generated-kernel product tests exhaustively prove all classifier
    // payload combinations and decision mapping.
    .with_tlc_representative_input(input_variant_id("ClassifyIdentityReconciliation"))
    // ADJ-P4-5: the plan's 2 hosts x 3 members deep-verification bound —
    // deep-profile model-checker configuration, not machine vocabulary.
    .with_deep_domain_override("AgentIdentityValues", 3);
    metadata.command_plans = mob_spawn_command_plans();
    metadata
}

runtime_internal_inputs!(
    MobMachineRuntimeInternalInput,
    MOB_MACHINE_RUNTIME_INTERNAL_INPUTS,
    mob_machine::MobMachineInputVariant,
    [
        AdvanceDefinitionEpoch,
        AuthorizeFlowFrameReducerCommand,
        AuthorizeFlowRunReducerCommand,
        AuthorizeLoopIterationReducerCommand,
        AuthorizeSpawnProfile,
        // Spawn-exec ladder internal sub-steps driven by finalize_spawn_*; the
        // membership-establishing `CommitSpawnMembership` is the surfaced spawn
        // command target and is NOT runtime-internal.
        BeginSpawnExec,
        CommitSpawnActivation,
        AbortSpawnExec,
        // Exact placed-carrier deletion is a runtime-owned recovery/teardown
        // protocol. Public commands cannot authorize or resolve the persisted
        // operation/phase witness directly.
        AuthorizePlacedCarrierCleanup,
        ResolvePlacedCarrierCleanup,
        ClassifyFlowRunTerminality,
        ClassifyFlowStepTerminality,
        ClassifyFlowFrameTerminalStatus,
        ClassifyScheduledFlowRecovery,
        ClassifyFlowRunPublicResult,
        BindOwnerBridgeSession,
        ClassifyMemberWait,
        ResolveAutonomousShutdownMemberAction,
        // Sampled by the actor as part of `MemberStatus`; the transition owns
        // the durable progress/health projection but is not independently
        // callable from a public surface.
        ObserveMemberProgress,
        ClassifySpawnManyFailure,
        ResolveFlowDelegationEdgeAdmission,
        ClassifyRemoteMemberRuntimeObservation,
        ResolveSpawnMemberAdmission,
        ResolveCurrentMobAdmission,
        ResolveOwnedMemberAdmission,
        ResolveSpawnToolAdmission,
        ResolveCreateMobAdmission,
        ResolveProfileMutationAdmission,
        ClassifyMemberOperationEligibility,
        ClassifyRetirePendingSpawnDisposition,
        ClassifyBridgeRejectionRecovery,
        ClassifyPendingSupervisorAcceptance,
        ClassifyIdentityReconciliation,
        CreateFrameSeed,
        CreateLoopSeed,
        CreateRunSeed,
        KickoffCancelRequested,
        KickoffClear,
        KickoffMarkPending,
        BindObjectiveOwner,
        KickoffMarkStarting,
        // 0.7.2 L5 disciplined shell inputs: teardown drain-obligation
        // closures fired by the mob actor, never by surfaces.
        KickoffQuiesced,
        CancelPendingSpawn,
        KickoffResolveCallbackPending,
        KickoffResolveFailed,
        KickoffResolveStarted,
        RecordLoopBodyFrameCompleted,
        RecordLoopUntilConditionFailed,
        RecordLoopUntilConditionMet,
        RequestPendingSessionIngressDetachForMobDestroy,
        RetireAbsent,
        ResolveCancelAllWorkRejection,
        ResolveSubmitWorkRejection,
        // Generated composition failure closure inputs. These are emitted by
        // the actor shell after a routed runtime consumer refusal and are not
        // callable through the public mob command surface.
        ResolveRuntimeBindingRefusal,
        ResolveRuntimeIngressRefusal,
        ResolveRuntimeRetireRefusal,
        RetryRuntimeRetire,
        RecordRemoteMemberRuntimeRetired,
        RecordRemoteMemberSupervisorRevoked,
        SubscribeStructuralEvents,
        RegisterMemberPeer,
        ResolveSpawnPolicy,
        StartupMarkReady,
        SessionIngressDetachFailedForMobDestroy,
        SessionIngressDetachedForMobDestroy,
        AuthorizeMobEventRouterMemberSubscription,
        AuthorizeMobEventRouterMemberRemoval,
        PollEventsStrict,
        AuthorizeMemberPeerOverlay,
        AuthorizeMemberPeerRebind,
        AuthorizeMemberTrustWiring,
        AuthorizeMemberTrustUnwiring,
        AuthorizeMemberTrustCleanup,
        AuthorizeMemberTrustCleanupObserved,
        AuthorizeMemberEndpointMigrationTrustCleanup,
        AuthorizeRetiringMemberPeerOverlayCleanup,
        AuthorizeRetiringMemberTrustCleanupObserved,
        CleanupRetiringMemberWiring,
        RestoreRetiringMemberWiring,
        CleanupRetiringExternalPeer,
        RestoreRetiringExternalPeer,
        CleanupRetiringExternalPeerObservedAbsent,
        RestoreRetiringExternalPeerObservedAbsent,
        AuthorizeExternalPeerReciprocalTrust,
        AuthorizeExternalPeerReciprocalTrustRemoval,
        AdmitSupervisorRotation,
        ProvisionSupervisorAuthority,
        RecordSupervisorPendingRotation,
        CommitSupervisorRotation,
        ClearSupervisorAuthorityForDestroy,
        RestoreSupervisorAuthorityAfterDestroyRollback,
        RecordPendingRecipientTrust,
        ResolvePendingRecipientTrust,
        RollbackPendingRecipientTrust,
        // Multi-host mobs (§6/§15/§18): host bind lifecycle, materialization
        // failure recording, route/turn obligations, grants, member-operator
        // upcall admission, and flow-step dispatch classification are all
        // driven by the runtime shell in phase 1 (surfaces land later).
        BeginHostBind,
        CommitHostBind,
        HostRebound,
        PromoteCommittedPlacedSpawnCarrierBinding,
        RefreshHostCapabilities,
        RevokeHost,
        RecordMemberMaterializationFailure,
        RecordRouteInstall,
        AuthorizeRouteRemovalBeforeUnwire,
        ResolveRouteInstall,
        RollbackRouteInstall,
        // Placed-member external edges reuse the route-install obligation
        // shape; the actor alone drives them while realizing the edge on
        // the member's host.
        RecordExternalRouteInstall,
        AuthorizeExternalRouteRemovalBeforeUnwire,
        ResolveExternalRouteInstall,
        RollbackExternalRouteInstall,
        RecordRemoteTurnObligation,
        AbortRemoteTurnObligation,
        CommitRemoteTurnOutcome,
        ResolveRemoteTurnObligation,
        AcknowledgeRemoteTurnOutcome,
        DisposeRemoteTurnObligation,
        RecordPlacedCompletionObligation,
        RequestPlacedCompletionCancellation,
        ResolvePlacedCompletionOutcome,
        ClosePlacedCompletionOutcome,
        AcknowledgePlacedCompletionOutcome,
        DisposePlacedCompletionOutcome,
        BeginPlacedCompletionLifecycleQuiesce,
        EndPlacedCompletionLifecycleQuiesce,
        StartPlacedKickoff,
        ResolvePlacedKickoffStarted,
        ResolvePlacedKickoffCallbackPending,
        ResolvePlacedKickoffFailed,
        ResolvePlacedKickoffCancelled,
        RejectPlacedKickoffBeforeAdmission,
        AcknowledgePlacedKickoffOutcome,
        DisposePlacedKickoffObligation,
        GrantOperatorScopes,
        RevokeOperatorScopes,
        ResolveMemberOperatorAdmission,
        ClassifyFlowStepDispatch,
        RecordCoordinationWorkIntent,
        RecordCoordinationResourceClaim,
        UpdateCoordinationWorkIntentStatus,
        UpdateCoordinationResourceClaimStatus,
        ObserveCoordinationResourceClaimOverlap,
        InitializeAdaptiveRun,
        RecordPlanningDecision,
        RecordPlanRejected,
        ResolveLayerAdmission,
        RecordLayerProvisioned,
        RecordLayerRunStarted,
        IngestLayerTerminal,
        RecordLayerSetupFault,
        RecordLayerInterrupted,
        RecordLayerResultValidated,
        RecordLayerResultInvalid,
        RecordLayerMobDestroyed,
        RecordLayerMobRetained,
        RecordCleanupResolved,
        RecordBodyEvidenceMissing,
        ResolveAdaptiveFinish,
        RequestAdaptiveCancel,
        RecordDeadlineObserved,
        // WAVE G2 machine folds: shell-driven classifier + seed inputs.
        ProbeMemberAdmission,
        ComputeRespawnGeneration,
        ClassifyStepOutputFault,
        EscalateToSupervisor,
        EscalateToSupervisorNoEligibleTarget,
        EvaluateTopologyEdge,
        SetExternalMemberRebindCapability,
        ClassifyTurnTimeoutDisposition,
        SeedOrphanBudget,
        // The public Resume probe drives this attempt-fenced internal ladder.
        // These inputs cannot be invoked as standalone surface commands.
        BeginExplicitResume,
        CancelExplicitResume,
        SettleExplicitResumePreparation,
        AuthorizeExplicitResumeMember,
        ClassifyExplicitResumeMemberLive,
        ClassifyExplicitResumeMemberOutcome,
        SettleExplicitResumeMember,
        BeginExplicitResumeReadiness,
        SettleExplicitResumeReadiness,
        BeginExplicitResumeTopology,
        SettleExplicitResumeTopology,
        BeginExplicitResumeCleanup,
        SettleExplicitResumeCleanup,
        FinishExplicitResume,
        // A scoped retire carries a delivery scope; the actor drives this
        // classifier in the same command as the step it guards, so it is
        // never a standalone surface command.
        RetireAtScope,
        // Member residency: the builder seeds and plans, the actor wakes,
        // seats, rotates and classifies notices. None is a surface command.
        SeedMemberResidency,
        WakeMember,
        // The verdict on a peer wake ask, resolved by the actor before the
        // wake it may lead to. Not a surface command.
        ResolvePeerWakeAdmission,
        PlanBootMaterialization,
        SealBootMaterializationPlan,
        ClassifyPeerNotice,
        CommitDormantSeat,
        ResolveMemberHostPreparation,
        ResolveMemberBuildPreparation,
        BeginMemberRotation,
        CommitMemberRotation,
        ClassifyMemberRelease,
        // The close of a member's release: the actor marks it in the step
        // that starts the close, and the close's commit reports its end.
        // None is a surface command.
        BeginMemberReleaseClose,
        ResolveMemberReleaseClosed,
        EndMemberReleaseClose,
        // The quiesce a placed member's host runs for the member's
        // retirement: the actor marks it in the step that starts the stage
        // and records its outcome in the step that ends it. Neither is a
        // surface command.
        BeginPlacedMemberRetirementQuiesce,
        ResolvePlacedMemberRetirementQuiesce,
        // Identity entries: the handle's legacy adoption and the actor's
        // agent-lane member admission. Neither is a surface command.
        AdoptLegacyIdentityEntry,
        ResolveAgentLaneMemberAdmission,
        // The declared apply: the handle's verdict per declared identity, the
        // seal of a complete roster, and the release of an archived session
        // record before a fresh seat. None is a surface command.
        DeclareIdentityEntry,
        SealDeclaredRoster,
        ForgetArchivedSession,
        // The declared apply's open fact, opened and closed around each
        // apply by the handle. Neither is a surface command.
        OpenDeclaredApply,
        CloseDeclaredApply,
        // The reset's preflight admission, probed by the actor before the
        // reset's retirement batch. Not a surface command.
        AdmitReset,
        // Identity changes: the actor's commit step decides a change's
        // admission and records each new store-owned entry, and the handle
        // holds or releases the mob's changes. None is a surface command.
        AdmitIdentityChange,
        RecordCreatedIdentityEntry,
        SetIdentityChangesHeld,
        RemoveIdentityEntry,
        ArchiveIdentityEntry,
        UnarchiveIdentityEntry,
        // Host preparation: a held construction's start, a settle and an
        // attempt's end, decided in the handle's and the actor's steps. None
        // is a surface command.
        BeginPreparationConstruction,
        SettleHostPreparation,
        EndPreparationConstruction,
        // The one-entry unlist of a roster-owned identity, decided in the
        // actor's step for the handle's unlist. Not a surface command.
        UnlistIdentityEntry,
        // A host's takeover of a declared entry, decided in the identity
        // reconciler's step before it retires or materializes the member.
        // Not a surface command.
        TakeOverIdentityEntry,
        // Owned edges (0.9.11): an identity change's declaration and end of
        // an owned edge, a policy reload's end of one, decided in the
        // actor's steps, and a plain unwire's admission, decided before the
        // unwire. None is a surface command.
        DeclareOwnedIdentityEdge,
        EndOwnedIdentityEdge,
        AdmitMemberUnwire,
        // Adoption into store custody (0.9.11), decided in the actor's change
        // step. Not a surface command.
        AdoptIdentityIntoStore,
        // The downgrade cycle (0.9.11): the purge and each imported record,
        // decided in the actor's purge and import steps. Not surface
        // commands.
        PurgeIdentityRows,
        ImportIdentityRecord,
        // An owned edge's realization, a pure verdict a seat, a spawn and a
        // realization pass read before their wire, and the import's
        // restoration of an owned edge its restored record holds (0.9.11),
        // decided in the actor's steps. Not surface commands.
        AdmitOwnedEdgeRealization,
        RestoreOwnedIdentityEdge,
        // A member build's tool dispatch admission, decided in the step that
        // seats or rebuilds the member (a fork seat, a respawn, a wake, a
        // restore, a reload, an explicit resume). Not a surface command.
        ResolveMemberDispatchAdmission,
        // The record of a member incarnation whose lineage runs under a
        // tool dispatch admission, applied by the seat that requires it and
        // by the replay of a spawn row that carries it. Not a surface
        // command.
        RecordMemberDispatchAdmissionLineage,
        // The record of a fork-derived member's lineage root for operator
        // instructions, applied by the fork's seat and by the replay of a
        // spawn row that carries the root. Not a surface command.
        RecordMemberInstructionLineage,
        // The host's keep of a mob past the archive of its owner session,
        // sent by the handle for the host's explicit release. Not a surface
        // command of its own.
        ClearOwnerArchiveCleanup,
        // The record of the end of a member's operation owner, its removal
        // when that end was not applied, and the host's release of a member
        // from its operation owner: sent by the actor around the verbs that
        // end an owner and by the host's release. Not surface commands of
        // their own.
        MarkMemberOperationOwnerEnded,
        UnmarkMemberOperationOwnerEnded,
        ReleaseMemberOperationOwner,
        // The explicit resume's record of a member it found without a live
        // session, marked as one whose operation owner ended: sent by the
        // actor during an explicit resume. Not a surface command of its own.
        RecordExplicitResumeMemberOperationOwnerEndedDormant,
        ClassifyMemberBuildDelivery,
        ClassifyFlowStepAdmission,
    ]
);

pub fn mob_machine_runtime_internal_input_variants() -> Vec<mob_machine::MobMachineInputVariant> {
    MOB_MACHINE_RUNTIME_INTERNAL_INPUTS
        .iter()
        .copied()
        .map(MobMachineRuntimeInternalInput::input_variant)
        .collect()
}

pub fn dsl_schedule_lifecycle_machine() -> MachineSchema {
    schedule_lifecycle_schema_metadata()
        .attach_to(schedule_lifecycle::ScheduleLifecycleMachineState::schema())
}

pub fn schedule_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        // Schedule-side reciprocal ack tracks `Set<OccurrenceId>` and
        // receives `ConfirmOccurrencesSuperseded { occurrence_id }` from
        // the occurrence authority; both sides must agree on the atom.
        vec![
            // WAVE G1 fold (#250): opaque typed target-binding identity newtype.
            NamedTypeBinding::string("TargetBindingId"),
            // Typed trigger identity (#18): distinct from TargetBindingId —
            // trigger identity and target-binding identity are different
            // semantic facts.
            NamedTypeBinding::string("TriggerKey"),
            NamedTypeBinding::string_enum("MisfirePolicy", &["Skip", "CatchUpWithin"]),
            NamedTypeBinding::string_enum("MissingTargetPolicy", &["MarkMisfired", "Skip"]),
            NamedTypeBinding::string("OccurrenceId"),
            NamedTypeBinding::string_enum("OverlapPolicy", &["AllowConcurrent", "SkipIfRunning"]),
            NamedTypeBinding::string("ScheduleId"),
            NamedTypeBinding::string_enum(
                "ScheduleLifecycleState",
                &["Active", "Paused", "Deleted"],
            ),
            NamedTypeBinding::string_enum("ScheduleEndReason", &["Spent", "Expired"]),
        ],
        vec![],
    )
}

pub fn dsl_occurrence_lifecycle_machine() -> MachineSchema {
    occurrence_lifecycle_schema_metadata()
        .attach_to(occurrence_lifecycle::OccurrenceLifecycleMachineState::schema())
}

pub fn occurrence_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string("ClaimToken"),
            NamedTypeBinding::string("SessionId"),
            // Typed semantic handles (#18): trigger identity, target-binding
            // identity, claim ownership, and delivery correlation are
            // string-backed newtypes, never raw `String`s the machine could
            // confuse with policy keys or free-form detail text.
            NamedTypeBinding::string("TriggerKey"),
            NamedTypeBinding::string("TargetBindingId"),
            NamedTypeBinding::string("ClaimOwner"),
            NamedTypeBinding::string("CorrelationId"),
            // Dogma K8: runtime-outcome receipt key is a typed identity, not
            // a raw String in canonical machine state.
            NamedTypeBinding::string("RuntimeOutcomeKey"),
            NamedTypeBinding::string_enum(
                "DeliveryReceiptStage",
                &[
                    "Planned",
                    "Claimed",
                    "DispatchStarted",
                    "DispatchAccepted",
                    "AwaitingCompletion",
                    "Completed",
                    "Skipped",
                    "Misfired",
                    "Superseded",
                    "DeliveryFailed",
                    "LeaseExpired",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DeliveryCompletionFailureReason",
                &[
                    "CompletionFutureFailed",
                    "RuntimeCompletionChannelClosed",
                    "RuntimeCompletionAuthorityUnavailable",
                    "RuntimeCompletionHandleMissing",
                ],
            ),
            NamedTypeBinding::string_enum(
                "DeliveryAdmissionOutcome",
                &["Accepted", "Deduplicated"],
            ),
            NamedTypeBinding::string_enum(
                "AdmissionEvidence",
                &["Unrecorded", "Started", "Accepted"],
            ),
            NamedTypeBinding::string_enum(
                "DeliveryFailureReason",
                &[
                    "TargetMaterializationFailed",
                    "TargetMissing",
                    "TargetBusy",
                    "RuntimeRejected",
                    "MobRejected",
                    "TransportError",
                    "InternalError",
                    "ScheduleMandateUnavailable",
                ],
            ),
            NamedTypeBinding::string_enum("MisfirePolicy", &["Skip", "CatchUpWithin"]),
            NamedTypeBinding::string_enum("MissingTargetPolicy", &["MarkMisfired", "Skip"]),
            NamedTypeBinding::string_enum(
                "OccurrenceFailureClass",
                &[
                    "TargetMaterializationFailed",
                    "TargetMissing",
                    "TargetBusy",
                    "RuntimeRejected",
                    "MobRejected",
                    "LeaseLost",
                    "TransportError",
                    "InternalError",
                    "ScheduleMandateUnavailable",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OccurrenceTargetProbeOutcome",
                &["Ready", "Busy", "Missing"],
            ),
            NamedTypeBinding::string_enum(
                "ClaimRedelivery",
                &[
                    "Ordinary",
                    "AfterAdmission",
                    "AfterUnprovenDispatch",
                    "BusyLookup",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ClaimedDispatchSchedulePhase",
                &["Active", "Paused", "Deleted"],
            ),
            NamedTypeBinding::string_enum(
                "ClaimedDispatchDisposition",
                &["Frozen", "Supersede", "Ready", "FutureRevision"],
            ),
            NamedTypeBinding::string_enum(
                "CompletionSupersessionDisposition",
                // 0.7.2 D2a: AlreadySuperseded keeps the post-completion
                // classification total when the supersession sweep landed
                // between dispatch and completion.
                &["Supersede", "Proceed", "AlreadySuperseded"],
            ),
            // 0.7.2 D2a: typed class of a delivery resolution that arrived
            // after the occurrence was superseded.
            NamedTypeBinding::string_enum(
                "LateCompletionResolutionClass",
                &[
                    "DeliveryCompleted",
                    "RuntimeCompleted",
                    "RuntimeRejected",
                    "RuntimeTransportError",
                    "RuntimeInternalError",
                    "DeliveryCompletionFailed",
                    "DeliveryFailed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OccurrenceLifecycleInputVariant",
                &[
                    "PlanOccurrence",
                    "SyncTargetSnapshot",
                    "RecordReceipt",
                    "ClassifyDue",
                    "ClassifyOccurrenceTerminality",
                    "ClassifyClaimedDispatchDisposition",
                    "ClassifyCompletionSupersession",
                    "Claim",
                    "DispatchStarted",
                    "DispatchAccepted",
                    "AwaitCompletion",
                    "Complete",
                    "ResolveRuntimeCompletion",
                    "ResolveDeliveryCompletionFailure",
                    "ResolveDeliveryFailure",
                    "ResolveTargetProbe",
                    "ResolveDueMisfire",
                    "Supersede",
                    "RenewLease",
                    "LeaseExpired",
                    "ReleaseLeaseForPausedSchedule",
                    "ClassifyTransitionFailure",
                    "ClassifyStaleCompletionArrival",
                    "ResolveReclaimExhausted",
                    "ResolveUnprovenLateNotAdmitted",
                    "ReleaseClaimBeforeDispatch",
                    "SupersedeByLaterDue",
                    "PlanStandsFor",
                    "RecordReplacedDueTimes",
                    "ResolveCondition",
                    "ClassifyDeferredRedrive",
                    "ResolveResidentSession",
                    "ResolveBusyNotAdmitted",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OccurrenceTransitionFailureClassKind",
                &[
                    "PlanRejected",
                    "TargetSyncRejected",
                    "ReceiptRecordRejected",
                    "DueClassificationRejected",
                    "ClaimedDispatchClassificationRejected",
                    "CompletionSupersessionClassificationRejected",
                    "ClaimRejected",
                    "NotPendingForClaim",
                    "NotClaimed",
                    "NotDispatching",
                    "NotLeaseHolding",
                    "NotLiveForTerminal",
                    "StaleCompletionArrivalClassificationRejected",
                ],
            ),
            NamedTypeBinding::string_enum(
                "OccurrenceTransitionFailureRefusalKind",
                &["NoMatchingTransition", "GuardRejected"],
            ),
            NamedTypeBinding::string_enum(
                "RuntimeCompletionOutcome",
                &[
                    "Completed",
                    "CallbackPending",
                    "Cancelled",
                    "Abandoned",
                    "FinalizationFailed",
                    "RuntimeTerminated",
                ],
            ),
            NamedTypeBinding::string("OccurrenceId"),
            NamedTypeBinding::string_enum("OverlapPolicy", &["AllowConcurrent", "SkipIfRunning"]),
            NamedTypeBinding::string_enum(
                "OccurrenceLifecycleState",
                &[
                    "Pending",
                    "Claimed",
                    "Dispatching",
                    "AwaitingCompletion",
                    "Completed",
                    "Skipped",
                    "Misfired",
                    "Superseded",
                    "DeliveryFailed",
                ],
            ),
            NamedTypeBinding::string("ScheduleId"),
        ],
        vec![],
    )
    .with_ci_step_limit(3)
    // The CI profile gives the occurrence id one value, the occurrence's
    // own, and a later due occurrence is another occurrence: without a
    // second id for the input that names it, the latest-wins supersede of a
    // pending occurrence cannot fire in the CI sweep.
    .with_input_field_domain(
        input_variant_id("SupersedeByLaterDue"),
        crate::identity::FieldId::from_trusted_catalog_literal("later_occurrence_id"),
        crate::InputFieldDomainKind::CiSamples(vec![crate::TlcValue::String(
            "occurrence-1".into(),
        )]),
    )
}

pub fn dsl_workgraph_lifecycle_machine() -> MachineSchema {
    workgraph_lifecycle_schema_metadata()
        .with_state_bound_input_field(
            crate::identity::FieldId::from_trusted_catalog_literal("expected_revision"),
            crate::identity::FieldId::from_trusted_catalog_literal("revision"),
        )
        .attach_to(workgraph_lifecycle::WorkGraphLifecycleMachineState::schema())
}

pub fn dsl_file_upload_lifecycle_machine() -> MachineSchema {
    file_upload_lifecycle_schema_metadata()
        .attach_to(file_upload_lifecycle::FileUploadLifecycleMachineState::schema())
}

pub fn dsl_file_upload_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_file_upload_lifecycle_machine(),
        FILE_UPLOAD_LIFECYCLE_PRODUCTION_RUST_CRATE,
        FILE_UPLOAD_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

pub fn file_upload_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![NamedTypeBinding::string_enum(
            "UploadPhase",
            &[
                "New",
                "Staging",
                "Verifying",
                "Committed",
                "Cancelled",
                "Expired",
                "Deleted",
            ],
        )],
        vec![],
    )
    // The longest shortest path to an arm is reserve, verify, publish,
    // delete, replay reservation. Check every arm, including every replay.
    .with_tlc_model(crate::MachineTlcModel {
        ci: crate::MachineTlcProfile {
            named_values: Default::default(),
        },
        deep: crate::MachineTlcProfile {
            named_values: Default::default(),
        },
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 5,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    })
}

pub fn dsl_work_item_admission_machine() -> MachineSchema {
    work_item_admission_schema_metadata()
        .attach_to(work_item_admission::WorkItemAdmissionMachineState::schema())
}

pub fn dsl_work_item_admission_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_work_item_admission_machine(),
        WORK_ITEM_ADMISSION_PRODUCTION_RUST_CRATE,
        WORK_ITEM_ADMISSION_PRODUCTION_RUST_MODULE,
    )
}

pub fn work_item_admission_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "WorkItemAdmissionPhase",
                &["Absent", "Unkeyed", "Admitted"],
            ),
            NamedTypeBinding::string("WorkAdmissionKeyRef"),
            NamedTypeBinding::string("WorkAdmissionDigestRef"),
            NamedTypeBinding::string_enum(
                "WorkAdmissionReplayKind",
                &["KeyMismatch", "Replayed", "Conflict"],
            ),
        ],
        vec![],
    )
}

pub fn dsl_work_attention_lifecycle_machine() -> MachineSchema {
    work_attention_lifecycle_schema_metadata()
        .with_state_bound_input_field(
            crate::identity::FieldId::from_trusted_catalog_literal("expected_revision"),
            crate::identity::FieldId::from_trusted_catalog_literal("revision"),
        )
        .attach_to(work_attention_lifecycle::WorkAttentionLifecycleMachineState::schema())
}

pub fn dsl_forked_participant_lifecycle_machine() -> MachineSchema {
    forked_participant_lifecycle_schema_metadata()
        .attach_to(forked_participant_lifecycle::ForkedParticipantLifecycleMachineState::schema())
}

pub fn dsl_forked_participant_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_forked_participant_lifecycle_machine(),
        FORKED_PARTICIPANT_LIFECYCLE_PRODUCTION_RUST_CRATE,
        FORKED_PARTICIPANT_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the forked-participant capability record machine.
///
/// Every `Enum<..>` the machine names — its phase enum plus the typed
/// rejection/denial/ignore reason vocabularies — is bound here; the schema
/// validator rejects any unbound named type.
pub fn forked_participant_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "ForkedParticipantLifecycleState",
                &[
                    "Empty",
                    "Reserved",
                    "ActivationFailed",
                    "Active",
                    "Attached",
                    "RevocationPendingAttached",
                    "ExpiryPendingAttached",
                    "Revoked",
                    "Expired",
                    "Exhausted",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ForkedParticipantCleanupState",
                &["NotRequired", "Deferred", "Pending", "Complete"],
            ),
            NamedTypeBinding::string_enum(
                "ForkedParticipantReservationRejection",
                &[
                    "MalformedRequest",
                    "FingerprintConflict",
                    "AlreadyProvisioned",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ForkedParticipantActivationRejection",
                &[
                    "NotReserved",
                    "FingerprintMismatch",
                    "MalformedActivation",
                    "ActivationConflict",
                    "CapabilityTerminal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ForkedParticipantAttachDenial",
                &[
                    "AuthenticationInvalid",
                    "NotActive",
                    "MalformedAttachment",
                    "Busy",
                    "AttachmentAlreadyReleased",
                    "Expired",
                    "Revoked",
                    "Exhausted",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ForkedParticipantReleaseRejection",
                &["NoActiveAttachment", "AttachmentMismatch"],
            ),
            NamedTypeBinding::string_enum(
                "ForkedParticipantRevocationDenial",
                &["AuthenticationInvalid", "NotProvisioned", "AlreadyTerminal"],
            ),
            NamedTypeBinding::string_enum(
                "ForkedParticipantExpiryIgnore",
                &[
                    "NotExpired",
                    "NotProvisioned",
                    "AlreadyRecorded",
                    "Terminal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ForkedParticipantCleanupRejection",
                &["NotTerminal", "AttachmentOutstanding", "NoCleanupDebt"],
            ),
        ],
        vec![],
    )
}

pub fn dsl_temporary_council_lifecycle_machine() -> MachineSchema {
    temporary_council_lifecycle_schema_metadata()
        .attach_to(temporary_council_lifecycle::TemporaryCouncilLifecycleMachineState::schema())
}

pub fn dsl_mob_store_restore_lifecycle_machine() -> MachineSchema {
    mob_store_restore_lifecycle_schema_metadata()
        .attach_to(mob_store_restore_lifecycle::MobStoreRestoreLifecycleMachineState::schema())
}

pub fn dsl_host_store_writer_fence_machine() -> MachineSchema {
    host_store_writer_fence_schema_metadata()
        .attach_to(host_store_writer_fence::HostStoreWriterFenceMachineState::schema())
}

pub fn dsl_host_store_writer_fence_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_host_store_writer_fence_machine(),
        HOST_STORE_WRITER_FENCE_PRODUCTION_RUST_CRATE,
        HOST_STORE_WRITER_FENCE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the writer fence of one host store realm.
pub fn host_store_writer_fence_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "HostStoreWriterFencePhase",
                &[
                    "Unopened",
                    "Live",
                    "Stopped",
                    "Acquiring",
                    "Proving",
                    "Resuming",
                    "WaitingOut",
                    "Lost",
                ],
            ),
            NamedTypeBinding::string_enum("WriterFenceAcquireStep", &["Exclusive", "TakeoverOwn"]),
            NamedTypeBinding::string_enum(
                "WriterFenceAcquireOutcome",
                &["Granted", "Held", "Failed", "TimedOut"],
            ),
            NamedTypeBinding::string_enum(
                "WriterFenceRenewOutcome",
                &["Renewed", "FencedOut", "Failed", "TimedOut"],
            ),
            NamedTypeBinding::string_enum(
                "WriterFenceListingOutcome",
                &["Clean", "ForeignBatch", "Failed"],
            ),
            NamedTypeBinding::string_enum(
                "WriterFenceStopCause",
                &[
                    "RenewFailed",
                    "RenewTimedOut",
                    "WindowClosed",
                    "WindowClosedBeforeRenew",
                    "ReacquireFailed",
                    "ReacquireTimedOut",
                    "ListingFailed",
                    "ResumeRenewFailed",
                    "ResumeRenewTimedOut",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WriterFenceLostCause",
                &[
                    "FencedOutRenew",
                    "FencedOutCommit",
                    "HeldByAnother",
                    "HolderRenewed",
                    "ForeignBatch",
                    "FencedOutAfterReacquire",
                    "TokenOrder",
                    "AdapterRule",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WriterFenceRefusal",
                &[
                    "NotOpened",
                    "AlreadyOpened",
                    "AlreadyLive",
                    "AttemptInFlight",
                    "WaitingOutHolder",
                    "NotWaitingOut",
                    "NotAcquiring",
                    "NotProving",
                    "NoRenewInFlight",
                    "Lost",
                    "OpenListingFailed",
                    "Quarantined",
                    "Poisoned",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ScopePoisonCause",
                &[
                    "PlanFailed",
                    "Unsettled",
                    "Refused",
                    "Dropped",
                    "PrepareFailed",
                    "ImportFailed",
                    "StrayTouch",
                    "Adapter",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ScopeRecoveryRefusal",
                &[
                    "NotOpened",
                    "Lost",
                    "WriterNotLive",
                    "Quarantined",
                    "NotPoisoned",
                    "NeverLifted",
                    "TokenNotAbove",
                ],
            ),
        ],
        vec![],
    )
    // A recovery is the eighth input at the earliest: an open, a stop, a
    // re-acquire begun and granted, a poison under the token still held, a
    // clean listing, the resume's renew, and the request. With the default
    // of six steps the generated sweep never takes the recovering arm.
    .with_ci_step_limit(8)
}

pub fn dsl_mob_hosted_set_lifecycle_machine() -> MachineSchema {
    mob_hosted_set_lifecycle_schema_metadata()
        .attach_to(mob_hosted_set_lifecycle::MobHostedSetLifecycleMachineState::schema())
}

pub fn dsl_mob_hosted_set_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_mob_hosted_set_lifecycle_machine(),
        MOB_HOSTED_SET_LIFECYCLE_PRODUCTION_RUST_CRATE,
        MOB_HOSTED_SET_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the machine of a host's mob set as a whole.
pub fn mob_hosted_set_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "MobHostedSetLifecyclePhase",
                &["Unrestored", "Attempted", "Restored"],
            ),
            NamedTypeBinding::string_enum(
                "MobHostedSetRefusal",
                &[
                    "PassAlreadyBegun",
                    "NoCensusOwed",
                    "AlreadyRestored",
                    "NoPassBegun",
                    "AlreadyComplete",
                ],
            ),
        ],
        vec![],
    )
}

/// Canonical WorkOrderLifecycleMachine: one work order's offer, decision,
/// closure, hand-over, expiry, lapse and sever, and how a read classifies it.
/// Record-scoped, clock-free and host-free.
pub fn dsl_work_order_lifecycle_machine() -> MachineSchema {
    work_order_lifecycle_schema_metadata()
        .attach_to(work_order_lifecycle::WorkOrderLifecycleMachineState::schema())
}

pub fn dsl_work_order_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_work_order_lifecycle_machine(),
        WORK_ORDER_LIFECYCLE_PRODUCTION_RUST_CRATE,
        WORK_ORDER_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the work order record machine: its phase, the
/// raw-fact vocabularies its inputs carry and the typed vocabularies of its
/// answers.
pub fn work_order_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    let mut metadata = machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "WorkOrderLifecyclePhase",
                &[
                    "Absent",
                    "Offered",
                    "Accepted",
                    "Declined",
                    "Withdrawn",
                    "Superseded",
                    "Expired",
                    "Closed",
                    "Lapsed",
                    "Severed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderActorRelation",
                &["Unbound", "Offerer", "Acceptor", "Neither"],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderPartyKind",
                &["Principal", "Member", "Counterpart"],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderStandingAnswer",
                &["NotAsked", "NoAnswer", "Pinned", "Other"],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderAcceptorAnswer",
                &["NotAsked", "Absent", "Present"],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderApplyAnswer",
                &[
                    "NotAsked",
                    "NotDeclared",
                    "NotApplied",
                    "AppliedToAnsweredSeat",
                    "AppliedToAnotherSeat",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderSeatEndAnswer",
                &["NotAsked", "Stands", "Ended", "CannotTell"],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderSubjectItem",
                &["NotRead", "Ended", "InProgress", "NotInProgress"],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderSubjectClaim",
                &["NoClaim", "Holder", "Another"],
            ),
            NamedTypeBinding::string_enum("WorkOrderOfferedSubject", &["Proposed", "Existing"]),
            NamedTypeBinding::string_enum(
                "WorkOrderCloseKind",
                &["Completed", "Failed", "Cancelled"],
            ),
            NamedTypeBinding::string_enum("WorkOrderItemPreconditions", &["NotAsked", "Hold"]),
            NamedTypeBinding::string_enum(
                "WorkOrderStepKind",
                &["Offer", "Decision", "Closure", "TakeBack"],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderLapseKind",
                &["HolderClaimEnded", "ItemEndedOutsideOrder"],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderStandingKind",
                &[
                    "Current",
                    "OfferExpiredUnobserved",
                    "HolderLapsedUnobserved",
                    "ItemEndedUnobserved",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderLifecycleRefusal",
                &[
                    "ActorRequired",
                    "NotIntendedAcceptor",
                    "NotOfferer",
                    "StaleOrderVersion",
                    "OrderStateMismatch",
                    "OfferExpired",
                    "AuthorityNotLive",
                    "AuthorityFenceUnsupported",
                    "CounterpartDecides",
                    "OrderNotFound",
                    "CustodyStaysLocal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderLifecycleInvalid",
                &[
                    "OffererIsAcceptor",
                    "OfferTimeAlreadyOut",
                    "OrderAlreadyOffered",
                    "OfferStillStands",
                    "HolderStillHolds",
                    "SuccessorNotOfferedByHolder",
                    "NoPartyOfThisGraph",
                    "NotTheHostsWithdrawal",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderFactsNeeded",
                &[
                    "OffererStanding",
                    "AcceptorAnswers",
                    "AcceptorStanding",
                    "OffererStandingAtAccept",
                    "SubjectHold",
                    "HolderSeatEnd",
                    "AskerStanding",
                    "ItemPreconditions",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkOrderSeverCauseKind",
                &[
                    "ExchangeWithdrawn",
                    "PartySeatEnded",
                    "ExchangeProtocolClosed",
                ],
            ),
        ],
        vec![],
    )
    .with_tlc_model(work_order_lifecycle_tlc_model());
    // An order's version runs from 1 (offered) to 3 (ended after its
    // acceptance), or to 4 where the offerer first asked to take the offer
    // back (that request is a version of its own), and an input of a party
    // states the version it read. The default unsigned domain stops at 2,
    // so the versions 3 and 4 are added: every input then meets its own
    // version and another one in every phase.
    for input in ["Accept", "Decline", "Withdraw", "Close", "Sever"] {
        metadata = metadata.with_input_field_domain(
            input_variant_id(input),
            crate::identity::FieldId::from_trusted_catalog_literal("expected_version"),
            crate::InputFieldDomainKind::AdditionalValues([3, 4].into_iter().collect()),
        );
    }
    // The subject's revision is read by no guard and held in no state: it
    // only passes into the item acts a move names. The CI sweep keeps one
    // value of it; the Deep profile and every composition explore `0..2`
    // with it.
    for input in ["Accept", "Close", "Sever"] {
        metadata = metadata.with_input_field_domain(
            input_variant_id(input),
            crate::identity::FieldId::from_trusted_catalog_literal("subject_revision"),
            crate::InputFieldDomainKind::CiValues(std::iter::once(1).collect()),
        );
    }
    // The generated CI model draws every value of every raw fact freely, so
    // each value multiplies the transitions enumerated per state. The CI
    // sweep therefore samples the facts below: for each, the value it
    // leaves out reaches only what a kept value reaches, by guards that do
    // not tell the two apart. The Deep profile and every composition keep
    // the whole domains, the kernel's tests take every value of every fact
    // in every admitted state, and the hand-written audit draws its own
    // facts.
    let named = |values: &[&str]| {
        crate::InputFieldDomainKind::CiSamples(
            values
                .iter()
                .map(|value| crate::TlcValue::String((*value).to_owned()))
                .collect(),
        )
    };
    // A claim is the holder's or it is not: no claim and another owner's
    // claim are one case to every guard.
    for input in ["Close", "Lapse", "Sever", "ClassifyStanding"] {
        metadata = metadata.with_input_field_domain(
            input_variant_id(input),
            crate::identity::FieldId::from_trusted_catalog_literal("subject_claim"),
            named(&["Holder", "Another"]),
        );
    }
    // A standing is not asked, the pinned one, or not the pinned one: a
    // host with no answer and a host with another answer are one case to
    // every guard.
    for (input, field) in [
        ("Offer", "offerer_standing"),
        ("Accept", "acceptor_standing"),
        ("Accept", "offerer_standing"),
        ("Close", "holder_standing"),
        ("Sever", "asker_standing"),
    ] {
        metadata = metadata.with_input_field_domain(
            input_variant_id(input),
            crate::identity::FieldId::from_trusted_catalog_literal(field),
            named(&["NotAsked", "Pinned", "Other"]),
        );
    }
    // The asker of a sever is a principal or it stands on a host answer: a
    // member and the other side of an exchange are one case to every guard.
    metadata = metadata.with_input_field_domain(
        input_variant_id("Sever"),
        crate::identity::FieldId::from_trusted_catalog_literal("actor_kind"),
        named(&["Principal", "Member"]),
    );
    metadata
}

/// The work order machine's explicit TLC model. Every clock reading and
/// stated instant ranges over `0..2`, which puts an offer's stated time and
/// a claim's lease before, at and after the reading they are compared with;
/// an expected version ranges over `0..4` (see the metadata). The machine
/// names no opaque key. The deepest arm takes four steps (offer, a request
/// to take the offer back, accept, then a closure, lapse or sever) and a
/// fifth meets the ended order, so the CI run requires every arm, each
/// refusal of each ended phase included, to generate a state within five
/// steps.
fn work_order_lifecycle_tlc_model() -> crate::MachineTlcModel {
    let no_named_values = || crate::MachineTlcProfile {
        named_values: std::collections::BTreeMap::new(),
    };
    crate::MachineTlcModel {
        ci: no_named_values(),
        deep: no_named_values(),
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 5,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    }
}

/// Canonical WorkRulingLifecycleMachine: one proposal of the responsibility
/// register and the ruling on it. Record-scoped, host-free and store-free.
pub fn dsl_work_ruling_lifecycle_machine() -> MachineSchema {
    work_ruling_lifecycle_schema_metadata()
        .attach_to(work_ruling_lifecycle::WorkRulingLifecycleMachineState::schema())
}

pub fn dsl_work_ruling_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_work_ruling_lifecycle_machine(),
        WORK_RULING_LIFECYCLE_PRODUCTION_RUST_CRATE,
        WORK_RULING_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the proposal and ruling record machine: its
/// phase, the raw-fact vocabularies its inputs carry and the typed
/// vocabularies of its answers.
pub fn work_ruling_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "WorkRulingLifecyclePhase",
                &[
                    "Absent",
                    "Proposed",
                    "Ruled",
                    "Superseded",
                    "Revoked",
                    "Spent",
                    "Deleted",
                ],
            ),
            NamedTypeBinding::string_enum("WorkRulingWithdrawal", &["Revoke", "Spend", "Delete"]),
            NamedTypeBinding::string_enum(
                "WorkRulingActorRelation",
                &[
                    "Unbound",
                    "Responsible",
                    "Decider",
                    "Consulted",
                    "Informed",
                    "Neither",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkRulingReplaced",
                &["Nothing", "Operative", "NotOperative"],
            ),
            NamedTypeBinding::string_enum(
                "WorkRulingGrantAnswer",
                &["NotAsked", "Granted", "NotGranted", "NotKnown"],
            ),
            NamedTypeBinding::string_enum(
                "WorkRulingLifecycleRefusal",
                &[
                    "ActorRequired",
                    "ResponsibilityNotFound",
                    "NotTheDecider",
                    "StaleRegisterVersion",
                    "ProposalNotFound",
                    "ProposalNotOpen",
                    "OutsideDeciderScope",
                    "WorkNotUnderResponsibility",
                    "RulingNotOperative",
                    "AuthorityNotLive",
                    "AuthorityNotKnown",
                    "ReplacementTooNarrow",
                ],
            ),
            NamedTypeBinding::string_enum("WorkRulingLifecycleInvalid", &["ProposalAlreadyMade"]),
            NamedTypeBinding::string_enum("WorkRulingFactsNeeded", &["DecisionGrant"]),
        ],
        vec![],
    )
    .with_tlc_model(work_ruling_lifecycle_tlc_model())
}

/// The proposal and ruling machine's explicit TLC model. The two versions
/// an input states (the one it was made on and the responsibility's) range
/// over the default `0..2`, so every input meets its own version and
/// another one in every phase. The machine names no opaque key. The deepest
/// path takes four steps (propose, rule, revoke, delete). Each arm,
/// including each refusal of a deleted record, is reachable within four
/// steps because a ruling may also be deleted directly.
fn work_ruling_lifecycle_tlc_model() -> crate::MachineTlcModel {
    let no_named_values = || crate::MachineTlcProfile {
        named_values: std::collections::BTreeMap::new(),
    };
    crate::MachineTlcModel {
        ci: no_named_values(),
        deep: no_named_values(),
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 4,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    }
}

/// Canonical WorkResponsibilityLifecycleMachine: one responsibility of the
/// responsibility register. Record-scoped, host-free and store-free.
pub fn dsl_work_responsibility_lifecycle_machine() -> MachineSchema {
    work_responsibility_lifecycle_schema_metadata()
        .attach_to(work_responsibility_lifecycle::WorkResponsibilityLifecycleMachineState::schema())
}

pub fn dsl_work_responsibility_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_work_responsibility_lifecycle_machine(),
        WORK_RESPONSIBILITY_LIFECYCLE_PRODUCTION_RUST_CRATE,
        WORK_RESPONSIBILITY_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the responsibility record machine: its phase,
/// the raw-fact vocabularies its inputs carry and the typed vocabularies of
/// its answers.
pub fn work_responsibility_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    let asked = |name: &str, answers: [&str; 3]| {
        NamedTypeBinding::string_enum(name, &["NotAsked", answers[0], answers[1], answers[2]])
    };
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum("WorkResponsibilityLifecyclePhase", &["Absent", "Held"]),
            NamedTypeBinding::string_enum(
                "WorkResponsibilityActorRelation",
                &["Unbound", "Responsible", "Participant", "Neither"],
            ),
            NamedTypeBinding::string_enum(
                "WorkResponsibilityPartyKind",
                &["Principal", "Member", "Counterpart"],
            ),
            asked(
                "WorkResponsibilitySeatAnswer",
                ["Seated", "NotSeated", "NotKnown"],
            ),
            asked(
                "WorkResponsibilityStandingAnswer",
                ["Current", "NotCurrent", "NotKnown"],
            ),
            asked(
                "WorkResponsibilityGrantAnswer",
                ["Granted", "NotGranted", "NotKnown"],
            ),
            NamedTypeBinding::string_enum(
                "WorkResponsibilitySuccessionAnswer",
                &["NotAsked", "Succeeds", "DoesNotSucceed", "NotKnown", "Used"],
            ),
            NamedTypeBinding::string_enum(
                "WorkResponsibilitySuccessionUse",
                &["NotAsked", "Written", "Refused", "NotServed", "NotKnown"],
            ),
            NamedTypeBinding::string_enum(
                "WorkResponsibilityLifecycleRefusal",
                &[
                    "ActorRequired",
                    "ResponsibilityNotFound",
                    "ResponsibilityExists",
                    "WorkNotHeld",
                    "NotAChild",
                    "NotResponsible",
                    "ParticipantNotSeated",
                    "ParticipantExists",
                    "StaleRegisterVersion",
                    "NotTheSuccessor",
                    "AuthorityNotLive",
                    "AuthorityNotKnown",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkResponsibilityLifecycleInvalid",
                &["PartyOfAnotherGraph", "NoResponsibilityToAdvance"],
            ),
            NamedTypeBinding::string_enum(
                "WorkResponsibilityFactsNeeded",
                &[
                    "PartySeat",
                    "DecisionGrant",
                    "Succession",
                    "SuccessionUse",
                    "ActorSeat",
                ],
            ),
        ],
        vec![],
    )
    .with_tlc_model(work_responsibility_lifecycle_tlc_model())
}

/// The responsibility machine's explicit TLC model. The version an input
/// states ranges over the default `0..2` and the record's own version is 1
/// after its opening and one more at every move, so within the bound an
/// input meets its own version and another one. The machine names no opaque
/// key. Every arm is one step behind the opening at most, so the CI run
/// requires every arm to generate a state within three steps.
fn work_responsibility_lifecycle_tlc_model() -> crate::MachineTlcModel {
    let no_named_values = || crate::MachineTlcProfile {
        named_values: std::collections::BTreeMap::new(),
    };
    crate::MachineTlcModel {
        ci: no_named_values(),
        deep: no_named_values(),
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 3,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    }
}

/// Canonical WorkExchangeLifecycleMachine: the applied work order exchange
/// declaration of one host realm. Realm-scoped, host-free and store-free.
pub fn dsl_work_exchange_lifecycle_machine() -> MachineSchema {
    work_exchange_lifecycle_schema_metadata()
        .attach_to(work_exchange_lifecycle::WorkExchangeLifecycleMachineState::schema())
}

pub fn dsl_work_exchange_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_work_exchange_lifecycle_machine(),
        WORK_EXCHANGE_LIFECYCLE_PRODUCTION_RUST_CRATE,
        WORK_EXCHANGE_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the exchange declaration machine: its phase, the
/// raw-fact vocabularies its inputs carry and the typed vocabularies of its
/// answers. Rows, pairs, mobs, members and seats are references: plain
/// text the machine compares and reads nothing out of.
pub fn work_exchange_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "WorkExchangeLifecyclePhase",
                &[
                    "Closed",
                    "Candidate",
                    "Refused",
                    "Idle",
                    "Reading",
                    "Declaring",
                    "Marked",
                    "Unresolved",
                    "Settling",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkExchangeRecordReading",
                &["NotRead", "Read", "Unreadable"],
            ),
            NamedTypeBinding::string_enum(
                "WorkExchangeLaunchStanding",
                &[
                    "Absent",
                    "Applied",
                    "SameAsApplied",
                    "OlderThanApplied",
                    "ConflictsWithApplied",
                    "TooManyWithdrawn",
                    "NotAppliedByACandidate",
                    "NotApplied",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkExchangeLaunchRefusal",
                &["RouteNotServed", "NotRecorded", "OutcomeNotKnown"],
            ),
            NamedTypeBinding::string_enum(
                "WorkExchangeOfferers",
                &["Members", "EveryMember", "ThePair"],
            ),
            NamedTypeBinding::string_enum(
                "WorkExchangeRoute",
                &["SameHost", "ToGateway", "FromGateway"],
            ),
            NamedTypeBinding::string_enum("WorkExchangeRowStanding", &["InForce", "Withdrawn"]),
            NamedTypeBinding::string_enum(
                "WorkExchangeGraphReading",
                &["HoldsOpen", "Clear", "GoneWithItsMob"],
            ),
            NamedTypeBinding::string_enum(
                "WorkExchangeUsage",
                &["Offers", "CarriedBack", "CarriedIn", "Holds"],
            ),
            NamedTypeBinding::string_enum(
                "WorkExchangeDeclarationVerdict",
                &["Conflict", "Unchanged", "Step", "TooManyWithdrawn"],
            ),
            NamedTypeBinding::string_enum("WorkExchangeApplyOutcome", &["Unchanged", "Applied"]),
            NamedTypeBinding::string_enum(
                "WorkExchangeWriteEnd",
                &["OutcomeNotKnown", "NotWritten"],
            ),
            NamedTypeBinding::string_enum(
                "WorkExchangeLifecycleRefusal",
                &[
                    "NotOpen",
                    "CandidateLaunch",
                    "RecordsKeepNothing",
                    "Unreadable",
                    "RouteNotServed",
                    "Rollback",
                    "Conflict",
                    "TooManyWithdrawn",
                    "NoSuchWithdrawnRow",
                    "HoldsOpenHalf",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkExchangeLifecycleInvalid",
                &[
                    "OutOfOrder",
                    "AlreadyOpened",
                    "RecordNotRead",
                    "NoRevision",
                    "LaunchAlreadyTaken",
                    "PairDeclaredTwice",
                    "RowReference",
                    "NotAStep",
                    "NotUnchanged",
                ],
            ),
        ],
        vec![],
    )
    .with_tlc_model(work_exchange_lifecycle_tlc_model())
}

/// The exchange declaration machine's explicit TLC model.
///
/// Every reference of the machine (a row, a pair id, a mob, a member, a
/// seat) is plain text it compares and reads nothing out of, and the CI
/// profile draws ONE value for plain text. So the CI profile explores one
/// row of one pair, between a mob and itself, with one member. A number
/// an input states by itself (a generation, a withdrawal, the revision a
/// read ends at or a declaration is of, the limit of withdrawn rows)
/// ranges over 0, 1 and 2 in both profiles: that is the generator's
/// domain for a plain unsigned field, and no field of this machine narrows
/// it. The number 1 alone is drawn only inside a composite value (the
/// numbers of the loads a pin or a written apply carries). Every flag and
/// every named fact of an input ranges over its whole vocabulary. A set
/// and a map hold one member.
///
/// THE STEP LIMIT is 7: the least at which every phase has taken an input.
/// The latest phase to be entered is the one after a write with no known
/// outcome, entered by the sixth input (open, begin a read, end it, begin
/// an apply of a higher revision, mark, an end with no known outcome). A
/// depth below is the number of inputs up to and including the arm's own.
/// Nothing measured the size of this sweep; with every plain number over
/// three values it is larger than the one value of each reference
/// suggests, and the first generation run measures it.
///
/// THE ARM-BY-ARM READ (392 expanded arms). One value for every reference
/// reaches 323 of them
/// within the step limit: every arm of the open, the read, the settle, the
/// loads of a mob and the ends of a write; every arm of a declaration but
/// four; each refusal by the order of inputs in each phase; and 83 of the
/// 148 arms of the seven questions that change nothing. A withdrawn row is
/// adopted with a withdrawal at 2; a rollback and an older launch are of 1
/// under a table at 2; a stale reference is a row declared with another
/// authority under the one reference; a kept row is declared with the
/// authority the table holds.
///
/// 69 arms are reached by no run of the CI profile. Each is named here, in
/// three classes. The audit with a populated domain (its content is written
/// out in the head of the machine's DSL file) keeps the set of the arms
/// that fired, and for every arm of the first two classes one of its
/// witnesses requires that the arm fired.
///
/// CLASS ONE, 18 arms that compare two DIFFERENT references:
///
/// - `DeclareRowAgainstAnotherRow`: the pair's row in force is another row
///   than the one the declaration names. Two row references. Witness:
///   `AuditWitnessDeclaredAgainstAnotherRow`.
/// - `JudgeTooManyWithdrawn`, `MarkApplyOverTheLimit`,
///   `LaunchTooManyWithdrawn`: a new row is staged beside a withdrawn row
///   or a row the declaration does not keep. Two row references. Witness:
///   `AuditWitnessOverTheLimit`.
/// - `ClassifyUseAdmitted` in each of its five phases, and
///   `ClassifyUseUndecided` in `Marked` and `Unresolved`: a row admits a
///   use only between two different mobs. Two mobs (and in `Settling` a
///   second row). Witnesses: `AuditWitnessUseAdmitted`,
///   `AuditWitnessUseUndecided`.
/// - `ClassifyOfferMayBeNamedMarked`: the member is newly named while its
///   own mob is not among the mobs of the write under way. Two mobs.
///   Witness: `AuditWitnessOfferMayBeNamedInAnotherMob`.
/// - In `Settling`, `ClassifyRowInForce`, `ClassifyUseNotAdmitted`,
///   `ClassifyOfferApplied`, `ClassifyOfferPinnedUnderAnotherTable`,
///   `ClassifyOfferNotApplied` and `ClassifySeverMustNotBeAsked`: a settle
///   is of a withdrawn row, and each of these answers is of another row
///   than the one being settled. Two row references. Witness:
///   `AuditWitnessSettlingBesideAnotherRow`.
///
/// CLASS TWO, 33 arms deeper than the step limit, all of them answers of
/// the questions that change nothing (each line gives the depths):
///
/// - Over a table this run declared, during a later change:
///   `ClassifyTableDeclared`, `ClassifyLaunchStands`,
///   `ClassifyRowNotInForce` and `ClassifyUseOfNoRowInForce`, each in
///   `Marked` (8), `Settling` (8) and `Unresolved` (9). Witness:
///   `AuditWitnessDeclaredTableUnderAChange`.
/// - Of a row in force of a table this run declared: `ClassifyRowInForce`
///   in `Idle` (8), `Declaring` (9), `Marked` (11) and `Unresolved` (12),
///   and `ClassifyUseNotAdmitted` in `Idle` (8), `Declaring` (9), `Marked`
///   (10) and `Unresolved` (11). Witness:
///   `AuditWitnessRowInForceOfADeclaredTable`.
/// - `ClassifyRowPending` in `Marked` (10) and `Unresolved` (11). Witness:
///   `AuditWitnessRowPending`.
/// - `ClassifyOfferApplied` in `Idle` (8), `Declaring` (9), `Marked` (10)
///   and `Unresolved` (11). Witness: `AuditWitnessOfferApplied`.
/// - `ClassifyOfferPinnedUnderAnotherTable` in `Idle` (11), `Declaring`
///   (12), `Marked` (13) and `Unresolved` (14): a seat pinned at one
///   revision, then the record read again at another. Witness:
///   `AuditWitnessPinnedUnderAnotherTable`.
/// - In `Unresolved` (8): `ClassifyOfferMayBeNamed`,
///   `ClassifyOfferNotApplied` and `ClassifySeverMayBeAsked`. Witness:
///   `AuditWitnessAnswersAfterAnUnknownEnd`.
///
/// CLASS THREE, 18 arms that NO run reaches, with any values. They are the
/// arms that keep a question's answers whole in every phase where the fact
/// they read cannot stand in that phase. No witness can reach them; each is
/// held by a generated invariant that says why, which the CI run checks,
/// and the audit requires that none of them fired:
///
/// - `ClassifyOfferOverNoTable` in `Declaring`, `Marked`, `Unresolved` and
///   `Settling`: a change is begun only over a record that was read.
///   Generated invariant: `a_change_stands_on_a_read_record`.
/// - `ClassifyChangeRecordsKeepNothingUnresolved`: an apply is begun only
///   where the records keep the document. Generated invariant:
///   `an_apply_is_of_records_that_keep_it`.
/// - `ClassifyRowPending` and `ClassifyUseUndecided` in `Idle`, `Declaring`
///   and `Settling`; `ClassifyOfferMayBeNamed` in the same three; and
///   `ClassifyOfferNotKnown` in `Idle`, `Declaring`, `Unresolved` and
///   `Settling`: a row is marked and a member newly named only from a mark
///   until the record is read again, and a whole mob is "not known" only
///   while that write is under way. Generated invariant:
///   `rows_are_marked_only_by_an_apply`.
///
/// 323 and 69 sum to 392. So the CI run does not require every arm to
/// generate a state: it would fail on those 69 by construction. The
/// requirement they leave is the audit's, by name, and the audit's runner
/// pins the count of the arms the CI run reached (323, as the first
/// generation run measures it) and is red on a lower one, so that no
/// reached arm falls silent behind the flag. If the first generation
/// run shows that the sweep to 7 does not fit its lane, the step limit
/// comes down and every arm deeper than it joins class two with a witness.
/// The arms first reached by the seventh input are the arms of the phase
/// `Unresolved` that are not named above, `ClassifyOfferNotKnownMarked`,
/// `ClassifyOfferNotAppliedMarked`, `ClassifySeverMayBeAskedMarked`, and in
/// `Declaring` `ClassifyRowNotInForce`, `ClassifyUseOfNoRowInForce`,
/// `ClassifyTableDeclared` and `ClassifyLaunchStands`.
///
/// THE DEEP PROFILE. The lane requires every arm to generate a state in a
/// machine's Deep profile whatever this model's flag says
/// (`machine_requires_transition_coverage` in the lane's runner), and Deep
/// is fixed at 8 inputs. The Deep profile draws two values for a reference
/// (the generator samples one text value for CI and two for Deep), so the
/// arms of class one are within a Deep run's reach as far as their depth
/// goes. What Deep cannot reach is the 18 arms of class three, which never
/// fire, and every arm deeper than 8 inputs: as modeled this machine
/// cannot pass a Deep run. Nothing is red by it now:
/// no lane runs a machine's own Deep profile. Where one comes to, the 18
/// arms or the lane's rule must give way.
fn work_exchange_lifecycle_tlc_model() -> crate::MachineTlcModel {
    let no_named_values = || crate::MachineTlcProfile {
        named_values: std::collections::BTreeMap::new(),
    };
    crate::MachineTlcModel {
        ci: no_named_values(),
        deep: no_named_values(),
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 7,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: false,
    }
}

/// Canonical WorkDeclaredRowsLifecycleMachine: a host's record of declared
/// register rows (decision grants and successions) of one host realm.
/// Realm-scoped, host-free and store-free.
pub fn dsl_work_declared_rows_lifecycle_machine() -> MachineSchema {
    work_declared_rows_lifecycle_schema_metadata()
        .attach_to(work_declared_rows_lifecycle::WorkDeclaredRowsLifecycleMachineState::schema())
}

pub fn dsl_work_declared_rows_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_work_declared_rows_lifecycle_machine(),
        WORK_DECLARED_ROWS_LIFECYCLE_PRODUCTION_RUST_CRATE,
        WORK_DECLARED_ROWS_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the declared rows machine: its phase, the
/// raw-fact vocabularies its inputs carry and the vocabularies of its
/// answers. Rows, slots, mobs, incarnations and authorities are references:
/// plain text the machine compares and reads nothing out of.
pub fn work_declared_rows_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "WorkDeclaredRowsLifecyclePhase",
                &[
                    "Closed",
                    "NotRead",
                    "Reading",
                    "Read",
                    "NotReadable",
                    "Writing",
                    "Unresolved",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkImagePlace",
                &["NoImage", "Present", "Used", "Omitted", "Absent"],
            ),
            NamedTypeBinding::string_enum(
                "WorkRowRead",
                &[
                    "Unknown",
                    "CandidateLaunch",
                    "SeatEnded",
                    "Used",
                    "InForce",
                    "MemberNotSeated",
                    "Expired",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkRowChoice",
                &[
                    "Skip",
                    "Select",
                    "StopUnknown",
                    "RememberUnknown",
                    "RememberUsed",
                ],
            ),
            NamedTypeBinding::string_enum("WorkDeclaredRowKind", &["Grant", "Succession"]),
            NamedTypeBinding::string_enum(
                "WorkDeclaredSpeaking",
                &["NotRead", "Speaks", "DoesNotSpeak"],
            ),
            NamedTypeBinding::string_enum(
                "WorkDeclaredSeatNow",
                &["NotKnown", "Seated", "NotSeated"],
            ),
            NamedTypeBinding::string_enum(
                "WorkDeclaredEarlierSeat",
                &["NotKnown", "Ended", "NotEnded"],
            ),
            NamedTypeBinding::string_enum("WorkDeclaredMobEnded", &["NotKnown", "Known"]),
            NamedTypeBinding::string_enum("WorkDeclaredMobNow", &["NotKnown", "NoMob", "Stands"]),
            NamedTypeBinding::string_enum(
                "WorkDeclaredRowsLifecycleRefusal",
                &[
                    "CandidateLaunch",
                    "SpeakingNotRead",
                    "RecordsKeepNothing",
                    "RecordNotReadable",
                    "MemberNotSeated",
                    "SeatNotKnown",
                    "EarlierSeatNotEnded",
                    "NameInUse",
                    "TooManyRows",
                    "NoSuchRow",
                    "AlreadyUsed",
                    "ReleaseOwed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkDeclaredRowsLifecycleInvalid",
                &[
                    "OutOfOrder",
                    "AlreadyOpened",
                    "RowReference",
                    "NotASuccession",
                ],
            ),
        ],
        vec![],
    )
    .with_tlc_model(work_declared_rows_lifecycle_tlc_model())
    // A plain number of an input ranges over 0, 1 and 2 in the model. The
    // limit of rows is NARROWED to 0 and 1 (model checking only): a run
    // opened with 0 refuses a declaration into an empty slot as over the
    // limit, one opened with 1 admits it, and 2 reaches nothing that 1
    // does not: with one slot no record holds a row of the kind beside an
    // empty slot, so a limit above 0 is never met by the CI profile.
    .with_input_field_domain(
        input_variant_id("Open"),
        crate::identity::FieldId::from_trusted_catalog_literal("row_limit"),
        crate::InputFieldDomainKind::CiValues([0, 1].into_iter().collect()),
    )
}

/// The declared rows machine's explicit TLC model.
///
/// Every reference of the machine (a row, a slot, a mob, a mob incarnation,
/// an authority) is plain text it compares and reads nothing out of, and
/// the CI profile draws ONE value for plain text. So the CI profile
/// explores one row in one slot, of one mob and one incarnation, with one
/// authority. A number an input states by itself (a generation, the
/// revision a read ends at) ranges over 0, 1 and 2 in both profiles: that
/// is the generator's domain for a plain unsigned field. One field narrows
/// it: the limit of rows is 0 or 1, since 2 reaches nothing that 1 does not
/// (see the metadata). The arm that ends a read as not readable is reached
/// by a read that failed; its guard on the mark of the highest revision is
/// reached by a read at 2 and then a read at 1 or at 0, five inputs. Every
/// flag and every named fact of an input ranges over its whole vocabulary.
/// The deepest arm takes six steps
/// (open, begin a read, one row, end the read, a release that is owed, then
/// a use or a declaration over the owed row; or open, read an empty record,
/// declare, an end with no known outcome, then an input in that phase), so
/// the step limit is 6; a set and a map hold one member. Nothing measured
/// the size of this sweep; the first generation run does.
///
/// THE ARM-BY-ARM READ (110 expanded arms). One value for every reference
/// reaches 108 of them:
/// every arm of the open, the read, the withdrawal, the use, the release
/// and the three ends of a write, each refusal by the order of inputs in
/// each phase, and of the declaration every arm but two. A used row is
/// adopted as used; an owed release is reached by a release that could not
/// read the standing; "no such row" by a use over an empty slot; "not a
/// succession" by a use of a grant row; a declaration under a reference
/// that names a row already by the one reference over a used row.
///
/// Two arms compare two DIFFERENT references and are reached by no run of
/// the CI profile. They are named here, each with the witness of the audit
/// with a populated domain that must reach it (the audit's content is
/// written out in the head of the machine's DSL file):
///
/// - `DeclareNameInUse`: the slot holds an unused row of ANOTHER authority
///   whose seat is not known to have ended. Two authorities. Witness:
///   `AuditWitnessNameInUse`.
/// - `DeclareReplacing`: the write makes the declared row under a NEW
///   reference and takes the slot's row out. Two row references. Witness:
///   `AuditWitnessReplaced` (and, for a used row replaced by its own
///   authority, `AuditWitnessUsedRowDeclaredAgain`).
///
/// So the CI run does not require every arm to generate a state: it would
/// fail on those two by construction. The requirement they leave is the
/// audit's, by name, and the audit's runner pins the count of the arms the
/// CI run reached (108, as the first generation run measures it) and is
/// red on a lower one, so that no reached arm falls silent behind the flag.
///
/// THE DEEP PROFILE. The lane requires every arm to generate a state in a
/// machine's Deep profile whatever this model's flag says
/// (`machine_requires_transition_coverage` in the lane's runner). The Deep
/// profile draws two values for a reference (the generator samples one
/// text value for CI and two for Deep), so the two named arms are within
/// a Deep run's reach. No lane runs a machine's own Deep profile today.
fn work_declared_rows_lifecycle_tlc_model() -> crate::MachineTlcModel {
    let no_named_values = || crate::MachineTlcProfile {
        named_values: std::collections::BTreeMap::new(),
    };
    crate::MachineTlcModel {
        ci: no_named_values(),
        deep: no_named_values(),
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 6,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: false,
    }
}

pub fn dsl_mob_store_restore_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_mob_store_restore_lifecycle_machine(),
        MOB_STORE_RESTORE_LIFECYCLE_PRODUCTION_RUST_CRATE,
        MOB_STORE_RESTORE_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the mob store record machine.
pub fn mob_store_restore_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "MobStoreRestoreLifecyclePhase",
                &[
                    "Dormant",
                    "Loading",
                    "Managed",
                    "Unloading",
                    "Held",
                    "Quarantined",
                    "Retrying",
                    "Gone",
                    "Creating",
                ],
            ),
            NamedTypeBinding::string_enum(
                "MobQuarantineClass",
                &["StoreUnavailable", "StoreUnreadable", "ResumeRefused"],
            ),
            NamedTypeBinding::string_enum("MobStoreRetryTrigger", &["Explicit", "OnDemand"]),
            NamedTypeBinding::string_enum(
                "MobStoreRestoreOutcome",
                &["Managed", "Held", "Settled", "Failed"],
            ),
            NamedTypeBinding::string_enum(
                "MobStoreOrigin",
                &["Persisted", "Volatile", "HostHandle", "Declared"],
            ),
            NamedTypeBinding::string_enum(
                "MobStoreLoadTrigger",
                &["Lookup", "Pass", "Launch", "Demand"],
            ),
            NamedTypeBinding::string_enum("MobStoreUnloadOutcome", &["Closed", "Busy"]),
            NamedTypeBinding::string_enum("MobStoreCreateOutcome", &["Created", "Failed"]),
            NamedTypeBinding::string_enum("MobStoreStop", &["Unread", "NotStopped", "Stopped"]),
            NamedTypeBinding::string_enum(
                "MobStoreRestoreRefusal",
                &[
                    "RetryInFlight",
                    "NotQuarantined",
                    "NotRetrying",
                    "NotRetryable",
                    "LoadInFlight",
                    "NotDormant",
                    "NotLoading",
                    "NotManaged",
                    "NotHeld",
                    "HoldKept",
                    "NotReloadable",
                    "UnloadInFlight",
                    "NotUnloading",
                    "AlreadyHosted",
                    "Gone",
                    "AwaitsLaunch",
                    "LaunchOwned",
                    "NotAwaitingLaunch",
                    "NotDeclared",
                    "CreateInFlight",
                    "NotCreating",
                    "Stopped",
                    "StopUnread",
                    "StopKnown",
                    "BeginNotAhead",
                ],
            ),
        ],
        vec![],
    )
    // The numbers of the CI profile of the TLC sweep (model checking only:
    // the generated machine and the Deep profile's `0..2` beside these
    // values are unchanged). A record's number only rises, and every begin
    // needs a number above it, so one value for every numbered input would
    // let a record begin once and meet a refusing twin ever after. With
    // these values a record is made at 1 (a listing, a declaration; 0 is
    // their refusing twin's) and begins at 2 and at 3: a load and the
    // re-attempt of its quarantine, a load and the release of its hold, a
    // load and a host's handle in the place of its ended mob, a host's
    // handle and the host's handle again, a declaration and the launch's
    // create; each begin also meets a number that is not ahead. A create
    // under an id no record stands for meets a record with no number, so
    // its refusing twin needs 0 too.
    .with_input_field_domain(
        input_variant_id("Census"),
        crate::identity::FieldId::from_trusted_catalog_literal("begin"),
        crate::InputFieldDomainKind::CiValues([0, 1].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("Declare"),
        crate::identity::FieldId::from_trusted_catalog_literal("begin"),
        crate::InputFieldDomainKind::CiValues([0, 1].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("Register"),
        crate::identity::FieldId::from_trusted_catalog_literal("begin"),
        crate::InputFieldDomainKind::CiValues([1, 2, 3].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("RequestLoad"),
        crate::identity::FieldId::from_trusted_catalog_literal("begin"),
        crate::InputFieldDomainKind::CiValues([1, 2, 3].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("RequestRetry"),
        crate::identity::FieldId::from_trusted_catalog_literal("begin"),
        crate::InputFieldDomainKind::CiValues([1, 2, 3].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("ReleaseHeld"),
        crate::identity::FieldId::from_trusted_catalog_literal("begin"),
        crate::InputFieldDomainKind::CiValues([1, 2, 3].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("RequestCreate"),
        crate::identity::FieldId::from_trusted_catalog_literal("begin"),
        crate::InputFieldDomainKind::CiValues([0, 1, 2, 3].into_iter().collect()),
    )
}

pub fn dsl_temporary_council_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_temporary_council_lifecycle_machine(),
        TEMPORARY_COUNCIL_LIFECYCLE_PRODUCTION_RUST_CRATE,
        TEMPORARY_COUNCIL_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the temporary-council record machine.
pub fn temporary_council_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "TemporaryCouncilLifecycleState",
                &[
                    "Empty",
                    "Preparing",
                    "Running",
                    "Merging",
                    "Concluded",
                    "CleanupDebt",
                    "Settled",
                ],
            ),
            NamedTypeBinding::string_enum(
                "TemporaryCouncilExitClass",
                &["Unsealed", "Executed", "CoordinatorInterrupted"],
            ),
            NamedTypeBinding::string_enum(
                "TemporaryCouncilClaimDenial",
                &[
                    "MalformedClaim",
                    "NotOpened",
                    "HeldByAnotherCoordinator",
                    "AlreadySettled",
                ],
            ),
            NamedTypeBinding::string_enum(
                "TemporaryCouncilOpenRejection",
                &["MalformedRequest", "FingerprintConflict"],
            ),
            NamedTypeBinding::string_enum(
                "TemporaryCouncilAdvanceRejection",
                &["NotOpened", "AlreadyAdvanced"],
            ),
            NamedTypeBinding::string_enum(
                "TemporaryCouncilSealRejection",
                &["NotOpened", "NotMerging", "AlreadySealed"],
            ),
            NamedTypeBinding::string_enum(
                "TemporaryCouncilCleanupRejection",
                &["ResultNotSealed", "AlreadySettled"],
            ),
        ],
        vec![],
    )
}

/// Canonical ToolGrantLifecycleMachine: one scoped tool grant's issuance,
/// expiry at a supplied clock, revocation, the end of the run a run-scoped
/// grant was issued for, and use admission. Record-scoped and clock-free.
pub fn dsl_tool_grant_lifecycle_machine() -> MachineSchema {
    tool_grant_lifecycle_schema_metadata()
        .attach_to(tool_grant_lifecycle::ToolGrantLifecycleMachineState::schema())
}

pub fn dsl_tool_grant_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_tool_grant_lifecycle_machine(),
        TOOL_GRANT_LIFECYCLE_PRODUCTION_RUST_CRATE,
        TOOL_GRANT_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the scoped tool grant record machine: its opaque
/// run key, the end reason carried by the state and the two typed refusal
/// vocabularies its verdict effects carry.
pub fn tool_grant_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string("ToolGrantRunId"),
            NamedTypeBinding::string_enum(
                "ToolGrantEndReason",
                &["Deadline", "Revoked", "RunEnded", "SubjectEnded"],
            ),
            NamedTypeBinding::string_enum(
                "ToolGrantUseRefusal",
                &[
                    "Expired",
                    "Revoked",
                    "RunEnded",
                    "OutsideRun",
                    "SubjectEnded",
                ],
            ),
            NamedTypeBinding::string_enum(
                "ToolGrantIssueRefusal",
                &["InvalidWindow", "AlreadyIssued"],
            ),
        ],
        vec![],
    )
    .with_tlc_model(tool_grant_lifecycle_tlc_model())
}

/// The scoped tool grant machine's explicit TLC model. Every input carries
/// unsigned times, which the generated model explores over the three values
/// `0..2`: a grant issued at 0 or 1 with a deadline of 1 or 2 is observed
/// before, at and after its deadline. A use and a run end name a run key, and
/// a grant may be scoped to one, so the run key samples the two values
/// `alpha` and `beta`: a use or a run end of the grant's own run and of
/// another run are both explored. Every arm is reached within four steps
/// (issue, end, issue again), so the CI run requires each of them, the
/// settled arms of an ended grant included, to generate a state.
#[allow(clippy::expect_used)]
fn tool_grant_lifecycle_tlc_model() -> crate::MachineTlcModel {
    let two_runs = || crate::MachineTlcProfile {
        named_values: std::iter::once((
            crate::identity::NamedTypeId::parse("ToolGrantRunId").expect("valid named-type slug"),
            vec![
                crate::TlcValue::String("alpha".to_owned()),
                crate::TlcValue::String("beta".to_owned()),
            ],
        ))
        .collect(),
    };
    crate::MachineTlcModel {
        ci: two_runs(),
        deep: two_runs(),
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 4,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    }
}

pub fn dsl_work_execution_lifecycle_machine() -> MachineSchema {
    work_execution_lifecycle_schema_metadata()
        .attach_to(work_execution_lifecycle::WorkExecutionLifecycleMachineState::schema())
}

pub fn dsl_work_attention_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_work_attention_lifecycle_machine(),
        WORK_ATTENTION_LIFECYCLE_PRODUCTION_RUST_CRATE,
        WORK_ATTENTION_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

pub fn dsl_work_graph_lifecycle_machine() -> MachineSchema {
    dsl_workgraph_lifecycle_machine()
}

pub fn dsl_workgraph_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_workgraph_lifecycle_machine(),
        WORKGRAPH_LIFECYCLE_PRODUCTION_RUST_CRATE,
        WORKGRAPH_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

pub fn work_attention_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string("WorkAttentionBindingKey"),
            NamedTypeBinding::string_enum(
                "WorkAttentionLifecycleState",
                &["Active", "Paused", "Superseded", "Stopped"],
            ),
            NamedTypeBinding::string_enum(
                "WorkAttentionMode",
                &[
                    "Pursue",
                    "Coordinate",
                    "Review",
                    "Falsify",
                    "Judge",
                    "Observe",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AttentionDelegatedAuthority",
                &[
                    "AddEvidence",
                    "CloseOwnReviewItem",
                    "RequestClosure",
                    "CloseIfPolicyAllows",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AttentionWeighingRecord",
                &[
                    "NoRecord",
                    "NeverWeighed",
                    "Baselined",
                    "Weighed",
                    "Started",
                    "Unresolved",
                    "EndedIncomplete",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AttentionWeighingVerdict",
                &[
                    "NoRecord",
                    "Owed",
                    "UpToDate",
                    "NotActive",
                    "Started",
                    "ClaimLost",
                    "ClaimChanged",
                    "Untrusted",
                    "Unresolved",
                    "OptedOut",
                    "ContinuityNotCarried",
                    "EndedIncomplete",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AttentionWeighingOrigin",
                &["BindingCreated", "EarlierStartUnresolved"],
            ),
            NamedTypeBinding::string_enum(
                "AttentionReconciliationGrant",
                &["NotGranted", "HostOperator"],
            ),
            NamedTypeBinding::string_enum(
                "AttentionAttemptVerdict",
                &[
                    "NotThisAttempt",
                    "AnotherTarget",
                    "DoNotResubmit",
                    "HandOverAgain",
                    "ClaimLost",
                    "Closed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AttentionReconciliationScope",
                &["NamedRecord", "RecordsBehindTheBoundary"],
            ),
            NamedTypeBinding::string_enum(
                "AttentionBindingCreator",
                &["NotStated", "Target", "AnotherThanTheTarget"],
            ),
            NamedTypeBinding::string_enum(
                "AttentionHandoverDeduplication",
                &["NotStated", "DurableForTheTarget"],
            ),
            NamedTypeBinding::string_enum(
                "AttentionRunTerminal",
                &["NoneOnRecord", "Completed", "EndedWithoutCompleting"],
            ),
            NamedTypeBinding::string_enum(
                "AttentionWriteAttribution",
                &["NotStated", "AnotherThanAPursuer"],
            ),
            NamedTypeBinding::string_enum(
                "AttentionContinuityCause",
                &["NotCarriedByTheWitness", "Carried", "StoreWrittenPast"],
            ),
        ],
        vec![],
    )
}

pub fn dsl_work_wait_lifecycle_machine() -> MachineSchema {
    work_wait_lifecycle_schema_metadata()
        .attach_to(work_wait_lifecycle::WorkWaitLifecycleMachineState::schema())
}

pub fn dsl_work_wait_lifecycle_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_work_wait_lifecycle_machine(),
        WORK_WAIT_LIFECYCLE_PRODUCTION_RUST_CRATE,
        WORK_WAIT_LIFECYCLE_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for one wait on a work item.
pub fn work_wait_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "WorkWaitWakeForm",
                &["Other", "Session", "Member", "Name"],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitWakeAccess",
                &["Unavailable", "Given", "Withheld"],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitWakeStanding",
                &["Unanswered", "Lookup", "Ready", "Absent", "Refused", "Gone"],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitWakeAction",
                &[
                    "Retain",
                    "Retry",
                    "Blocked",
                    "Lookup",
                    "NameCutoff",
                    "Denied",
                    "Deliver",
                    "Reduced",
                    "ReportAbsent",
                    "ReportRefused",
                    "ReportGone",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitWakeEvidence",
                &[
                    "NotDeliveredByThisHost",
                    "NoMemberWokenHere",
                    "HolderNotGivenItem",
                    "AwaitsCarrier",
                    "CarrierPaused",
                    "ScheduleMandateRefused",
                    "RecipientNotFound",
                    "RecipientMobUnknown",
                    "RecipientMobUnanswered",
                    "RecipientRefused",
                    "NeverDeliveredHere",
                    "NotWakeableNow",
                    "DeliveryNotRecorded",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitWakeReport",
                &["Leave", "TellNeverDeliveredHere", "TellOwnerNotFound"],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitLifecycleState",
                &["Waiting", "Satisfied", "TimedOut", "ItemClosed"],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitDeadlineVerdict",
                &[
                    "NotDue",
                    "TimedOut",
                    "TimedOutNoOwner",
                    "AlreadySatisfied",
                    "AlreadyTimedOut",
                    "AlreadyItemClosed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitConditionVerdict",
                &["Satisfied", "AlreadySatisfied", "AlreadyTimedOut"],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitWakeCause",
                &["DeadlinePassed", "ConditionMet", "ItemClosedFirst"],
            ),
            NamedTypeBinding::string_enum("WorkWaitWakeRecipient", &["Waiter", "Owner"]),
            NamedTypeBinding::string_enum(
                "WorkWaitWakeDeliveryVerdict",
                &[
                    "Recorded",
                    "AlreadyDelivered",
                    "NotOwed",
                    "EndedUndeliverable",
                    "AlreadyUndeliverable",
                    "EndedOwnerNotFound",
                    "AlreadyOwnerNotFound",
                    "OwnerNotFoundTooEarly",
                    "NeverDeliveredHereTooEarly",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkWaitEvidenceVerdict",
                &[
                    "NoNewEvidence",
                    "Satisfied",
                    "ItemClosedFirst",
                    "AlreadySatisfied",
                    "AlreadyTimedOut",
                    "AlreadyItemClosed",
                ],
            ),
        ],
        vec![],
    )
    // A wake whose owner is not found ends once an observation reaches the
    // wait's deadline plus 604800000 ms. Deadlines and observation times are
    // explored in 0..2, where no observation reaches that age, so the model
    // check never took the arms that end such a wake nor the ones that meet
    // a wake ended that way. One more observation time, the age above the
    // largest explored deadline, reaches them.
    .with_input_field_domain(
        input_variant_id("RecordWakeOwnerNotFound"),
        crate::identity::FieldId::from_trusted_catalog_literal("observed_at_utc_ms"),
        crate::InputFieldDomainKind::AdditionalValues([604_800_002].into_iter().collect()),
    )
    .with_input_field_domain(
        input_variant_id("ClassifyWakeAge"),
        crate::identity::FieldId::from_trusted_catalog_literal("observed_at_utc_ms"),
        crate::InputFieldDomainKind::AdditionalValues([604_800_002].into_iter().collect()),
    )
    // The second aged fact compares the same bound: the same observation
    // time reaches its end and the verdicts after it.
    .with_input_field_domain(
        input_variant_id("RecordWakeNeverDeliveredHere"),
        crate::identity::FieldId::from_trusted_catalog_literal("observed_at_utc_ms"),
        crate::InputFieldDomainKind::AdditionalValues([604_800_002].into_iter().collect()),
    )
}

pub fn work_execution_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "WorkExecutionEvidenceKind",
                &["Completed", "Failed", "Canceled", "LaunchFailed", "RunLost"],
            ),
            NamedTypeBinding::string_enum(
                "WorkExecutionDelivery",
                &["Absent", "Begun", "Realizing", "Completed", "Failed"],
            ),
            NamedTypeBinding::string_enum("WorkExecutionRun", &["Absent", "Pending", "Started"]),
            NamedTypeBinding::string_enum(
                "WorkExecutionDeliveryAction",
                &[
                    "Await",
                    "Begin",
                    "Repair",
                    "CompleteRealization",
                    "Admit",
                    "ReportFailure",
                    "ReportMissingRun",
                    "RejectUntrackedRun",
                    "Quarantine",
                ],
            ),
        ],
        vec![],
    )
}

pub fn workgraph_lifecycle_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "WorkLifecycleState",
                &[
                    "Absent",
                    "Open",
                    "InProgress",
                    "Blocked",
                    "Completed",
                    "Cancelled",
                    "Failed",
                ],
            ),
            NamedTypeBinding::string("WorkItemKey"),
            NamedTypeBinding::string("WorkAdmissionKeyRef"),
            NamedTypeBinding::string("WorkAdmissionDigestRef"),
            NamedTypeBinding::string("WorkAudienceRef"),
            NamedTypeBinding::type_path_struct(
                "WorkEdgeKey",
                "crate::catalog::dsl::workgraph_lifecycle::WorkEdgeKey",
                vec![
                    TypePathStructField::named("kind", "WorkEdgeKind"),
                    TypePathStructField::named("from_item_key", "WorkItemKey"),
                    TypePathStructField::named("to_item_key", "WorkItemKey"),
                ],
            ),
            NamedTypeBinding::type_path_struct(
                "WorkDependencyPathKey",
                "crate::catalog::dsl::workgraph_lifecycle::WorkDependencyPathKey",
                vec![
                    TypePathStructField::named("kind", "WorkEdgeKind"),
                    TypePathStructField::named("from_item_key", "WorkItemKey"),
                    TypePathStructField::named("to_item_key", "WorkItemKey"),
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkEdgeKind",
                &["Blocks", "Parent", "Related", "Supersedes", "DerivedFrom"],
            ),
            NamedTypeBinding::string_enum(
                "WorkCompletionPolicy",
                &[
                    "SelfAttest",
                    "HostConfirmed",
                    "PrincipalConfirmed",
                    "Supervisor",
                    "ReviewerQuorum",
                ],
            ),
            NamedTypeBinding::string_enum(
                "FailedChildJoinPolicy",
                &["RequireSuccess", "Propagate", "Accept"],
            ),
            NamedTypeBinding::string_enum(
                "CancelledChildJoinPolicy",
                &["RequireSuccess", "Propagate", "Accept"],
            ),
            NamedTypeBinding::string_enum(
                "ChildJoinDisposition",
                &[
                    "Waiting",
                    "Satisfied",
                    "PropagateFailure",
                    "PropagateCancellation",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkOwnerKind",
                &["Principal", "Agent", "Session", "Mob", "Label"],
            ),
            NamedTypeBinding::string_enum(
                "WorkEvidenceKind",
                &[
                    "SelfAttest",
                    "HostConfirmation",
                    "PrincipalConfirmation",
                    "SupervisorConfirmation",
                    "ReviewerConfirmation",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkGraphErrorKind",
                &[
                    "NotFound",
                    "AttentionNotFound",
                    "StaleRevision",
                    "Conflict",
                    "InvalidTransition",
                    "InvalidInput",
                    "InvalidTimestampMillis",
                    "NamespaceAssignmentRequired",
                    "Store",
                    "UnsupportedBackend",
                    "AttentionTargetRealmMismatch",
                    "BackingStoreUnavailable",
                    "UnpairedAdmissionIdentity",
                    "SchemaMismatch",
                    "AttentionMarkNotMade",
                    "CommitNotKnown",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkGraphPublicErrorClass",
                &[
                    "NotFound",
                    "Conflict",
                    "InvalidTransition",
                    "InvalidArguments",
                    "CapabilityUnavailable",
                    "StoreError",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkCreateStatusAdmissionKind",
                &["Denied", "AdmittedOpen", "AdmittedBlocked"],
            ),
            NamedTypeBinding::string_enum(
                "WorkCreateCompletionPolicyAdmissionKind",
                &["DeniedNonSelfAttest", "Admitted"],
            ),
            NamedTypeBinding::string_enum(
                "WorkCloseStatusAdmissionKind",
                &[
                    "DeniedNonTerminal",
                    "AdmittedCompleted",
                    "AdmittedCancelled",
                    "AdmittedFailed",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkPublicConfirmationAdmissionKind",
                &["DeniedRequiresTrustedHost", "Admitted"],
            ),
            NamedTypeBinding::string_enum(
                "WorkCompletionPolicyMutationAdmissionKind",
                &["Denied", "Admitted"],
            ),
            NamedTypeBinding::string_enum(
                "WorkPolicyEscalationAdmissionKind",
                &["Denied", "Admitted"],
            ),
            NamedTypeBinding::string_enum(
                "WorkConfirmationEvidenceObservation",
                &[
                    "Empty",
                    "Other",
                    "HostConfirmation",
                    "PrincipalConfirmation",
                    "SupervisorConfirmation",
                    "ReviewerConfirmation",
                ],
            ),
            NamedTypeBinding::string_enum(
                "WorkConfirmationAdmissionKind",
                &[
                    "DeniedPrincipalRequired",
                    "DeniedPrincipalKindMismatch",
                    "DeniedSupervisorMismatch",
                    "DeniedEvidenceKind",
                    "DeniedSelfAttestEmptyEvidenceKind",
                    "Admitted",
                ],
            ),
            NamedTypeBinding::type_path_struct(
                "WorkOwnerKey",
                "crate::catalog::dsl::workgraph_lifecycle::WorkOwnerKey",
                vec![
                    TypePathStructField::named("kind", "WorkOwnerKind"),
                    TypePathStructField::string("id"),
                ],
            ),
        ],
        vec![],
    )
    .with_ci_step_limit(5)
}

pub fn dsl_grant_authority_machine() -> MachineSchema {
    grant_authority::schema_metadata()
        .attach_to(grant_authority::GrantAuthorityMachineState::schema())
}

pub fn dsl_grant_authority_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_grant_authority_machine(),
        GRANT_AUTHORITY_PRODUCTION_RUST_CRATE,
        GRANT_AUTHORITY_PRODUCTION_RUST_MODULE,
    )
}

/// Canonical DurableDecisionMachine: one durable decision's hold, attested
/// decision, execution permit and executed fact, expiry, withdrawal and owed
/// requester notice. Record-scoped and clock-free.
pub fn dsl_durable_decision_machine() -> MachineSchema {
    durable_decision_schema_metadata()
        .attach_to(durable_decision::DurableDecisionMachineState::schema())
}

pub fn dsl_durable_decision_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_durable_decision_machine(),
        DURABLE_DECISION_PRODUCTION_RUST_CRATE,
        DURABLE_DECISION_PRODUCTION_RUST_MODULE,
    )
}

/// Named-type bindings for the durable decision record machine: its two
/// opaque key types, its stage, notice, review verdict and cleanup
/// vocabularies, and the typed refusal its verdict effect carries.
pub fn durable_decision_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string("DecisionParty"),
            NamedTypeBinding::string("DecisionDigest"),
            NamedTypeBinding::string_enum("DurableDecisionStage", &["Human", "Review"]),
            NamedTypeBinding::string_enum(
                "DurableDecisionNotice",
                &["NotRequired", "NotDue", "Owed", "Delivered", "Failed"],
            ),
            NamedTypeBinding::string_enum(
                "DurableDecisionObservation",
                &["Unavailable", "Committed", "Absent", "Refused"],
            ),
            NamedTypeBinding::string_enum(
                "DurableDecisionReviewVerdict",
                &["Allow", "Deny", "Escalate"],
            ),
            NamedTypeBinding::string_enum(
                "DurableDecisionCleanup",
                &["NotOwed", "Owed", "Settled"],
            ),
            NamedTypeBinding::string_enum(
                "DurableDecisionRefusal",
                &[
                    "InvalidWindow",
                    "SelfReview",
                    "HoldConflict",
                    "NotOpen",
                    "Expired",
                    "SubjectChanged",
                    "PresentationIncomplete",
                    "WrongAudience",
                    "ReviewStage",
                    "HumanStage",
                    "EvidenceRequired",
                    "NotEligible",
                    "SelfApproval",
                    "WrongReviewer",
                    "NotRequester",
                    "NotApproved",
                    "BindingMismatch",
                    "NotAuthorized",
                    "SettlementOwed",
                    "NotOwed",
                    "DecidedBeforePresentation",
                ],
            ),
        ],
        vec![],
    )
    .with_tlc_model(durable_decision_tlc_model())
    // A carried presentation's facts (its audience, digest, completeness
    // and the digest its link served) decide only whether it counts
    // (counted_carried_presentation); the machine stores none of them.
    // Their whole domains made every Decide arm enumerate 54 times the
    // inputs, so the CI profile samples one carried presentation: a summary
    // to "alpha" of "alpha" whose link served "alpha"'s rendering. It
    // counts exactly when the held approver and subject are "alpha" and it
    // carries a time, so every state the whole domains reach is, up to
    // renaming the keys' values, one this sample reaches: neither the model
    // nor an invariant names a key value. The Deep profile keeps the whole
    // domains, and the durable decision audit drives every other shape.
    .with_input_field_domain(
        input_variant_id("Decide"),
        crate::identity::FieldId::from_trusted_catalog_literal("carried_audience"),
        crate::InputFieldDomainKind::CiSamples(vec![crate::TlcValue::Some(Box::new(
            crate::TlcValue::String("alpha".to_owned()),
        ))]),
    )
    .with_input_field_domain(
        input_variant_id("Decide"),
        crate::identity::FieldId::from_trusted_catalog_literal("carried_digest"),
        crate::InputFieldDomainKind::CiSamples(vec![crate::TlcValue::Some(Box::new(
            crate::TlcValue::String("alpha".to_owned()),
        ))]),
    )
    .with_input_field_domain(
        input_variant_id("Decide"),
        crate::identity::FieldId::from_trusted_catalog_literal("carried_complete"),
        crate::InputFieldDomainKind::CiSamples(vec![crate::TlcValue::Bool(false)]),
    )
    .with_input_field_domain(
        input_variant_id("Decide"),
        crate::identity::FieldId::from_trusted_catalog_literal("carried_link_served_digest"),
        crate::InputFieldDomainKind::CiSamples(vec![crate::TlcValue::Some(Box::new(
            crate::TlcValue::String("alpha".to_owned()),
        ))]),
    )
}

/// The durable decision machine's explicit TLC model. Every refusal that
/// compares two keys (a changed subject, another approver, the requester as
/// decider, another reviewer, another binding) needs two distinct keys, so
/// both key types sample the two values `alpha` and `beta`; every input time
/// ranges over `0..2`, which puts a hold's deadline before, at and after a
/// later touch, and a presentation before, at and after a decision's
/// observed time (a carried presentation's time is sampled as `1`, and in
/// the CI profile its other facts as the one shape the metadata declares).
/// Every arm is reached within six steps (the deepest: hold, approve,
/// authorize, record, settle the notice, settle it again; hold, approve,
/// authorize, open the cleanup, end, settle it; hold, approve, authorize,
/// record, settle the reply, settle it again), so the CI run requires each
/// of them to generate a state.
#[allow(clippy::expect_used)]
fn durable_decision_tlc_model() -> crate::MachineTlcModel {
    let two_keys = || crate::MachineTlcProfile {
        named_values: ["DecisionParty", "DecisionDigest"]
            .into_iter()
            .map(|name| {
                (
                    crate::identity::NamedTypeId::parse(name).expect("valid named-type slug"),
                    vec![
                        crate::TlcValue::String("alpha".to_owned()),
                        crate::TlcValue::String("beta".to_owned()),
                    ],
                )
            })
            .collect(),
    };
    crate::MachineTlcModel {
        ci: two_keys(),
        deep: two_keys(),
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 6,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    }
}

pub fn dsl_work_attention_continuity_witness_machine() -> MachineSchema {
    work_attention_continuity_witness_schema_metadata().attach_to(
        work_attention_continuity_witness::WorkAttentionContinuityWitnessMachineState::schema(),
    )
}

pub fn dsl_work_attention_continuity_witness_machine_production_schema() -> MachineSchema {
    with_production_rust_binding(
        dsl_work_attention_continuity_witness_machine(),
        WORK_ATTENTION_CONTINUITY_WITNESS_PRODUCTION_RUST_CRATE,
        WORK_ATTENTION_CONTINUITY_WITNESS_PRODUCTION_RUST_MODULE,
    )
}

pub fn work_attention_continuity_witness_schema_metadata() -> MachineSchemaMetadata {
    machine_schema_metadata(
        vec![
            NamedTypeBinding::string_enum(
                "WorkAttentionContinuityWitnessPhase",
                &["Absent", "Seated", "Unseated"],
            ),
            NamedTypeBinding::string("AttentionLedgerIdentity"),
            NamedTypeBinding::string("AttentionAttemptBinding"),
            NamedTypeBinding::string_enum(
                "AttentionWitnessStartSettlement",
                &[
                    "NotRead",
                    "NothingPending",
                    "RolledForward",
                    "RolledBack",
                    "Left",
                ],
            ),
            NamedTypeBinding::string_enum(
                "AttentionWitnessCondition",
                &[
                    "Absent",
                    "Unseated",
                    "OtherLedger",
                    "Names",
                    "AnnouncementOutstanding",
                ],
            ),
        ],
        vec![],
    )
    .with_tlc_model(work_attention_continuity_witness_tlc_model())
}

/// The continuity witness's explicit TLC model. Every arm that tells one
/// ledger from another, or the pending start from another attempt, needs two
/// distinct keys, so both key types sample `alpha` and `beta`; every count
/// the ledger hands in ranges over `0..2`, which puts the ledger below, at
/// and above what the witness counts and announces. Every arm is reached
/// within four steps (the deepest: enroll, announce a start, commit it, read
/// a ledger that lacks it; seat, read a ledger behind, then describe or
/// announce to the unseated witness), so the CI run requires each of them to
/// generate a state.
#[allow(clippy::expect_used)]
fn work_attention_continuity_witness_tlc_model() -> crate::MachineTlcModel {
    let two_keys = || crate::MachineTlcProfile {
        named_values: ["AttentionLedgerIdentity", "AttentionAttemptBinding"]
            .into_iter()
            .map(|name| {
                (
                    crate::identity::NamedTypeId::parse(name).expect("valid named-type slug"),
                    vec![
                        crate::TlcValue::String("alpha".to_owned()),
                        crate::TlcValue::String("beta".to_owned()),
                    ],
                )
            })
            .collect(),
    };
    crate::MachineTlcModel {
        ci: two_keys(),
        deep: two_keys(),
        ci_limits: crate::MachineTlcStateLimits {
            step_limit: 4,
            seq_limit: 1,
            set_limit: 1,
            map_limit: 1,
        },
        require_ci_transition_coverage: true,
    }
}
