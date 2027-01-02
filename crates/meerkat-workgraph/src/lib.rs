#![cfg_attr(target_arch = "wasm32", allow(unused_imports))]
// The manual `WorkItem` JsonSchema impl (types.rs) expands a large
// `schemars::json_schema!` literal; the default 128 recursion limit is too
// small for the K21 inline composite shapes.
#![recursion_limit = "256"]

#[cfg(target_arch = "wasm32")]
pub mod tokio {
    pub use meerkat_core::time_compat::wasm as time;
    pub use meerkat_core::tokio::spawn;
    pub use meerkat_core::tokio::task;
    pub use tokio_with_wasm::alias::*;
}

#[cfg(not(target_arch = "wasm32"))]
pub use ::tokio;

mod attention_ledger_opt_in;
mod attention_start_pass;
mod attention_weighing_view;
// The caller of the attention weighing ledger: how an owed attention turn is
// started and its end recorded. Crate-private and reached only from its own
// tests until a dispatcher hands a real turn through it, hence the allow.
#[allow(dead_code)]
mod attention_turn_start;
// What a host's producer of owed attention turns asks for one binding: the
// one public way into the caller above. A producer is a native host's.
#[cfg(not(target_arch = "wasm32"))]
mod attention_turn_producer;
mod audience;
mod current_session;
// A host's record of declared register rows (decision grants and
// successions): the typed shell of its lifecycle machine. Every public item
// is exported at the crate root below.
mod declared_rows;
#[cfg(test)]
mod declared_rows_rows;
mod error;
// The applied work order exchange declaration of a host realm: the typed
// shell of its lifecycle machine. Every public item is exported at the
// crate root below.
mod exchange_lifecycle;
#[cfg(test)]
mod exchange_lifecycle_rows;
#[cfg(test)]
mod execution_decision_tests;
mod execution_machine;
mod feed;
mod generated;
mod guidance;
mod machine;
pub(crate) mod machines;
// Work orders: the types (order.rs), the service that acts on them
// (order_service.rs) and their storage (order_store.rs: the one commit, its
// answers, the reads' queries). Every public item of the three is exported
// at the crate root below.
mod order;
#[cfg(test)]
mod order_consumer_rows;
mod order_hold;
mod order_lifecycle;
#[cfg(test)]
mod order_lifecycle_kernel_rows;
mod order_read;
mod order_service;
#[cfg(test)]
mod order_service_rows;
mod order_store;
#[cfg(not(target_arch = "wasm32"))]
mod order_store_sqlite;
mod read_page;
// The responsibility register: its types (register.rs), the service that
// acts on them (register_service.rs), its way to the generated lifecycle
// machines (register_lifecycle.rs) and their storage (register_store.rs:
// the one commit, its answers, the reads and the in-memory store beside
// the in-memory WorkGraph store; register_store_sqlite.rs: the register in
// the SQLite WorkGraph store's own file).
// UNSTABLE: exported while it is built; see the note at the head of
// register.rs.
// Every public item of the three is exported at the crate root below.
mod decision_terms;
mod register;
mod register_lifecycle;
#[cfg(test)]
mod register_rows;
mod register_service;
mod register_store;
#[cfg(test)]
mod register_store_rows;
#[cfg(not(target_arch = "wasm32"))]
mod register_store_sqlite;
#[cfg(test)]
mod register_table_rows;
mod rest_contract;
mod service;
mod store;
mod surface;
mod targets;
mod tool_surface;
mod tools;
mod types;
mod wait;
mod wait_host;
mod wait_machine;
mod wait_status;
mod write_unit;

pub use attention_ledger_opt_in::{
    AttentionContinuityWitnessPlace, AttentionLedgerHost, AttentionLedgerOptIn,
};
pub use attention_start_pass::{
    AttentionStartPass, AttentionStartPassDecision, AttentionStartPassNotRunReason,
    AttentionStartPassSource,
};
pub use attention_weighing_view::{
    AttentionContinuityVerdict, AttentionContinuityView, AttentionIncompleteEndRecordView,
    AttentionIncompleteEndsView, AttentionLedgerEvidence, AttentionMarkedByView,
    AttentionReconciliationView, AttentionTurnStarts, AttentionWeighingReading,
    AttentionWeighingRecordValue, AttentionWeighingVerdictValue, AttentionWeighingView,
    AttentionWitnessView, GoalAttentionStatus,
};
pub use audience::{
    WORK_AUDIENCE_MAX_BYTES, WORK_AUDIENCE_MEMBERSHIP_MEMBER, WorkAudience,
    WorkAudienceMembershipMarker, WorkAudienceReach, WorkGraphAudienceGrant,
    WorkGraphAudienceMembership,
};
pub use current_session::CurrentSessionWorkGraphToolDispatcher;
pub use declared_rows::{
    WORK_DECLARED_GRANT_NAME_MAX_BYTES, WorkDeclaration, WorkDeclaredContent,
    WorkDeclaredDeclareAnswer, WorkDeclaredGrant, WorkDeclaredImage, WorkDeclaredImageOrder,
    WorkDeclaredLeftOut, WorkDeclaredLeftOutRow, WorkDeclaredMobStanding, WorkDeclaredOwedRelease,
    WorkDeclaredRecord, WorkDeclaredRecordAnswer, WorkDeclaredRecordRead,
    WorkDeclaredReleaseAnswer, WorkDeclaredRow, WorkDeclaredRows, WorkDeclaredRowsFault,
    WorkDeclaredRowsInvalid, WorkDeclaredRowsOutcome, WorkDeclaredRowsRefusal, WorkDeclaredSlot,
    WorkDeclaredSpeaking, WorkDeclaredSuccession, WorkDeclaredSuccessionBasis,
    WorkDeclaredUseAnswer, WorkDeclaredWithdrawAnswer, WorkDeclaredWrite,
    WorkDeclaredWriteEndAnswer, WorkDeclaredWriteOutcome,
};
pub use error::WorkGraphError;
// What a host needs around the start of an attention turn through the
// weighing ledger: the hand-over it implements, the outcome it is answered,
// the attempt's identity, the started turn with its carrier, and the turn's
// end. The start entry itself is the producer's.
pub use attention_turn_start::{
    AttentionTurnAttempt, AttentionTurnCarrierRefusal, AttentionTurnEndRecorded,
    AttentionTurnHandOver, AttentionTurnHandOverAgain, AttentionTurnHandOverDeduplication,
    AttentionTurnHandOverError, AttentionTurnNotHandedOverAgain, AttentionTurnNotStarted,
    AttentionTurnRefusal, AttentionTurnResume, AttentionTurnResumeHeld, AttentionTurnRunEnd,
    AttentionTurnRunTerminal, AttentionTurnStart, StartedAttentionTurn,
    WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY,
    workgraph_attention_attempt_continuation_key, workgraph_attention_overlay_with_started_turn,
    workgraph_attention_session_handover_target, workgraph_attention_session_target,
    workgraph_attention_started_turn_from_overlay,
};
pub use exchange_lifecycle::{
    WorkExchangeApplyAnswer, WorkExchangeApplyOutcome, WorkExchangeAuthority,
    WorkExchangeDeclaration, WorkExchangeDeclarationVerdict, WorkExchangeDeclaredRow,
    WorkExchangeFault, WorkExchangeGraphReading, WorkExchangeLaunchAnswer,
    WorkExchangeLaunchRefusal, WorkExchangeLaunchStanding, WorkExchangeLifecycle,
    WorkExchangeLifecycleInvalid, WorkExchangeLifecycleRefusal, WorkExchangeMember,
    WorkExchangeOfferAnswer, WorkExchangeOutcome, WorkExchangeRecord, WorkExchangeRecordAnswer,
    WorkExchangeRecordRead, WorkExchangeRecordReading, WorkExchangeRowAnswer, WorkExchangeRowKey,
    WorkExchangeRowOfferers, WorkExchangeRowRoute, WorkExchangeRowUse, WorkExchangeRowUseAnswer,
    WorkExchangeSeatMark, WorkExchangeSeatsRead, WorkExchangeTableAnswer, WorkExchangeTableRow,
    WorkExchangeTableStanding, WorkExchangeWriteEnd, WorkExchangeWriteEndAnswer,
};
pub use execution_machine::{
    WorkExecutionBindCommit, WorkExecutionLifecycleEffect, WorkExecutionLifecycleState,
    WorkExecutionMachine, WorkExecutionObservation, WorkExecutionObservationCommit,
    WorkExecutionTransition,
};
pub use guidance::{
    WORK_ORDER_GUIDANCE_SKILL, WORK_ORDER_GUIDANCE_VERSION, WORK_ORDER_GUIDANCE_VERSIONS,
    WorkOrderGuidanceVersion, work_order_guidance_text, work_order_product_guidance,
    work_order_tools_composed,
};
pub use machine::{
    ChildJoinDisposition, WorkAttentionMachine, WorkGraphMachine, WorkGraphPublicErrorClass,
    WorkItemEnd,
};
#[cfg(test)]
mod admission_tests;
#[cfg(test)]
mod blocked_close_rows;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod cut_caller_rows;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod event_read_rows;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod feed_actor_tests;
#[cfg(test)]
mod order_service_tests;
#[cfg(test)]
mod order_store_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod session_order_rows;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod store_neighbourhood_rows;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod store_worker_rows;

pub use decision_terms::*;
pub use order::*;
pub use order_hold::{WorkOrderCommitHold, WorkOrderHeldStepOutcome};
pub use order_read::WorkOrderCarriedHalf;
pub use order_read::{WorkOrderDisclosure, WorkOrderObservation, undisclosed_work_title};
pub use order_read::{WorkOrderRead, WorkOrderReadDecision};
pub use order_service::{
    WorkExchangeAnswer, WorkExchangeLocalSide, WorkExchangeUse, WorkOrderHoldAnswer,
    WorkOrderHostAnswer, WorkOrderHostFacts, WorkSendingSeat, WorkSendingSeatRead,
};
pub use order_store::{
    WorkOrderEventQuery, WorkOrderItemCas, WorkOrderItemCondition, WorkOrderItemInsert,
    WorkOrderItemPart, WorkOrderKeyedInput, WorkOrderLiveSlot, WorkOrderPagePosition,
    WorkOrderQuery, WorkOrderSecondWrite, WorkOrderStepCommit, WorkOrderStepCommitted,
    WorkOrderStepOutcome,
};
pub use register::*;
#[cfg(not(target_arch = "wasm32"))]
pub use register_service::revision_bindings::*;
pub use register_service::{
    WorkExecutionCitation, WorkExecutionDecision, WorkExecutionReview, WorkInstructionCitation,
    WorkInstructionCitationError, WorkInstructionContextRequest, WorkInstructionOrigin,
    WorkInstructionOriginRequest, WorkInstructionReader, WorkInstructionSource,
    WorkInstructionSpeaker, WorkInstructionValidity, WorkRegisterHostAnswer, WorkRegisterHostFacts,
    WorkRegisterService,
};
pub use register_service::{
    WorkInstructionHistory, WorkMemberInstructionPublisher, WorkMemberInstructionRequest,
};
pub use register_service::{WorkRegisterAuditEntry, WorkRegisterAuditPage};
pub use register_store::{
    MemoryWorkRegisterStore, WorkProposalCommitment, WorkRegisterCommitHold,
    WorkRegisterHeldStepOutcome, WorkRegisterHeldWork, WorkRegisterStepCommit,
    WorkRegisterStepOutcome, WorkRegisterStore,
};

pub use feed::{WorkGraphEventRecord, WorkGraphFeedFilter, WorkGraphFeedPage};
pub use rest_contract::{
    WORKGRAPH_REST_PATHS, WorkGraphRestOperationDescriptor, WorkGraphRestPathDescriptor,
    WorkGraphRestRoute, workgraph_rest_path_catalog, workgraph_rest_request_response_schema,
    workgraph_rest_response_schema,
};
pub use service::disposition::{
    WorkDispositionAction, WorkDispositionPin, WorkDispositionReceipt, WorkDispositionRequest,
    WorkDispositionResult,
};
pub use service::operational::{
    WorkClaimState, WorkFinishedCounts, WorkOperationalPage, WorkOperationalRow,
    WorkOperationalSnapshot, WorkOperationalState, WorkRunObservation, WorkRuntimeObservation,
    WorkRuntimeReader, WorkWaitReason,
};
pub use service::{
    AttentionTargetRealmResolver, AttentionTurnResolvedNotice, WorkExecutionBridge,
    WorkGraphCommitNotice, WorkGraphCommitObserver, WorkGraphCommitOrigin,
    WorkGraphDependenciesReady, WorkGraphService,
};
#[doc(hidden)]
pub use store::disposition::WorkDispositionOperation;
pub use store::{
    AttentionBindingCreator, AttentionItemWriteMark, AttentionLedgerHostStart,
    AttentionLedgerHostStartOutcome, AttentionMarkedWriteError, AttentionTurnsClosed,
    AttentionWitnessPlace, DisabledWorkGraphStore, MemoryWorkGraphStore, WorkGraphAdmissionFence,
    WorkGraphAttributedStore, WorkGraphAudienceHistory, WorkGraphAudienceKeeping,
    WorkGraphEventFilter, WorkGraphEventRecordsRead, WorkGraphNamespaceRead, WorkGraphStore,
    WorkGraphStoreKind, WorkItemAdmissionInsert,
};
#[cfg(not(target_arch = "wasm32"))]
pub use store::{
    SqliteWorkGraphStore, WORKGRAPH_AUDIENCE_STEP, WORKGRAPH_DOMAIN, WORKGRAPH_LAZY_STEPS,
    WORKGRAPH_WAITS_DOMAIN, prepare_pre_0_8_10_workgraph_attention,
};
// The host operator's reconciliation of an attention weighing record, in a
// statement of its own.
pub use store::{
    AttentionAwaitingRecordOutcome, AttentionLedgerNamespaceRows, AttentionMachineRefusal,
    AttentionOperatorReconciliation, AttentionReconciledRecord, AttentionReconciliationRefusal,
    AttentionReconciliationScope, AttentionRecordAwaitingReconciliation,
};
pub use surface::wire_workgraph_tools;
pub use targets::{
    CreateWorkItemWithTargets, GoalCreateWithTargets, PublicGoalCreateWithTargets,
    UpdateWorkItemWithTargets, WorkFinishByUpdate, WorkGoalView, WorkGraphItemViewsResponse,
    WorkGraphSnapshotView, WorkItemTargets, WorkItemTargetsUpdate, WorkItemView, WorkWaitNote,
    WorkWaitNoteUpdate,
};
pub use tool_surface::{
    AttentionProjectionCurrency, WORKGRAPH_ATTENTION_DISPATCH_CONTEXT_KEY, WorkGraphToolSurface,
    validate_workgraph_attention_projection_current, workgraph_attention_continuation_key,
    workgraph_attention_projection_currency, workgraph_attention_projection_from_overlay,
    workgraph_attention_supersession_key, workgraph_attention_turn_append,
};
pub use tools::{
    WorkGraphHostedToolContract, WorkGraphToolCapability, WorkGraphToolContract,
    WorkGraphToolError, WorkGraphToolErrorCode, WorkGraphToolRefusal, WorkGraphToolSource,
    WorkOrderAcceptArgs, WorkOrderCloseArgs, WorkOrderDeclineArgs, WorkOrderGetArgs,
    WorkOrderListAnswer, WorkOrderMemberAcceptor, WorkOrderOfferArgs, WorkOrderPageResult,
    WorkOrderPendingArgs, WorkOrderReadResult, WorkOrderRow, WorkOrderRowsResult,
    WorkOrderSeverArgs, WorkOrderToolContract, WorkOrderToolError, WorkOrderWithdrawArgs,
    WorkOrderWriteAnswer, answer_unscoped_workgraph_tools_call,
    handle_unscoped_workgraph_tools_call, handle_work_order_tools_call,
    offered_unscoped_workgraph_tools_list, offered_workgraph_tools_list,
    unscoped_workgraph_tools_list, work_order_tool_names, work_order_tools_list,
    workgraph_hosted_tool_names, workgraph_platform_capability_manifest, workgraph_tool_names,
    workgraph_tools_list,
};
// The register's agent tools (tools/register.rs): UNSTABLE, as the register is.
pub use tools::{
    WorkRegisterAnswerArgs, WorkRegisterBindDeciderArgs, WorkRegisterDelegateArgs,
    WorkRegisterDeleteArgs, WorkRegisterExceptionArg, WorkRegisterNameArgs, WorkRegisterOpenArgs,
    WorkRegisterProposeArgs, WorkRegisterReadArgs, WorkRegisterRevokeArgs, WorkRegisterRuleArgs,
    WorkRegisterSourceProposalArgs, WorkRegisterSpendArgs, WorkRegisterSuccessionArgs,
    WorkRegisterTakeOverArgs, WorkRegisterToolContract, WorkRegisterToolError,
    WorkRegisterWriteAnswer, handle_work_register_tools_call, work_register_tool_names,
    work_register_tools_list,
};
pub use types::{
    AddEvidenceRequest, AttentionBindingRequest, AttentionBindingResult,
    AttentionContextProjection, AttentionContinueOutcome, AttentionContinueResult,
    AttentionDelegatedAuthority, AttentionListRequest, AttentionListResult, AttentionPauseRequest,
    AttentionProjectionPolicy, AttentionProjectionRequest, AttentionProjectionResult,
    AttentionProjectionText, AttentionPruneRequest, AttentionPruneResult, AttentionReassignRequest,
    AttentionReassignResult, AttentionResumeRequest, BreakGlassAttentionReassignRequest,
    BreakGlassReleaseWorkItemRequest, CancelledChildJoinPolicy, ClaimWorkItemRequest,
    CloseWorkItemRequest, CreateWorkItemRequest, ExternalWorkRef, FailedChildJoinPolicy,
    GoalAttentionTarget, GoalBindExistingRequest, GoalConfirmRequest, GoalConfirmResult,
    GoalCreateRequest, GoalCreateResult, GoalRequestCloseRequest, GoalRequestCloseResult,
    GoalStatusRequest, GoalStatusResult, GoalTerminalStatus, LinkWorkItemsRequest,
    MAX_WORK_CLAIM_LEASE_SECONDS, MobAgentOwner, ObserveLeaseExpiryRequest,
    ObserveReadinessRequest, PolicyEscalateRequest, ProjectedAttentionAuthority,
    PublicGoalCompletionPolicy, PublicGoalCreateRequest, PublicGoalRequestCloseRequest,
    ReadyWorkFilter, ReleaseWorkItemRequest, UpdateWorkItemRequest, WORK_ADMISSION_KEY_MAX_BYTES,
    WorkAdmission, WorkAdmissionKey, WorkAdmissionOutcome, WorkAttentionBinding,
    WorkAttentionBindingId, WorkAttentionMachineState, WorkAttentionMode, WorkAttentionStatus,
    WorkAttentionTarget, WorkClaim, WorkCompletionPolicy, WorkEdge, WorkEdgeKind, WorkEvidenceKind,
    WorkEvidenceRef, WorkExecutionAuthority, WorkExecutionBinding, WorkExecutionBindingFilter,
    WorkExecutionBindingId, WorkExecutionEvidenceKind, WorkExecutionEvidenceProjection,
    WorkExecutionMachineState, WorkExecutionTarget, WorkGraphEvent, WorkGraphEventKind,
    WorkGraphEventsResponse, WorkGraphFact, WorkGraphIdParams, WorkGraphItemsResponse,
    WorkGraphMachineState, WorkGraphSnapshot, WorkGraphSnapshotFilter, WorkItem,
    WorkItemAdmissionState, WorkItemFilter, WorkItemId, WorkItemRef, WorkNamespace, WorkOwner,
    WorkOwnerKey, WorkOwnerKind, WorkPriority, WorkStatus, mob_agent_owner_id_parts,
};
pub use wait::{
    ObserveWaitDeadlineRequest, OpenWorkWaitRequest, RecordWaitWakeDeliveredRequest,
    WORK_WAIT_OWNER_NOT_FOUND_AGE, WorkWait, WorkWaitCondition, WorkWaitDeadlineObservation,
    WorkWaitDeadlineOutcome, WorkWaitId, WorkWaitMachineState, WorkWaitOn, WorkWaitPage,
    WorkWaitPageCursor, WorkWaitStatus, WorkWaitUnreadable, WorkWaitWake,
    WorkWaitWakeDeliveryOutcome, WorkWaitWakeReason, WorkWaitWakeRecipient,
    WorkWaitWakeRecipientKind, WorkWaitWakeState,
};
pub use wait_host::{
    WorkWaitHost, WorkWaitItemAccess, WorkWaitOpenError, WorkWaitOwedWake, WorkWaitReceipt,
    WorkWaitSweep, WorkWaitSweepFailure, WorkWaitSweepFailureCause, WorkWaitTimer,
    WorkWaitTimerArmed, WorkWaitTimerError, WorkWaitTimerRequest, WorkWaitTimerSlot,
    WorkWaitWakeDelivery, WorkWaitWakePage, WorkWaitWakeTargetKind,
};
pub use wait_machine::{
    WorkWaitConditionOutcome, WorkWaitDescriptor, WorkWaitEvidenceOutcome, WorkWaitMachine,
    WorkWaitWakeAction, WorkWaitWakeEvidence, WorkWaitWakePlan, WorkWaitWakeReport,
    WorkWaitWakeStanding,
};
pub use wait_status::{
    WORK_WAIT_STATUS_DEFAULT_LIMIT, WORK_WAIT_STATUS_MAX_LIMIT, WorkWaitEndedBy, WorkWaitState,
    WorkWaitStatusPage, WorkWaitStatusRequest, WorkWaitStatusRow,
};

pub const WORKGRAPH_CAPABILITY_DISABLED_DESCRIPTION: &str =
    "config.tools.workgraph_enabled is false";

pub fn workgraph_capability_enabled(config: &meerkat_core::Config) -> bool {
    config.tools.workgraph_enabled
}

pub const WORKGRAPH_CAPABILITY_POLICY: meerkat_capabilities::FeatureCapabilityPolicy =
    meerkat_capabilities::FeatureCapabilityPolicy::new(
        workgraph_capability_enabled,
        WORKGRAPH_CAPABILITY_DISABLED_DESCRIPTION,
    );

pub const fn workgraph_capability_policy() -> meerkat_capabilities::FeatureCapabilityPolicy {
    WORKGRAPH_CAPABILITY_POLICY
}

// Keep this anchor in the root module with the WorkGraph inventory
// declarations so optimized linking retains their archive member.
#[doc(hidden)]
#[inline(never)]
pub fn link_embedded_registrations() {}

inventory::submit! {
    meerkat_capabilities::CapabilityRegistration {
        id: meerkat_capabilities::CapabilityId::WorkGraph,
        description: "Realm-scoped dependency-aware durable work graph",
        scope: meerkat_capabilities::CapabilityScope::Universal,
        requires_feature: None,
        prerequisites: &[],
        status_resolver: Some(|config| {
            let policy = crate::workgraph_capability_policy();
            if policy.is_enabled(config) {
                meerkat_capabilities::CapabilityStatus::Available
            } else {
                meerkat_capabilities::CapabilityStatus::DisabledByPolicy {
                    description: policy.disabled_description().into(),
                }
            }
        }),
    }
}

#[cfg(feature = "skills")]
inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: "workgraph-workflow",
        name: "WorkGraph Workflow",
        description: "How to use WorkGraph for durable commitments, dependencies, claims, and evidence",
        scope: meerkat_core::skills::SkillScope::Builtin,
        requires_capabilities: &["work_graph"],
        body: include_str!("../skills/workgraph-workflow/SKILL.md"),
        extensions: &[],
    }
}

// The work order guidance (`guidance.rs`): the same document a mob that
// offers the order tools delivers to its members.
#[cfg(feature = "skills")]
inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: guidance::WORK_ORDER_GUIDANCE_SKILL,
        name: "Work Orders",
        description: "How to hand work to another party, take work, and close it with evidence through WorkGraph work orders",
        scope: meerkat_core::skills::SkillScope::Builtin,
        requires_capabilities: &["work_graph"],
        body: guidance::WORK_ORDER_GUIDANCE_SKILL_DOCUMENT,
        extensions: &[],
    }
}

#[doc(hidden)]
#[cfg(feature = "machine-schema-exports")]
pub mod machine_schema_exports {
    pub fn workgraph_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::workgraph_lifecycle_schema_metadata().attach_to(
            crate::machines::workgraph_lifecycle::WorkGraphLifecycleMachineState::schema(),
        )
    }

    pub fn work_item_admission_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::work_item_admission_schema_metadata().attach_to(
            crate::machines::work_item_admission::WorkItemAdmissionMachineState::schema(),
        )
    }

    pub fn work_attention_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::work_attention_lifecycle_schema_metadata().attach_to(
            crate::machines::work_attention_lifecycle::WorkAttentionLifecycleMachineState::schema(),
        )
    }

    pub fn work_attention_continuity_witness_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::work_attention_continuity_witness_schema_metadata()
            .attach_to(
                crate::machines::work_attention_continuity_witness::WorkAttentionContinuityWitnessMachineState::schema(),
            )
    }

    pub fn work_wait_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::work_wait_lifecycle_schema_metadata().attach_to(
            crate::machines::work_wait_lifecycle::WorkWaitLifecycleMachineState::schema(),
        )
    }

    pub fn work_order_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::work_order_lifecycle_schema_metadata().attach_to(
            crate::machines::work_order_lifecycle::WorkOrderLifecycleMachineState::schema(),
        )
    }

    pub fn work_ruling_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::work_ruling_lifecycle_schema_metadata().attach_to(
            crate::machines::work_ruling_lifecycle::WorkRulingLifecycleMachineState::schema(),
        )
    }

    pub fn work_responsibility_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::work_responsibility_lifecycle_schema_metadata()
            .attach_to(
                crate::machines::work_responsibility_lifecycle::WorkResponsibilityLifecycleMachineState::schema(),
            )
    }

    pub fn work_exchange_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::work_exchange_lifecycle_schema_metadata().attach_to(
            crate::machines::work_exchange_lifecycle::WorkExchangeLifecycleMachineState::schema(),
        )
    }

    pub fn work_declared_rows_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::work_declared_rows_lifecycle_schema_metadata()
            .attach_to(
                crate::machines::work_declared_rows_lifecycle::WorkDeclaredRowsLifecycleMachineState::schema(),
            )
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::panic)]
mod workgraph_workflow_skill_tests {
    //! The `workgraph-workflow` skill is preloaded into every mob member whose
    //! profile sets `tools.workgraph`, so its steering text is agent-facing
    //! behaviour. These tests pin the load-bearing sentences to the live type
    //! vocabulary: a rename in `types.rs` or a rewrite of the skill that drops
    //! a rule fails here rather than silently changing what members are told.

    use crate::types::{
        CloseWorkItemRequest, FailedChildJoinPolicy, WorkEdgeKind, WorkItemFilter, WorkStatus,
    };
    use serde::Serialize;

    const SKILL_BODY: &str = include_str!("../skills/workgraph-workflow/SKILL.md");

    /// Collapses the markdown hard wraps so sentences can be matched whole.
    fn skill_text() -> String {
        SKILL_BODY.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn wire_name(value: impl Serialize) -> String {
        match serde_json::to_value(value) {
            Ok(serde_json::Value::String(name)) => name,
            other => panic!("expected a string wire name, got {other:?}"),
        }
    }

    #[test]
    fn skill_states_parent_edge_direction_from_child_to_parent() {
        let text = skill_text();
        let parent = wire_name(WorkEdgeKind::Parent);
        assert!(
            text.contains(&format!(
                "Use `{parent}` when an item is one part of a larger commitment."
            )),
            "skill must say when to add a parent edge"
        );
        assert!(
            text.contains("points from the child (`from_id`) to the parent (`to_id`)"),
            "skill must state the parent edge direction"
        );
    }

    #[test]
    fn skill_distinguishes_accept_from_propagate_join_policies() {
        // `accept` yields ChildJoinDisposition::Satisfied (the parent can
        // proceed); `propagate` yields PropagateFailure/PropagateCancellation,
        // which closes the parent with the child's terminal status. A member
        // that reads them as equivalent picks `propagate` expecting a
        // completable parent.
        let text = skill_text();
        let accept = wire_name(FailedChildJoinPolicy::Accept);
        let propagate = wire_name(FailedChildJoinPolicy::Propagate);
        assert!(
            text.contains(&format!(
                "`{accept}` lets the parent proceed without that child"
            )),
            "skill must say accept keeps the parent completable"
        );
        assert!(
            text.contains(&format!(
                "`{propagate}` closes the parent with the child's status"
            )),
            "skill must say propagate terminates the parent"
        );
    }

    #[test]
    fn skill_requires_explicit_close_status_and_names_the_completed_default() {
        let text = skill_text();
        let defaulted: CloseWorkItemRequest = serde_json::from_value(serde_json::json!({
            "id": "work_item",
            "expected_revision": 0
        }))
        .expect("close request without status deserializes through the wire default");
        let default_status = wire_name(defaulted.status);
        let failed = wire_name(WorkStatus::Failed);
        let cancelled = wire_name(WorkStatus::Cancelled);
        assert!(
            text.contains("always pass `status`."),
            "skill must require an explicit close status"
        );
        assert!(
            text.contains(&format!("Omitting `status` records `{default_status}`")),
            "skill must name the wire default it warns about"
        );
        assert!(
            text.contains(&format!(
                "a refuted hypothesis or a fix that did not work is `{failed}`"
            )),
            "skill must route a refuted hypothesis to the failed status"
        );
        assert!(
            text.contains(&format!(
                "`{cancelled}` means the work was dropped without a verdict"
            )),
            "skill must define the cancelled status"
        );
    }

    #[test]
    fn skill_states_that_list_and_snapshot_hide_terminal_items_without_include_terminal() {
        let text = skill_text();
        let filter = serde_json::to_value(WorkItemFilter {
            include_terminal: true,
            ..WorkItemFilter::default()
        })
        .expect("filter serializes");
        let field = filter
            .as_object()
            .and_then(|object| object.keys().find(|key| key.as_str() == "include_terminal"))
            .cloned()
            .expect("WorkItemFilter carries the include_terminal wire field");
        assert!(
            text.contains(&format!(
                "`workgraph_list` and `workgraph_snapshot` omit terminal items (`completed`, `cancelled`, `failed`) unless `{field}` is true"
            )),
            "skill must state the terminal-item default for list and snapshot"
        );
        assert!(
            text.contains("`workgraph_ready` returns live eligible items only."),
            "skill must state that ready never returns terminal items"
        );
    }

    #[test]
    fn skill_states_that_labels_filters_match_every_listed_label() {
        let text = skill_text();
        assert!(
            text.contains(
                "A `labels` filter on list, ready, or snapshot matches only items that carry every listed label."
            ),
            "skill must state the match-all labels semantics"
        );
    }

    #[test]
    fn skill_states_that_only_a_completed_blocker_satisfies_a_blocks_edge() {
        let text = skill_text();
        let completed = wire_name(WorkStatus::Completed);
        assert!(
            text.contains(&format!(
                "only when the target must not be ready until the source is `{completed}`; a `failed` or `cancelled` blocker keeps the target blocked."
            )),
            "skill must not claim any terminal blocker satisfies a blocks edge"
        );
    }

    #[test]
    fn skill_states_how_to_withdraw_evidence_and_how_a_withdrawal_reads() {
        // The skill names the wire field, so pin the field to the type: a
        // renamed or dropped field fails here, not only in the prose.
        let round_trip =
            serde_json::from_value::<crate::types::WorkEvidenceRef>(serde_json::json!({
                "kind": "finding",
                "id": "e2",
                "withdraws": ["e1"]
            }))
            .and_then(serde_json::to_value)
            .expect("evidence ref round trip");
        assert_eq!(
            round_trip["withdraws"],
            serde_json::json!(["e1"]),
            "WorkEvidenceRef must carry `withdraws` on the wire"
        );
        let text = skill_text();
        assert!(
            text.contains("lists the earlier ref's `id` in `withdraws`"),
            "skill must say how to withdraw evidence"
        );
        assert!(
            text.contains("a ref whose `id` a later ref lists in `withdraws` is withdrawn"),
            "skill must say how a withdrawal reads"
        );
    }

    #[test]
    fn skill_scopes_reload_and_chaining_to_turns_without_an_attention_binding() {
        let text = skill_text();
        assert!(
            text.contains("The two rules above are for ordinary tool use."),
            "skill must keep reload and chaining for ordinary tool use"
        );
        assert!(
            text.contains(
                "every later WorkGraph call of the same turn is refused with \"stale or inactive WorkGraph attention projection\", `workgraph_get` included"
            ),
            "skill must say that a bound turn's first write ends its WorkGraph calls"
        );
        assert!(
            text.contains("That is not a revision conflict"),
            "skill must tell a stale projection from a revision conflict"
        );
        assert!(
            text.contains(
                "Nothing starts that turn for you: it starts when another input reaches you."
            ),
            "skill must not promise that a later turn starts by itself"
        );
    }

    #[test]
    fn skill_states_that_a_blocked_item_is_closed_directly_without_a_claim() {
        // The skill tells a member to claim before shared work and that a
        // blocked item cannot be claimed. Without this sentence a member
        // concludes that nobody can end a parked item.
        let text = skill_text();
        let blocked = wire_name(WorkStatus::Blocked);
        assert!(
            text.contains(&format!(
                "A `{blocked}` item holds no claim and cannot be claimed, so do not try to claim it first"
            )),
            "skill must say that a blocked item is not claimed before it is closed"
        );
        assert!(
            text.contains("close it directly with `workgraph_close` and an explicit `status`"),
            "skill must say how a blocked item is closed"
        );
    }

    /// The words the skill puts in backticks, in the order it uses them.
    fn backticked() -> Vec<&'static str> {
        SKILL_BODY.split('`').skip(1).step_by(2).collect()
    }

    #[test]
    fn skill_names_only_workgraph_tools_this_crate_provides() {
        // The text held against the crate's own name lists: a tool that was
        // renamed, or a `workgraph_` name no list holds, fails here and not
        // in a member's turn.
        let provided: std::collections::BTreeSet<&str> = crate::workgraph_tool_names()
            .into_iter()
            .chain(crate::workgraph_hosted_tool_names())
            .collect();
        let named: std::collections::BTreeSet<&str> = backticked()
            .into_iter()
            .filter(|word| word.starts_with("workgraph_"))
            .collect();
        assert!(
            named.contains("workgraph_claim"),
            "the skill names WorkGraph tools in backticks: {named:?}"
        );
        let unknown: Vec<&str> = named.difference(&provided).copied().collect();
        assert!(
            unknown.is_empty(),
            "the skill names WorkGraph tools this crate does not provide: {unknown:?}"
        );
    }

    // The three rules of the Boundaries section that name another family's
    // tools, each beginning with its condition. A member that holds WorkGraph
    // tools is given this skill whatever else it holds, and never the task
    // workflow, so each rule must hold for a member without the tools it
    // names. This crate cannot see the other families' name lists: the
    // facade holds the names against them, these rows hold the sentences.
    const TASK_RULE: &str = "If your tools include the builtin `task_*` tools, use them for \
         private, local, lightweight scratch tracking.";
    const SCHEDULE_RULE: &str = "If your tools include the `meerkat_schedule_*` tools, use them \
         for time-based wakeups and recurrence.";
    const MEMORY_RULE: &str = "If your tools include `memory_search`, use it for knowledge \
         retrieval and historical context.";

    #[test]
    fn skill_names_the_builtin_task_tools_only_for_a_session_that_has_them() {
        let text = skill_text();
        assert!(
            text.contains(TASK_RULE),
            "skill must name the builtin task tools under a condition"
        );
        assert!(
            !text.contains("Use builtin `task_*` tools"),
            "skill must not tell every reader to use the builtin task tools"
        );
        assert!(
            !text.replace(TASK_RULE, "").contains("task_"),
            "skill must name the task tools in their conditional rule and nowhere else"
        );
    }

    #[test]
    fn skill_names_the_schedule_tools_only_for_a_session_that_has_them() {
        let text = skill_text();
        assert!(
            text.contains(SCHEDULE_RULE),
            "skill must name the schedule tools under a condition"
        );
        assert!(
            !text.contains("Use Schedule for"),
            "skill must not tell every reader to use Schedule"
        );
        assert!(
            !text
                .replace(SCHEDULE_RULE, "")
                .contains("meerkat_schedule_"),
            "skill must name the schedule tools in their conditional rule and nowhere else"
        );
    }

    #[test]
    fn skill_names_the_memory_tool_only_for_a_session_that_has_it() {
        let text = skill_text();
        assert!(
            text.contains(MEMORY_RULE),
            "skill must name the memory tool under a condition"
        );
        assert!(
            !text.contains("Use memory for"),
            "skill must not tell every reader to use memory"
        );
        assert!(
            !text.replace(MEMORY_RULE, "").contains("memory_search"),
            "skill must name the memory tool in its conditional rule and nowhere else"
        );
    }
}
