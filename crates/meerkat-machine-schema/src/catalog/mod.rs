mod compositions;
mod coverage;
mod coverage_validation;
pub mod dsl;

use crate::{CompositionSchema, MachineSchema};
use crate::{RustBinding, identity::MachineId};

// Canonical exposures for the two-kernel cutover
pub use compositions::{
    adaptive_mob_bundle_composition, auth_lease_bundle_composition,
    job_runtime_delivery_composition, meerkat_mob_seam_composition, schedule_bundle_composition,
    schedule_mob_bundle_composition, schedule_runtime_bundle_composition,
    work_order_item_bundle_composition, workgraph_attention_bundle_composition,
    workgraph_flow_bundle_composition,
};
pub use coverage::{
    CompositionCoverageManifest, CoverageAnchor, CoverageClaims, CoverageSchemaTarget,
    MachineCoverageManifest, NonPortableComponentKind, ScenarioCoverage, SemanticCoverageEntry,
    SymbolRef, SymbolRefError, canonical_composition_coverage_manifests,
    canonical_machine_coverage_manifests, scheduler_rule_coverage_name,
};
pub use coverage_validation::{
    CoverageValidationError, CoverageValidationMode, validate_composition_anchor_target,
    validate_composition_coverage, validate_coverage_catalog, validate_machine_anchor_target,
    validate_machine_coverage, validate_semantic_entries,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineProductionOwnerRelation {
    pub machine: MachineId,
    pub rust: RustBinding,
}

impl MachineProductionOwnerRelation {
    pub fn new(machine: &str, crate_name: &str, module: &str) -> Self {
        Self {
            #[allow(clippy::expect_used)]
            machine: MachineId::parse(machine).expect("valid machine id"),
            rust: RustBinding {
                crate_name: crate_name.to_owned(),
                module: module.to_owned(),
            },
        }
    }
}

/// The legacy schema projection, including the released String-backed carriers.
pub fn canonical_machine_schemas() -> Vec<MachineSchema> {
    vec![
        dsl::dsl_meerkat_machine(),
        dsl::dsl_mob_machine(),
        dsl::dsl_schedule_lifecycle_machine(),
        dsl::dsl_occurrence_lifecycle_machine(),
        dsl::dsl_auth_machine(),
        dsl::dsl_grant_authority_machine(),
        dsl::dsl_approval_lifecycle_machine(),
        dsl::dsl_durable_decision_machine(),
        dsl::dsl_detached_job_machine(),
        dsl::dsl_runtime_delivery_machine(),
        dsl::dsl_session_document_machine(),
        dsl::dsl_session_turn_admission_machine(),
        dsl::dsl_workgraph_lifecycle_machine(),
        dsl::dsl_file_upload_lifecycle_machine(),
        dsl::dsl_work_item_admission_machine(),
        dsl::dsl_work_attention_lifecycle_machine(),
        dsl::dsl_work_execution_lifecycle_machine(),
        dsl::dsl_forked_participant_lifecycle_machine(),
        dsl::dsl_temporary_council_lifecycle_machine(),
        dsl::dsl_tool_grant_lifecycle_machine(),
        dsl::dsl_mob_store_restore_lifecycle_machine(),
        dsl::dsl_mob_hosted_set_lifecycle_machine(),
        dsl::dsl_host_store_writer_fence_machine(),
        dsl::dsl_work_wait_lifecycle_machine(),
        dsl::dsl_work_attention_continuity_witness_machine(),
        dsl::dsl_work_order_lifecycle_machine(),
        dsl::dsl_work_ruling_lifecycle_machine(),
        dsl::dsl_work_responsibility_lifecycle_machine(),
        dsl::dsl_work_exchange_lifecycle_machine(),
        dsl::dsl_work_declared_rows_lifecycle_machine(),
    ]
}

/// Explicit structural records over the same canonical transition definitions.
#[allow(clippy::expect_used)]
pub fn canonical_typed_machine_schemas() -> Vec<crate::TypedMachineSchema> {
    std::iter::once(dsl::dsl_typed_meerkat_machine())
        .chain(
            canonical_machine_schemas()
                .into_iter()
                .skip(1)
                .map(|schema| {
                    crate::TypedMachineSchema::try_new(schema, crate::TypedRecordMetadata::new())
                        .expect("canonical schema is valid")
                }),
        )
        .collect()
}

#[allow(clippy::expect_used)]
pub fn canonical_typed_machine_catalog() -> crate::TypedMachineCatalog {
    crate::TypedMachineCatalog::try_new(canonical_typed_machine_schemas())
        .expect("canonical typed catalog is valid")
}

pub fn canonical_composition_schemas() -> Vec<CompositionSchema> {
    vec![
        meerkat_mob_seam_composition(),
        job_runtime_delivery_composition(),
        schedule_bundle_composition(),
        schedule_runtime_bundle_composition(),
        schedule_mob_bundle_composition(),
        adaptive_mob_bundle_composition(),
        auth_lease_bundle_composition(),
        workgraph_attention_bundle_composition(),
        workgraph_flow_bundle_composition(),
        work_order_item_bundle_composition(),
    ]
}

pub fn canonical_machine_production_owner_relations() -> Vec<MachineProductionOwnerRelation> {
    vec![
        MachineProductionOwnerRelation::new(
            "MeerkatMachine",
            dsl::MEERKAT_MACHINE_PRODUCTION_RUST_CRATE,
            dsl::MEERKAT_MACHINE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "AuthMachine",
            dsl::AUTH_MACHINE_PRODUCTION_RUST_CRATE,
            dsl::AUTH_MACHINE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "GrantAuthorityMachine",
            dsl::GRANT_AUTHORITY_PRODUCTION_RUST_CRATE,
            dsl::GRANT_AUTHORITY_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "ApprovalLifecycleMachine",
            dsl::APPROVAL_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::APPROVAL_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "DurableDecisionMachine",
            dsl::DURABLE_DECISION_PRODUCTION_RUST_CRATE,
            dsl::DURABLE_DECISION_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "DetachedJobMachine",
            dsl::DETACHED_JOB_PRODUCTION_RUST_CRATE,
            dsl::DETACHED_JOB_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "RuntimeDeliveryMachine",
            dsl::RUNTIME_DELIVERY_PRODUCTION_RUST_CRATE,
            dsl::RUNTIME_DELIVERY_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "SessionDocumentMachine",
            dsl::SESSION_DOCUMENT_PRODUCTION_RUST_CRATE,
            dsl::SESSION_DOCUMENT_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "SessionTurnAdmissionMachine",
            dsl::SESSION_TURN_ADMISSION_PRODUCTION_RUST_CRATE,
            dsl::SESSION_TURN_ADMISSION_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "MobMachine",
            dsl::MOB_MACHINE_PRODUCTION_RUST_CRATE,
            dsl::MOB_MACHINE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "ScheduleLifecycleMachine",
            dsl::SCHEDULE_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::SCHEDULE_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "OccurrenceLifecycleMachine",
            dsl::OCCURRENCE_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::OCCURRENCE_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkGraphLifecycleMachine",
            dsl::WORKGRAPH_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::WORKGRAPH_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "FileUploadLifecycleMachine",
            dsl::FILE_UPLOAD_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::FILE_UPLOAD_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkItemAdmissionMachine",
            dsl::WORK_ITEM_ADMISSION_PRODUCTION_RUST_CRATE,
            dsl::WORK_ITEM_ADMISSION_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkAttentionLifecycleMachine",
            dsl::WORK_ATTENTION_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::WORK_ATTENTION_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkExecutionLifecycleMachine",
            dsl::WORK_EXECUTION_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::WORK_EXECUTION_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "ForkedParticipantLifecycleMachine",
            dsl::FORKED_PARTICIPANT_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::FORKED_PARTICIPANT_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "TemporaryCouncilLifecycleMachine",
            dsl::TEMPORARY_COUNCIL_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::TEMPORARY_COUNCIL_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "ToolGrantLifecycleMachine",
            dsl::TOOL_GRANT_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::TOOL_GRANT_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "MobStoreRestoreLifecycleMachine",
            dsl::MOB_STORE_RESTORE_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::MOB_STORE_RESTORE_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "MobHostedSetLifecycleMachine",
            dsl::MOB_HOSTED_SET_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::MOB_HOSTED_SET_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "HostStoreWriterFenceMachine",
            dsl::HOST_STORE_WRITER_FENCE_PRODUCTION_RUST_CRATE,
            dsl::HOST_STORE_WRITER_FENCE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkWaitLifecycleMachine",
            dsl::WORK_WAIT_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::WORK_WAIT_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkAttentionContinuityWitnessMachine",
            dsl::WORK_ATTENTION_CONTINUITY_WITNESS_PRODUCTION_RUST_CRATE,
            dsl::WORK_ATTENTION_CONTINUITY_WITNESS_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkOrderLifecycleMachine",
            dsl::WORK_ORDER_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::WORK_ORDER_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkRulingLifecycleMachine",
            dsl::WORK_RULING_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::WORK_RULING_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkResponsibilityLifecycleMachine",
            dsl::WORK_RESPONSIBILITY_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::WORK_RESPONSIBILITY_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkExchangeLifecycleMachine",
            dsl::WORK_EXCHANGE_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::WORK_EXCHANGE_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
        MachineProductionOwnerRelation::new(
            "WorkDeclaredRowsLifecycleMachine",
            dsl::WORK_DECLARED_ROWS_LIFECYCLE_PRODUCTION_RUST_CRATE,
            dsl::WORK_DECLARED_ROWS_LIFECYCLE_PRODUCTION_RUST_MODULE,
        ),
    ]
}
